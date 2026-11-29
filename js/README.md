# rtci_webrtc.js: the W3C WebRTC API over rtci-ffi

The JavaScript shim (front end B) that gives a Deno runtime without built-in
WebRTC (Dodo, stock Deno) `RTCPeerConnection`, `RTCDataChannel` and the rest of
the W3C API, over the [`rtci-ffi`](../crates/rtci-ffi) library through plain
FFI. The same shim runs on the Denext-Deno fork, which has WebRTC built in
(front end A); there `install({ replace: true })` swaps this one in.

The W3C code is not written here: `vendor/` holds the fork's factories
(`createWebRtc(transport, env)` and its siblings), copied by
`tools/sync_vendor.ts` (`vendor/VENDORED.md`). The shim supplies their two
inputs:

| File               | What                                                                           |
| ------------------ | ------------------------------------------------------------------------------ |
| `mod.ts`           | `install()` / `load()`: opens the library, builds the API, defines the globals |
| `library.ts`       | checksum before `dlopen`, `buildId()` after                                    |
| `auto.ts`          | `import "./js/auto.ts"`: `install()` in one line, in a page or a worker        |
| `clone.ts`         | postMessage: transferred `RTCDataChannel`s, serialized frames and certificates |
| `engine_abi.ts`    | rtci-ffi's buffer convention under the transport's string-returning `Engine`   |
| `transport_ffi.ts` | the `transport`: the ops over `Engine`, the waker, the drain, ref/unref        |
| `events.ts`        | the drain batch format                                                         |
| `gate.ts`          | answers the engine's `gaterequest`s from `Deno.permissions`                    |
| `env.ts`           | the `env`: public globals, vendored primordials and webidl; `DELTAS`           |
| `errors.ts`        | error codes to front end A's exception classes                                 |

```ts
import { install } from "./js/mod.ts";

const webrtc = await install(); // or install({ prompt: false, replace: true })
const pc = new RTCPeerConnection();
const channel = pc.createDataChannel("chat");
// ...
webrtc.dispose(); // closes every connection, removes the globals
```

`install(options)`:

- `replace` (default `false`): replace globals that already exist.
- `prompt` (default `true`): ask the user when a permission is `prompt`; `false`
  allows only what is granted.
- `sha256`: the library's SHA-256, pinned in code (wins over the `.sha256`
  file). `integrity: "if-present"` accepts a library with no checksum.
- `bindings`: the generated `rtci_ffi.ts` (default
  `crates/rtci-ffi/bindings/rtci_ffi.ts`); the library sits beside it.
- `wake` (default `"auto"`): how the engine wakes JavaScript. `"auto"` uses the
  thread-safe callback under a bare `--allow-ffi` (or `--allow-all`) and polls
  otherwise; `"thread-safe"` / `"poll"` force one. `api.wake` says which ran.
- `logLevel`: the engine's log level at start.
- `engine` (default `"shared"`): the process-wide engine, shared with workers;
  `"own"` starts one for this realm alone.

`load(options)` builds the same API without touching any global
(`api.classes.RTCPeerConnection`, `api.webrtc` for `Deno.webrtc`).

## What works

Data channels (B1/B2), media (B3), and workers, transferred channels and encoded
transforms (B4, below): every op but a standalone `RTCIceTransport`'s.

