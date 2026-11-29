# rtci-ffi

[`rtci-host`](../rtci-host) as a dynamic library for JavaScript runtimes that
load WebRTC through plain FFI (`Deno.dlopen`), built with
[dodo-bindgen](https://crates.io/crates/dodo-bindgen) 2.0. A JavaScript shim
(`rtci_webrtc.js`, a later step) builds the W3C API's transport over it.

## Surface

One class, `Engine` (`new Engine("{}")`, disposed with `using` /
`[Symbol.dispose]()`), and `buildId()`. Every method is synchronous except
`generateCertificate`, `networkCreate` and `wait` (Deno's blocking pool, a
Promise). Disposing waits for those to settle.

- Results: a number whose negative values are error codes, or a string that
  is empty on error (successful strings are an SDP or JSON). The error is then
  `lastErrorCode()` / `lastError()` (per calling thread). The Promise calls
  resolve to JSON with `{ error, message }` on error instead.
- Codes: -1 TypeError, -2 SyntaxError, -3 InvalidAccessError,
  -4 InvalidStateError, -5 OperationError, -6 InvalidModificationError,
  -7 NotSupportedError, -8 NotCapable, -9 BadResource, -10 engine poisoned,
  -11 internal error.
- Events: `setWaker(threadSafeCallback.pointer)`; the callback gets the
  engine's `id()` when events are queued (once until the next `drain`), and
  `drain(maxBytes)` returns them in one buffer (format in `src/events.rs`).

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

`--allow-ffi` gives the library full native rights: its gate is cooperative,
not a sandbox.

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
