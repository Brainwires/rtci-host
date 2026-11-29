# rtci-host

The host I/O around [`rtci`](https://crates.io/crates/rtci), the sans-I/O
WebRTC engine: everything a WebRTC implementation needs besides the protocol
state machines and its language bindings.

`rtci` runs ICE, DTLS, SCTP, the data channels, SRTP and RTP as state
machines that never open a socket, arm a timer or read the clock. `rtci-host`
gives each `Peer` (one `RTCPeerConnection`):

- its UDP sockets (one per address family, or a shared port through a
  `Network`), timers and driver task;
- STUN/TURN clients over UDP, TCP and TLS (RFC 6544 framing);
- ICE-TCP in both roles, and mDNS (`.local` candidates);
- media: transceivers, packetizing, frame assembly, encoded frames, DTMF,
  stats, and fake capture devices for tests;
- a queue of W3C events (`JsEvent`) for the front end.

It was extracted from the Denext-Deno fork's `ext/webrtc`. Two front ends use
it: that fork's built-in extension, and `rtci-ffi`, a dynamic library for
runtimes that load WebRTC through FFI.

## The gate and the socket factory

Two traits stand between the engine and the network:

- **`NetGate`**: every address the engine sends to, every IP it binds on and
  the machine's interface list are asked of it first. There is no allowing
  default: `DenyAllGate` refuses everything, and every `Peer`, `Network` and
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

In this release the engine asks the gate synchronously only (`decide`; a
`None` answer is a refusal). `ask` / `ask_interfaces` are the asynchronous
path a later release awaits.

## Threading

The engine is single-threaded (`Rc` / `RefCell`) and spawns `!Send` tasks on
the current thread. Run it on a current-thread tokio runtime (as Deno does),
or inside a `tokio::task::LocalSet`.

## Errors

Calls fail with `rtci_host::Error { kind, message }`; `ErrorKind` names the
W3C exception (`TypeError`, `InvalidStateError`, ..., `NotCapable` for a
gate refusal). Each front end maps it to its own error classes.

## Status

Pre-1.0 and not externally audited. Tested with `rtci` 0.2.

## License

MIT, as the Deno code it was extracted from (see LICENSE-MIT).