| Op (`op_webrtc_*`)                                                                                                                                                                                                                          | Over                                                                                                                                                                                                                     |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `pc_create`, `pc_close`, `pc_create_offer`, `pc_create_answer`, `pc_set_local_description`, `pc_descriptions`, `pc_set_ice_servers`, `pc_get_stats`, `pc_selected_pair`, `pc_ice_selected_pair`, `pc_create_data_channel`, `pc_next_events` | `Engine.pc*`, events from the drain                                                                                                                                                                                      |
| `pc_set_remote_description`, `pc_add_ice_candidate`                                                                                                                                                                                         | `Engine.pc*`: a negative result throws; an operation id returns a Promise settled by the connection's `opdone` event (InvalidStateError if the connection closes first); the shared factory doesn't await it yet (below) |
| `dc_send`, `dc_close`, `dc_id`, `dc_set_low_threshold`                                                                                                                                                                                      | `Engine.dc*`                                                                                                                                                                                                             |
| `generate_certificate`, `certificate_to_pem`, `certificate_from_pem`, `certificate_drop`                                                                                                                                                    | `Engine.*Certificate*`                                                                                                                                                                                                   |
| `capabilities`, `fake_media_devices`, `set_log_level`                                                                                                                                                                                       | `Engine.*`                                                                                                                                                                                                               |
| `network_addresses`, `network_tcp_addresses`, `network_close`                                                                                                                                                                               | `Engine.network*`                                                                                                                                                                                                        |
| `network_create`                                                                                                                                                                                                                            | NotSupportedError for now: `Engine.networkCreate` is asynchronous and the factory's `createNetwork` synchronous; the transport's `createNetwork()` is ready for a factory that awaits it                                 |
| `pc_set_negotiation_options`                                                                                                                                                                                                                | `Engine.pcSetNegotiationOptions`                                                                                                                                                                                         |
| `pc_transceivers`, `pc_add_transceiver`, `pc_attach_track`, `transceiver_set_direction`, `transceiver_stop`, `transceiver_set_codec_preferences`, `transceiver_set_header_extensions`                                                       | `Engine.pcTransceivers` / `pcAddTransceiver` / `pcAttachTrack` / `transceiver*` (arguments as JSON)                                                                                                                      |
| `sender_parameters`, `sender_set_paused`, `sender_set_streams`, `sender_set_track_codec`, `sender_send_dtmf`, `receiver_parameters`, `receiver_sources`, `receiver_muted`, `receiver_request_key_frame`                                     | `Engine.sender*` / `receiver*`; booleans come back as 1 / 0                                                                                                                                                              |
| `sender_write_rtp`, `sender_write_frame`, `sender_write_frame_at`, `sender_write_fake`                                                                                                                                                      | `Engine.senderWrite*`: the bytes and their length, no copy in JavaScript                                                                                                                                                 |
| `sender_fake_frame`                                                                                                                                                                                                                         | `Engine.senderFakeFrame` into the result buffer: `u32 jsonLen`, the `FakeFrame` JSON, its bytes (copied out as `data`)                                                                                                   |
| `receiver_read_rtp`, `receiver_read_frames`, `receiver_transform`                                                                                                                                                                           | `Engine.receiver*`; the packets and frames arrive as `rtp` / `mediaframe` / `encodedframe` events with their bytes                                                                                                       |
| `fake_media_devices` + `navigator.mediaDevices`                                                                                                                                                                                             | the fake capture devices (`DENO_FAKE_MEDIA_DEVICES=1`, read by the library); `MediaDevices`, `MediaDeviceInfo`, `InputDeviceInfo`, `OverconstrainedError` on the window's global                                         |

## What doesn't

Every op the vendored factories call is implemented (`UNSUPPORTED` is empty).
`Deno.webrtc.createNetwork()` still throws `NotSupportedError` until the shared
factory awaits it (below).

## Workers, transferred channels, encoded transforms

Workers load the shim too, with one line (`import "./js/auto.ts";`, which is
`await install()`), and that also gives them `RTCPeerConnection`. A worker's
global gets `RTCRtpScriptTransformer`, `RTCTransformEvent`,
`KeyFrameRequestEvent` and `onrtctransform`; the window's
`RTCRtpScriptTransform`, `RTCRtpSFrameEncryptor` / `Decryptor` and
`navigator.mediaDevices`; both the encoded frames and the SFrame streams.

- **One engine for the process.** `install()` / `load()` take the process-wide
  engine (`Engine.shared`, option `engine: "shared"`, the default): the main
  thread and every worker run one engine thread. Each realm's handle has its own
  events, waker and permission gate (a worker answers with its own permissions)
  and reaches only the connections it made. `engine: "own"` starts a thread for
  the realm alone.
- **Transferring a data channel** (`worker.postMessage(dc, [dc])`, or over a
  `MessagePort`, or a worker's `postMessage`). The runtime transfers only types
  it knows, so `install()` wraps `postMessage` on `Worker`, `MessagePort` and
  the worker global scope. A channel in the transfer list runs the vendored
  `05_transfer.js` transfer steps (the original is detached: `readyState`
  `"closed"`) and travels as a token holding a `MessagePort` and the channel's
  data holder; the receiving realm's shim (a `data` accessor on
  `MessageEvent.prototype`) runs the receiving steps and hands the app an
  `RTCDataChannel`. As in front end A, the channel stays with its connection:
  the connection's realm forwards the channel's events over the port, and the
  received channel's `send()` / `close()` / `bufferedAmountLowThreshold` go back
  over it. The receiving realm needs no engine.
