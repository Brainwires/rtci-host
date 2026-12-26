# rtci-host

The host I/O around [`rtci`](https://crates.io/crates/rtci), the sans-I/O WebRTC
engine: everything a WebRTC implementation needs besides the protocol state
machines and its language bindings.

`rtci` runs ICE, DTLS, SCTP, the data channels, SRTP and RTP as state machines
that never open a socket, arm a timer or read the clock. `rtci-host` gives each
`Peer` (one `RTCPeerConnection`):

- its UDP sockets (one per address family, or a shared port through a
  `Network`), timers and driver task;
- STUN/TURN clients over UDP, TCP and TLS (RFC 6544 framing);
- ICE-TCP in both roles, and mDNS (`.local` candidates);
- media: transceivers, packetizing, frame assembly, encoded frames, DTMF, stats,
  and fake capture devices for tests;
- a queue of W3C events (`JsEvent`) for the front end.

It was extracted from the Denext-Deno fork's `ext/webrtc`. Two front ends use
it: that fork's built-in extension, and [`rtci-ffi`](https://github.com/Brainwires/rtci-ffi), a dynamic library for
runtimes that load WebRTC through FFI.

## The gate and the socket factory

Two traits stand between the engine and the network:

- **`NetGate`**: every address the engine sends to, every IP it binds on and the
  machine's interface list are asked of it first. There is no allowing default:
  `DenyAllGate` refuses everything, and every `Peer`, `Network` and
  `IceTransport` takes a gate.
- **`NetIo`**: the only place sockets are created and names resolved.
  `PlainNetIo` uses the operating system's.

```rust,ignore
use std::rc::Rc;
use rtci_host::{NetGate, Peer, PeerOptions, PlainNetIo, Reach, Verdict};

struct AllowAll;
impl NetGate for AllowAll {
  fn decide(&self, _: &Reach) -> Option<Verdict> { Some(Verdict::Allow) }
  fn interfaces(&self) -> Option<Verdict> { Some(Verdict::Allow) }
}

let peer = Peer::new(PeerOptions::default(), Rc::new(AllowAll), Rc::new(PlainNetIo))?;
let offer = peer.create_offer(false)?;
while let Some(events) = peer.next_events().await {
  // hand `events` to the application
}
```

## Writing a gate

The engine asks `decide(&reach)` first (and `interfaces()` for the interface
list). A `Reach` says why (`kind`: `IceServer`, `IceServerResolved`,
`RemoteCandidate`, `SendTo`, `TcpDial`, `Bind`, `Mdns`), the direction
(`Connect` or `Listen`), the transport, the host (a name before DNS, else an
IP), the port (none for a bind: any port) and, for `IceServerResolved`, the name
it was resolved from.

- **A synchronous gate** (a runtime's permission set) always returns
  `Some(verdict)` from `decide` / `interfaces`. It is asked every time the
  engine needs the answer, and nothing waits: `set_remote_description` and
  `add_ice_candidate` finish before they return.
- **An asynchronous gate** returns `None` when it doesn't know yet. The engine
  then calls `ask(reach)` (or `ask_interfaces()`) once per question per
  connection and waits for the future, holding back whatever needed the answer:
  - no socket is bound, no name resolved and no datagram sent before an `Allow`.
    Every `NetIo` call that creates a socket or resolves a name takes a
    `GateToken`, which only the engine mints from an allow for that `Reach`, so
    a `NetIo` can check `token.reach()` against its arguments;
  - a datagram to an address still being asked is dropped (counted as discarded
    on send). ICE and DTLS retransmit, and the answer wakes the driver;
  - binds (gathering, `IceTransport::gather`, `Network::create`), ICE servers
    (asked before DNS, then for the resolved address) and remote candidates
    wait.

  The connection remembers each asked answer for its life, keyed by the `Reach`
  without its `kind`, and dedupes the questions in flight. An answer that
  doesn't come within `ask_timeout()` (10 s by default), a gate that panics, and
  a future that ends without an answer all count as refusals. Deny is the
  default throughout.

### `AskGate`: questions as events, answers by ticket

`AskGate` is a ready-made asynchronous gate. Until `attach()` it refuses
everything (`"no permission gate registered"`). Once attached, each question
queues a `GateRequest` and runs the `set_notify` callback. The front end takes
the requests with `take_requests()` and answers each one with
`answer(ticket, verdict)`. Answers are remembered and reused by any connection
on the same gate. `detach()`, or dropping the gate, refuses whatever is pending.
A request the engine stopped waiting for (it timed out, or its connection
closed) leaves the queue, and a late `answer` returns `false`.

A request serializes as the `gaterequest` event:

```json
{
  "type": "gaterequest",
  "ticket": 7,
  "kind": "remoteCandidate",
  "dir": "connect",
  "proto": "udp",
  "host": "192.0.2.1",
  "port": 5000,
  "resolvedFrom": null
}
```

`kind` is `"interfaces"` for the interface list; its `dir`, `proto`, `host`,
`port` and `resolvedFrom` are then `null`. An IPv6 `host` has no brackets.

```rust,ignore
let gate = rtci_host::AskGate::new();
gate.set_notify(|| wake_my_event_loop());
gate.attach();
let peer = Peer::new(PeerOptions::default(), Rc::new(gate.clone()), Rc::new(PlainNetIo))?;
// later, on the engine's thread:
for request in gate.take_requests() {
  let verdict = if allowed(&request) { Verdict::Allow } else { Verdict::Deny("denied".into()) };
  gate.answer(request.ticket, verdict);
}
```

### Two-phase operations: `opdone`

`Peer::set_remote_description` and `Peer::add_ice_candidate` return an operation
id. Their `Err` is only an argument error: a closed connection, an oversized
description, an invalid type or a malformed candidate. The outcome is the
`opdone` event with that id, queued in order after the gate has answered:

```json
{"type":"opdone","op":3}
{"type":"opdone","op":4,"error":{"kind":"NotCapable","message":"..."}}
```

`error.kind` is an `ErrorKind::name()`: `NotCapable` for a refused candidate,
the engine's error otherwise, and `InvalidStateError` for an operation still
waiting when the connection closed. With a synchronous gate the `opdone` is
queued before the call returns, so a front end has one code path for both kinds
of gate. Operations finish in the order they were made.

`Network::new` asks synchronously only (`None` is a refusal). With an
asynchronous gate, use `Network::create(..).await`.

### End of candidates

A connection ends its own gathering: once every bind and ICE server has
answered, the engine is told, `icegatheringstatechange` goes `complete`, and the
front end fires its `icecandidate` event with a `null` candidate. The peer's end
is the front end's to pass on: `add_ice_candidate` with an empty candidate (what
`addIceCandidate()`, `addIceCandidate(null)` and `{candidate: ""}` mean), or
`a=end-of-candidates` in a remote description. A remote description without
`a=ice-options:trickle` counts as one too. With both ends signalled, ICE reports
`failed` once the check list is exhausted (W3C webrtc-pc 5.6.4). The host also
reaches `failed` when the peer's end-of-candidates never arrives, once the
engine's RFC 8863 peer-reflexive wait runs out
(`with_ice_failed_without_end_of_candidates(true)`, a departure from rtci's
default): that is what browsers do, and an application that never relays the
`null` candidate would otherwise stay `disconnected` for ever.

### Datagrams too big for the path

A send the socket refuses for its size (`EMSGSIZE`, Windows's `WSAEMSGSIZE`)
is reported to the engine (`RTCPeerConnection::handle_datagram_too_big`, rtci
0.4; RFC 6347 4.1.1.1, RFC 9147 section 4.4), on a direct path and on a TURN
relay's (traced to the relayed path by the datagram the TURN message carried).
A refused send names no MTU, so the engine assumes the family's minimum (576
or 1280). A DTLS datagram is quoted, which validates the report and lowers
SCTP's packet size too; an SRTP datagram goes unquoted and reaches the DTLS
handshake alone. The engine's `OnPathMtuExceeded` then cuts the RTP this crate
packetizes (`write_frame`) for the path; it is not a W3C event and reaches no
front end. The sockets read no ICMP errors (Packet Too Big, Fragmentation
Needed), so a smaller MTU only a router on the path knows is not learned.

`write_frame` cuts each frame so that its RTP packets, with the header
extensions the engine adds (`RTCRtpSender::max_packet_expansion`, RFC 7941
section 4.2.2), stay within 1200 octets.

## Threading

The engine is single-threaded (`Rc` / `RefCell`) and spawns `!Send` tasks on the
current thread. Run it on a current-thread tokio runtime (as Deno does), or
inside a `tokio::task::LocalSet`.

## Errors

Calls fail with `rtci_host::Error { kind, message }`; `ErrorKind` names the W3C
exception (`TypeError`, `InvalidStateError`, ..., `NotCapable` for a gate
refusal). Each front end maps it to its own error classes.

## Front end B: rtci-ffi and the Dodo shim

[`rtci-ffi`](https://github.com/Brainwires/rtci-ffi) (crates.io, with prebuilt
libraries for each target on its GitHub releases) is `rtci-host` as a dynamic
library for runtimes that load WebRTC through FFI. Its JavaScript shim, which
installs the W3C API over it and answers its permission gate from
`Deno.permissions`, lives in Dodo (`auxiliary-js/webrtc/`,
[are-we-dodo-yet/dodo#55](https://github.com/are-we-dodo-yet/dodo/pull/55)).
The gate is cooperative: `--allow-ffi` gives the library full native rights, so
it keeps WebRTC within the user's flags but is not a sandbox.

## Status

Pre-1.0 and not externally audited. Tested with `rtci` 1.5.1.

## License

MIT OR Apache-2.0.
