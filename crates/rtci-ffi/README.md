# rtci-ffi

[`rtci-host`](../rtci-host) as a dynamic library for JavaScript runtimes that
load WebRTC through plain FFI (`Deno.dlopen`), built with
[dodo-bindgen](https://crates.io/crates/dodo-bindgen) 2.0. A JavaScript shim
(`rtci_webrtc.js`, a later step) builds the W3C API's transport over it.

## Surface

One class, `Engine`, and `buildId(out, cap)`. `new Engine("{}")` starts an
engine thread of its own; `Engine.shared("{}")` is a handle on the
process-wide engine (started by the first such handle, shared by every thread
that asks: the main thread and its workers). Each handle is a *sink*: its own
event queue and waker (`id()`), its own permission gate (attach and answer it
per handle: each thread answers with its own permissions) and the connections
and networks made through it, which other handles can't reach (`-9`).
Disposing of a handle (`using` / `[Symbol.dispose]()`) closes what it made;
the engine thread ends with its last handle. Every method is synchronous
except `generateCertificate`, `networkCreate` and `wait` (Deno's blocking
pool, a Promise). Disposing waits for those to settle.

- **Buffers** (`src/buf.rs`), so a caller needs only `Deno.dlopen` and symbol
  calls, which `--allow-ffi=<this library>` permits (no pointer views):
  - strings in: dodo-bindgen's `JsStr` (a length-prefixed `buffer`);
  - bytes in: a `Uint8Array` and its length (`dcSend(pc, ch, text, data,
    data.byteLength)`);
  - results out: a `Uint8Array` and its capacity, `(out, cap)` as the last
    two arguments; the call returns the result's length `n`. `n <= cap`: it
    is in `out[0..n]`. `n > cap`: nothing was written and the result waits in
    the calling thread's slot: `takeResult(out, cap)` with `cap >= n` copies
    it (returns `n`; still too small, it returns `n` and keeps it; nothing
    waiting, -9). The call never has to run twice.
  - `generateCertificate(alg, expiresAtMs, out, cap)` and
    `networkCreate(options, out, cap)` resolve to the length of the JSON they
    wrote (`{ error, message }` on error: a Promise can't use the thread's
    last error). Pass at least 1 KiB: their results are small, and one that
    doesn't fit becomes an `{ error }` (or -11).
- **Errors:** a negative number is an error code; the error is then
  `lastErrorCode()` / `lastError(out, cap)` (per calling thread).
- Codes: -1 TypeError, -2 SyntaxError, -3 InvalidAccessError,
  -4 InvalidStateError, -5 OperationError, -6 InvalidModificationError,
  -7 NotSupportedError, -8 NotCapable, -9 BadResource, -10 engine poisoned,
  -11 internal error.
- **Events:** `drainSize(maxBytes)` is the size of the batch a drain takes
  now (0: nothing queued; at least the oldest event); `drain(out, cap)` takes
  the events that fit, returns the bytes written (format in
  `src/events.rs`), or the size the oldest needs when it doesn't fit (nothing
  taken). Allocate `drainSize(n)` bytes and drain exactly that batch.
- **Waking:** `setWaker(threadSafeCallback.pointer)`: the callback gets the
  engine's `id()` when events are queued (once until the next drain). A
  `Deno.UnsafeCallback` needs a bare `--allow-ffi`; under a scoped grant,
  poll with `wait(timeoutMs)` (resolves to how many events are queued, as
  soon as one is) and `pending()`.

## Media

