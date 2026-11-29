# rtci-ffi

[`rtci-host`](../rtci-host) as a dynamic library for JavaScript runtimes that
load WebRTC through plain FFI (`Deno.dlopen`), built with
[dodo-bindgen](https://crates.io/crates/dodo-bindgen) 2.0. A JavaScript shim
(`rtci_webrtc.js`, a later step) builds the W3C API's transport over it.

## Surface

One class, `Engine` (`new Engine("{}")`, disposed with `using` /
`[Symbol.dispose]()`), and `buildId()`. Every method is synchronous except
`generateCertificate` and `wait` (Deno's blocking pool, a Promise).

- Results: a number whose negative values are error codes, or a string that
  is empty on error (successful strings are an SDP or JSON). The error is then
  `lastErrorCode()` / `lastError()` (per calling thread).
- Codes: -1 TypeError, -2 SyntaxError, -3 InvalidAccessError,
  -4 InvalidStateError, -5 OperationError, -6 InvalidModificationError,
  -7 NotSupportedError, -8 NotCapable, -9 BadResource, -10 engine poisoned,
  -11 internal error.
- Events: `setWaker(threadSafeCallback.pointer)`; the callback gets the
  engine's `id()` when events are queued (once until the next `drain`), and
  `drain(maxBytes)` returns them in one buffer (format in `src/events.rs`).
- Permissions: refused until `gateAttach()`; then each new address is a
  `gaterequest` event on handle 0, answered with `gateAnswer(ticket, allow,
  state)`.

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