- **Encoded transforms and SFrame.**
  `sender.transform = new
  RTCRtpScriptTransform(worker, options)` posts the
  transform's port to the worker; the worker's shim takes that message in a
  `message` listener and fires `rtctransform`. Frames cross as tokens too (front
  end A's `hostObjectBrand` serializer, run by the shim), so the worker gets
  `RTCEncodedAudioFrame` / `RTCEncodedVideoFrame` objects, and so does any
  `postMessage` of a frame between realms with the shim. A sender's frames are
  the fake devices' (`sender_fake_frame`); a receiver's are its RTP put back
  together (`receiver_transform`). SFrame is the vendored `04_sframe.js` over
  them.

## Known differences from the built-in front end

`DELTAS` in `env.ts` lists them (plan section 11, item 10):

- `isTrusted` is `false` on every event the shim fires.
- `markNotSerializable` is a no-op: `structuredClone()` of an
  `RTCSessionDescription`, `RTCIceCandidate`, `RTCError`, `RTCStatsReport`,
  `RTCIceCandidatePair` or `RTCRtp*` object copies it instead of throwing a
  `DataCloneError`.
- No host-object brand the runtime knows: transferring a channel and serializing
  a frame or certificate work through `postMessage` once `install()` has wrapped
  it (above), in realms that installed the shim; `structuredClone()` (and an API
  from `load()` without `install()`) can't: a channel isn't transferable there,
  and a frame or certificate clones to a plain object. `install()` adds a `data`
  accessor to `MessageEvent.prototype` (its tokens are turned back on first
  read).
- A worker's shim takes an `RTCRtpScriptTransform`'s message in a `message`
  listener it adds at `install()`: listeners the worker added before it loaded
  the shim see that message first.
- The isolated IdP worker (WebRTC Identity) needs `Worker`'s `deno.permissions`
  (`--unstable-worker-options`); without it the IdP fails with
  `idp-load-failure`, never in a worker with the app's permissions. The proxy
  runs from a `blob:` URL.
- `fetch`, `Worker`, `crypto`, timers, streams, events are the globals as they
  were at install; primordials are captured at install too.
- The factories' timers are ordinary timers (`deno test`'s op sanitizer sees
  them).
- Text messages are decoded with `ignoreBOM`.
- Received payloads are copied once (the drain) and each event is JSON.

## Permissions

```sh
deno run --unstable-ffi \
  --allow-ffi=/abs/path/rtci_ffi.<target>.<so|dylib|dll> \
  --allow-read=/abs/path/rtci_ffi.<target>.<so|dylib|dll>,/abs/path/rtci_ffi.<target>.<so|dylib|dll>.sha256 \
  --allow-net=... app.ts
```