Transceivers are named by the key `pcAddTransceiver(pc, argJson)` returns
(`argJson`: the built-in op's `TransceiverArg`). Each call takes the
connection and the key; structured arguments are JSON; a call that answers a
boolean returns 1 or 0; results go to `(out, cap)`:

- `pcTransceivers(pc, out, cap)`, `pcAttachTrack(pc, key, trackJson,
  streamsJson)`, `pcSetNegotiationOptions(pc, policy, alwaysNegotiate)`;
- `transceiverSetDirection(pc, key, direction)`, `transceiverStop`,
  `transceiverSetCodecPreferences(pc, key, codecsJson)`,
  `transceiverSetHeaderExtensions(pc, key, urisJson)`;
- `senderSetTrackCodec(pc, key, codecJsonOrNull)`, `senderSetPaused`,
  `senderSetStreams(pc, key, streamsJson)`, `senderParameters(pc, key, out,
  cap)`, `senderSendDtmf(pc, key, event, durationMs)`;
- `senderWriteRtp(pc, key, data, len)`, `senderWriteFrame(pc, key, data, len,
  durationMs)`, `senderWriteFrameAt(pc, key, data, len, durationMs,
  rtpTimestamp)` (an encoded transform's frame), `senderWriteFake(pc, key,
  stereo)`;
- `senderFakeFrame(pc, key, stereo, out, cap)`: `u32 jsonLen`, the
  `FakeFrame` JSON with `"data": null` (or `null`: no frame yet), then the
  frame's bytes;
- `receiverParameters(pc, key, out, cap)`, `receiverSources(pc, key,
  contributing, out, cap)`, `receiverMuted(pc, key, generation)`,
  `receiverRequestKeyFrame`, and the switches `receiverReadRtp`,
  `receiverReadFrames`, `receiverTransform(pc, key, on)` (`rtp`,
  `mediaframe`, `encodedframe` events, each with its bytes);
- `pcGetStats(pc, key, selected, sender, out, cap)` covers the media stats
  (a sender or receiver as the selector).

## RTCIceTransport

`iceCreate()` (a handle; InvalidStateError before `gateAttach()`),
`iceLocalParameters(ice, out, cap)` (`[ufrag, pwd]`), `iceGather(ice,
serversJson, relayOnly)`, `iceStart(ice, ufrag, pwd, controlling)`,
`iceAddRemoteCandidate(ice, candidate)`, `iceSelectedPair(ice, out, cap)`,
`iceStop(ice)`. Its events (`icecandidate`, `gatheringcomplete`,
`statechange`, `selectedcandidatepairchange`, `rolechange`) come on its
handle, `null` after `iceStop`.

## The permission gate

1. `gateAttach()` (0, or an error code) once the shim can answer. Until then
   every address is refused and `pcCreate` fails with InvalidStateError: a
   connection asks for the interface list as it is made, and a refusal it
   gets is kept for its life.
2. Each new question is a `gaterequest` event on handle 0:
   `{"type":"gaterequest","ticket":7,"kind":"remoteCandidate","dir":"connect","proto":"udp","host":"192.0.2.7","port":4000,"resolvedFrom":null}`.
   `kind` is `iceServer`, `iceServerResolved`, `remoteCandidate`, `sendTo`,
   `tcpDial`, `bind`, `mdns` or `interfaces` (whose `dir`, `proto`, `host`,
   `port` and `resolvedFrom` are `null`); `port` is `null` for a bind.
3. `gateAnswer(ticket, allow, state)`: 0, or -9 when nothing waits for that
   ticket any more (answered already, timed out, or its connection closed).
   `state` (`"denied"`, `"prompt"`, ...) goes into the refusal's message.

The engine waits for the answer: nothing is bound, resolved or sent to that
address before an allow. An answer that doesn't come within 10 s is a
refusal. Answers are remembered for every connection of the engine, so a
question is asked once. ICE servers are asked when a connection first uses
them; a refusal there is an `icecandidateerror`, not a constructor error.

## Calls that finish later

- `pcSetRemoteDescription` and `pcAddIceCandidate` are two-phase: they
  return an operation id (positive) once their arguments are checked, or an
  error code for an argument error (a closed connection, an oversized
  description, an invalid type, a malformed candidate). The outcome is the
  connection's `opdone` event, `{"type":"opdone","op":3}` on success or
  `{"type":"opdone","op":4,"error":{"kind":"NotCapable","message":"..."}}`.
  `kind` is a W3C name (`NotCapable` for a refused address,
  `InvalidStateError` for an operation still waiting when the connection
  closed, ...). Operations finish in the order they were made.
- `networkCreate(options)` resolves to `{"network":3}` once a `port`
  network's sockets are bound (each bind asked of the gate: answer the
  `gaterequest`s meanwhile), or to `{"error":-8,"message":"..."}`.

## Events

Handle 0 (the engine): `gaterequest`. A connection's handle: `icecandidate`,
`icecandidateerror`, `signalingstatechange`, `icegatheringstatechange`,
`iceconnectionstatechange`, `connectionstatechange`, `negotiationneeded`,
`opdone`, `sctpstatechange`, `dtlsstatechange`, `dcopen`, `dcclosing`,
`dcclose`, `dcerror`, `dcsent`, `dcmessage`, `trackmute`, `trackunmute`,
`trackresize`, `rtp`, `keyframerequest`, `encodedframe`, `mediaframe`, and
`null` when its events end (after `pcClose`). The JSON is rtci-host's
`JsEvent`; an event with a `data` key gets the record's bytes as `data`.

`--allow-ffi` gives the library full native rights, scoped grant or not: its
gate is cooperative, not a sandbox.

## Building the bindings

The library needs `panic = "unwind"` (the workspace sets it). With
`dodo-bindgen-cli` 2.0.0 installed, from this directory:

```sh
dodo-bindgen -o bindings/rtci_ffi.ts        # release; -d for a debug build
deno fmt bindings/rtci_ffi.ts bindings/rust_type.ts
```

The CLI builds the cdylib, reads its `DODO_META_*` export table (it does not
load the library), copies it to `bindings/rtci_ffi.<target>.<ext>` and writes
`bindings/rtci_ffi.ts` and `bindings/rust_type.ts`. Its own `deno fmt` step
fails when `-o` names a subdirectory, hence the second command.