The grant can be scoped to the one library. Every value crosses in buffers the
shim owns (`engine_abi.ts`, rtci-ffi's `src/buf.rs`): strings in as
length-prefixed buffers, bytes in as a `Uint8Array` and its length, results out
into a `Uint8Array` the shim passes, with `takeResult` for one that didn't fit.
The Deno FFI the shim uses, and what each needs (Deno 2.9's `ext/ffi`):

| API                                         | Permission check                               |
| ------------------------------------------- | ---------------------------------------------- |
| `Deno.dlopen(path, symbols)`                | `--allow-ffi` covering `path` (a scoped grant) |
| a symbol call (`buffer`, number, `pointer`) | none beyond the `dlopen`                       |
| a `nonblocking` symbol call (`wait`, ...)   | none beyond the `dlopen`                       |
| `Deno.UnsafeCallback.threadSafe` (waker)    | bare `--allow-ffi`: used only when granted     |
| `UnsafeCallback.ref()` / `.unref()`         | none                                           |
| `Deno.UnsafePointer*`, `UnsafeFnPointer`    | bare `--allow-ffi`: never used                 |
| `Deno.permissions.querySync/requestSync`    | none (they are how the gate answers)           |

Under a scoped grant the engine can't call JavaScript back, so the transport
polls: a `nonblocking` `Engine.wait(50)` while events are awaited (it returns as
soon as one is queued), an unref'd 50 ms timer when idle.

## The permission gate

The library asks the shim before every bind, connect, DNS lookup and first send
to a new address, as `gaterequest` events on handle 0:

1. The engine starts lazily, on the first op that needs it; `gateAttach()` comes
   before any connection exists (an unattached gate's refusal is cached for the
   connection's life).
2. The waker wakes JavaScript; the transport drains, and for each request builds
   the descriptor: `net-connect` / `net-listen` on the Denext-Deno fork (probed
   once), `net` on Dodo and stock Deno; `sys` `networkInterfaces` for
   `interfaces`; IPv6 hosts bracketed, the port left out for an ephemeral bind.
3. `Deno.permissions.querySync`; a `prompt` state is `requestSync`'d unless
   `prompt: false`. A resolved ICE server is allowed when its IP is not denied
   and the IP or its name is granted.
4. `engine.gateAnswer(ticket, allow, state)`. Anything but `granted`, and any
   exception, is a refusal. A request the shim never answers is refused by the
   engine after 10 s.

The engine waits for the answer: nothing is bound, resolved or sent to an
address before an allow, and its answers are remembered for every connection of
the engine. The shim keeps no cache of its own: `Deno.permissions` is the source
(it remembers a prompt's outcome itself, and a `revoke()` takes effect for the
next question). A late or duplicate answer (`-9`) is ignored.

ICE servers: rtci-ffi asks about a server only when a connection first uses it
(a refusal is an `icecandidateerror`), so the transport asks about each server
URL itself before `pcCreate` / `pcSetIceServers`, and throws `NotCapable` as the
built-in constructor and `setConfiguration()` do.

## Waiting on the shared factories

The vendored factories (fork `26cd7de029`) call `pc_set_remote_description`,
`pc_add_ice_candidate` and `network_create` synchronously, as front end A's ops
were. Over rtci-ffi's asynchronous gate:

- `setRemoteDescription()` / `addIceCandidate()` resolve when the engine has
  taken the call, not when its `opdone` arrives, and an `opdone` error (a
  refused candidate, `NotCapable`) doesn't reach the caller. The transport
  returns the Promise (already marked handled), so the factories need only
  `await` it: one line each in `01_webrtc.js` on the fork, then a re-sync.
- `Deno.webrtc.createNetwork()` must become asynchronous in the factory (or get
  an awaiting entry point) to use `createNetwork()`.

## Tests

```sh
cd js   # the tests take js/deno.json's imports (from the root: --config js/deno.json)
deno task test:unit        # no library needed: fake engine, gate, drain, errors, vendored factories
deno task check            # type-check
deno task vendor:check /path/to/fork   # the vendored files match the fork

# Over the real library (build it first: crates/rtci-ffi/README.md):
deno task checksum
LIB=$PWD/../crates/rtci-ffi/bindings/rtci_ffi.$(deno eval -p Deno.build.target).so
# the grant scoped to the library (polling):
deno test --unstable-ffi --allow-ffi=$LIB \
  --allow-read=$PWD/../crates/rtci-ffi/bindings/,$PWD/../crates/rtci-ffi/Cargo.toml \
  --allow-net=127.0.0.1 --allow-sys=networkInterfaces --no-prompt \
  tests/loopback_test.ts
# a bare grant (the thread-safe waker):
deno test --unstable-ffi --allow-ffi \
  --allow-read=$PWD/../crates/rtci-ffi/bindings/,$PWD/../crates/rtci-ffi/Cargo.toml \
  --allow-net=127.0.0.1 --allow-sys=networkInterfaces --no-prompt \
  tests/loopback_test.ts
# media over the fake capture devices (the library reads the variable):
DENO_FAKE_MEDIA_DEVICES=1 deno test --unstable-ffi --allow-ffi=$LIB \
  --allow-read=$PWD/../crates/rtci-ffi/bindings/,$PWD/../crates/rtci-ffi/Cargo.toml \
  --allow-net=127.0.0.1 --allow-sys=networkInterfaces --no-prompt \
  tests/media_loopback_test.ts
# a standalone RTCIceTransport pair:
deno test --unstable-ffi --allow-ffi=$LIB \
  --allow-read=$PWD/../crates/rtci-ffi/bindings/,$PWD/../crates/rtci-ffi/Cargo.toml \
  --allow-net=127.0.0.1 --allow-sys=networkInterfaces --no-prompt \
  tests/ice_loopback_test.ts
# workers: a transferred channel, a worker's own connections, a transform:
DENO_FAKE_MEDIA_DEVICES=1 deno test --unstable-ffi --allow-ffi=$LIB \
  --allow-read=$PWD/../crates/rtci-ffi/bindings/,$PWD/../crates/rtci-ffi/Cargo.toml,$PWD \
  --allow-net=127.0.0.1 --allow-sys=networkInterfaces --no-prompt \
  tests/worker_test.ts
# and with no net permission (the "nothing connects" case):
deno test --unstable-ffi --allow-ffi=$LIB \
  --allow-read=$PWD/../crates/rtci-ffi/bindings/ --no-prompt tests/loopback_test.ts
```
