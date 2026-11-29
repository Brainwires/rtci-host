# Front end A (fork `ext/webrtc`, step F1): what stays, and how it maps

Written against `rtci-host` 0.1.0 (this repo) and the fork's
`train/denext34` (`3f2f73f5cf`). Line numbers are that train's
`ext/webrtc/lib.rs`. Not applied to the fork.

## 1. Files

Delete from `ext/webrtc`: `peer.rs`, `media.rs`, `media_sink.rs`,
`encoded_frames.rs`, `ice_transport.rs`, `net.rs`, `ecn.rs`,
`header_extensions.rs`, `fake_media.rs`, `fake_media/`, `tests.rs`.
They live in `rtci-host` now, with the engine tests.

Keep:

- `lib.rs`: `extension!` (ops list and `lazy_loaded_js` unchanged),
  `op_webrtc_data_globals` + `data_global_getter` (209-275, V8), the three
  resources, the per-`OpState` certificate store, `tls_config` (464-486),
  `WebRtcError` (the class mapping), and the ops as one-liners (section 6).
- New `gate.rs`: `PermissionsGate` (section 3), the code that was
  `PermissionsGuard` (312-341).
- New `io.rs`: `RoutedNetIo` (section 4).
- The JS files and `lib.deno_webrtc.d.ts`: unchanged in F1 (apart from the
  plan's `opdone` change, which comes with H2).

`ext/webrtc/clippy.toml` (Deno's file-system lint list) stays with the
fork. It was not copied to `rtci-host`.

## 2. Cargo.toml

```toml
rtci-host = "0.1"     # workspace: rtci-host = "0.1"
```

Still needed: `deno_core`, `deno_error`, `deno_net` (`DefaultTlsOptions`,
`resolve_addr`), `deno_net_route`, `deno_permissions`, `deno_tls`,
`rustls` (the `Arc<ClientConfig>`), `serde`, `serde_json` (the
`serde_json::Value` results), `thiserror`, `tokio` (`spawn_blocking` for
key generation and the routed connect).

Now unused: `aws-lc-rs`, `bytes` (unless named), `log`, `netif`,
`quinn-udp`, `rtci` (unless F1 names `RTCCertificate` or
`RTCDataChannelInit`; the helpers below avoid it), `rustls-tokio-stream`,
`socket2`, `libc`, `windows-sys`.

`rtci-host` itself brings `deno_unsync` 0.4 (already in the fork's lock at
0.4.4) and `tokio-util` 0.7 (0.7.16 in the lock).

## 3. `gate.rs`: `PermissionsGate` implements `rtci_host::NetGate`

```rust
pub struct PermissionsGate(pub RefCell<PermissionsContainer>);

impl NetGate for PermissionsGate {
  fn decide(&self, r: &Reach) -> Option<Verdict> {
    let mut perms = self.0.borrow_mut();
    let result = match (&r.dir, &r.host) {
      // SendTo, RemoteCandidate, IceServerResolved, Mdns (224.0.0.251:5353):
      // exactly the old PermissionsGuard::connect
      (Direction::Connect, Host::Ip(ip)) => {
        let port = r.port.unwrap_or(0);
        let host = ip.to_string();
        perms
          .check_net_connect(&(host.as_str(), Some(port)), API_NAME)
          .and_then(|()| perms.check_net_connect_resolved(ip, port, API_NAME))
      }
      // Bind and Mdns (0.0.0.0): the old PermissionsGuard::listen. Bind
      // reaches carry port None, as the old check did.
      (Direction::Listen, Host::Ip(ip)) => {
        let host = ip.to_string();
        perms.check_net_listen(&(host.as_str(), None), API_NAME)
      }
      // IceServer (a URL host before DNS): only from
      // rtci_host::check_ice_servers.
      (_, Host::Name(name)) => {
        perms.check_net_connect(&(name.as_str(), r.port), API_NAME)
      }
    };
    Some(match result {
      Ok(()) => Verdict::Allow,
      Err(e) => Verdict::Deny(e.to_string()),
    })
  }

  fn interfaces(&self) -> Option<Verdict> {
    Some(match self.0.borrow().check_sys("networkInterfaces", API_NAME) {
      Ok(()) => Verdict::Allow,
      Err(e) => Verdict::Deny(e.to_string()),
    })
  }
  // ask / ask_interfaces: keep the defaults (they answer from decide).
}
```

`decide` always returns `Some`, so behaviour matches today's guard. `ask`
only matters once H2 lands.

ICE server URL checks (`ice_server_specs`, 383-404): two options.

- Keep the direct `permissions.check_net_connect(&(spec.host, Some(spec.port)))?`
  after `rtci_host::parse_ice_servers(&config.ice_servers)?`. The error stays a
  `PermissionCheckError` with its own JS class (`#[class(inherit)]`), as today.
  **Recommended for F1** (no behaviour change).
- Or call `rtci_host::check_ice_servers(&gate, &specs)?`. A refusal then comes
  back as `ErrorKind::NotCapable` carrying `e.to_string()`. That is the same
  class for a plain denial, but a different one for any other
  `PermissionCheckError` variant.

## 4. `io.rs`: `RoutedNetIo` implements `rtci_host::NetIo` (fork only)

Each method tries the kernel sandbox broker first, then falls back to
`rtci_host::PlainNetIo`. That fallback is the unrouted path the old code
took inline.

| Method | Routed path (moved from) |
| --- | --- |
| `bind_udp(addr, opts)` | `deno_net_route::open_udp(&UdpOpen { bind: addr, connect: None, host: None, reuse_address: false, reuse_port: false, ipv6_only: opts.ipv6_only.then_some(true) })` → `UdpSocket::from_std(s?)` (old `peer::bind_udp`). The engine passes `UdpOpts::for_addr(addr)`, so `ipv6_only == addr.is_ipv6()` as before. |
| `bind_mdns(hosts)` | `open_udp(&UdpOpen { bind: 0.0.0.0:5353, connect: None, host: None, reuse_address: true, reuse_port: true, ipv6_only: None })`, then `rtci_host::mdns_socket(socket2::Socket::from(s), /* bound */ true, hosts)` (old `peer::bind_mdns`'s `is_routed` branch). |
| `bind_tcp(addr)` | `deno_net_route::tcp_listener(&TcpBind { addr, host: None, reuse_port: false, backlog: 128, ipv6_only: addr.is_ipv6().then_some(true) })` → `TcpListener::from_std(l?)` (old `net::bind_tcp`). |
| `connect_tcp(bind, to, host)` | if `deno_net_route::route().is_some()`: `TcpConnect { addr: to, host: host.map(str::to_string), local: bind.map(\|ip\| SocketAddr::new(ip, 0)) }` through `spawn_blocking(deno_net_route::connect_tcp)`, then `TcpStream::from_std`. This covers both old sites: the ICE-TCP dial (`peer::connect_tcp`, host `None`, `bind` already family-filtered by the engine) and the TURN stream (`deno_net::routed::connect_tcp_stream(server, Some(host))`, bind `None`). The engine sets `nodelay` itself. |
| `resolve(host, port)` | `deno_net::resolve_addr::resolve_addr(host, port).await.map(Iterator::collect)` (old `add_server`). |
| `route_probe(peer)` | `PlainNetIo.route_probe(peer)`. The old `route_to` was never routed. |

## 5. Errors, buffers, threading

**`WebRtcError` from `ErrorKind`.** Keep the enum and its `#[class]`
attributes, including `Permission` (`"NotCapable"`), `PermissionCheck` and
`Resource`, and add:

```rust
impl From<rtci_host::Error> for WebRtcError {
  fn from(e: rtci_host::Error) -> Self {
    use rtci_host::ErrorKind as K;
    let m = e.message;
    match e.kind {
      K::Type => Self::Type(m),
      K::Syntax => Self::Syntax(m),
      K::InvalidAccess => Self::InvalidAccess(m),
      K::InvalidState => Self::InvalidState(m),
      K::Operation => Self::Operation(m),
      K::InvalidModification => Self::InvalidModification(m),
      K::NotSupported => Self::NotSupported(m),
      K::NotCapable => Self::Permission(m),
      _ => Self::Operation(m), // Internal (unused by the engine today); ErrorKind is non_exhaustive
    }
  }
}
```

After that, `?` works on every `rtci_host` call.

**`ToJsBuffer` from `Bytes`.** `JsEvent<P = Payload>` and `FakeFrame<P =
Payload>` are generic over how bytes are held. The old `Payload` handed its
`Vec` to V8 as a `ToJsBuffer` with no copy. Do the same with:

```rust
fn js(p: rtci_host::Payload) -> ToJsBuffer {
  ToJsBuffer::from(Vec::from(p.into_bytes())) // no copy: the Bytes is unique
}
// op_webrtc_pc_next_events -> Result<Option<Vec<JsEvent<ToJsBuffer>>>, _>
Ok(peer.next_events().await.map(|v| v.into_iter().map(|e| e.map_payload(js)).collect()))
// op_webrtc_sender_fake_frame -> Result<Option<FakeFrame<ToJsBuffer>>, _>
Ok(peer(state, rid)?.fake_frame(key, stereo)?.map(|f| f.map_payload(js)))
```

(`FakeFrame` is `rtci_host::media_types::FakeFrame`.)

**No `LocalSet` needed (this corrects plan 1.1).** Deno's runtime is a
current-thread tokio runtime *without* a `LocalSet`
(`runtime/tokio_util.rs`, `create_and_run_current_thread`), and
`deno_core::unsync::spawn` is `deno_unsync::spawn`, which spawns on the
runtime and masks `Send`. A plain `tokio::task::spawn_local` would panic
there. `rtci-host`'s internal spawn checks the runtime flavour: on a
current-thread runtime it calls `deno_unsync::spawn` (exactly today's
behaviour), and on any other runtime it falls back to `spawn_local`, which
needs a `LocalSet`. Workers are also current-thread runtimes, so F1 needs
nothing here.

**Logger.** `cli/lib/util/logger.rs` (lines 179, 202, 223, 363-386) calls
`deno_webrtc::{engine_log_level, is_engine_log_target,
set_engine_log_level}`. Re-export them from `deno_webrtc`:
`pub use rtci_host::{engine_log_level, is_engine_log_target,
set_engine_log_level};`. `set_engine_log_level` now returns
`rtci_host::Error`, and the logger only `unwrap()`s it or asks `is_err()`.
`op_webrtc_set_log_level` maps the error with `?`.

The host's own records now log under `rtci_host::*` (they were
`deno_webrtc::*`). `is_engine_log_target` excludes `rtci_host`, so they
still follow `DENO_LOG` and not `setLogLevel`. If you want the logger test
to pin this, add `assert!(!deno_webrtc::is_engine_log_target("rtci_host::peer"))`.

## 6. Op call sites

`peer(state, rid)` / `ice_transport(..)` and the resources keep their
shapes. `Peer`, `Network` and `IceTransport` are the same `Rc` types with
an extra constructor argument.

| Op (line) | New body |
| --- | --- |
| `op_webrtc_pc_create` (406) | `let specs = rtci_host::parse_ice_servers(&config.ice_servers)?;` + the direct permission check (section 3); `tls` if `rtci_host::needs_tls(&specs)`; certificates via `store.get(id)?` plus the `expires <= now` check (InvalidAccess, unchanged); `config.bundle_policy()`; `network` via `config.network` (a `u32` = `ResourceId`); `Peer::new(PeerOptions { .., relay_only: config.relay_only(), .. }, Rc::new(PermissionsGate(..)), Rc::new(RoutedNetIo))?` |
| `op_webrtc_pc_set_ice_servers` (1290) | same parsing; `peer.set_ice_servers(specs, config.relay_only(), tls)` |
| `create_offer` / `create_answer` / `set_local_description` / `set_remote_description` / `add_ice_candidate` / `descriptions` / `get_stats` / `max_message_size` / `close` | unchanged one-liners (`CandidateArg` is `rtci_host::CandidateArg`) |
| `op_webrtc_pc_create_data_channel` (586) | `is_closed` check kept; `let init = arg.to_init()?; let (channel, id) = peer.create_data_channel(&arg.label, init)?; Ok(CreatedChannel { channel, id })` (`rtci_host::{DataChannelArg, CreatedChannel}`) |
| `op_webrtc_pc_next_events` (620) | `map_payload(js)` (section 5) |
| `dc_send` / `dc_id` / `dc_set_low_threshold` / `dc_close` | unchanged |
| Certificate store (722-747) | `state.put(rtci_host::CertificateStore::default())` lazily as today; `store.get(id)`, `store.remove(id)`, `store.insert(cert) -> CertificateInfo` (replaces `certificate_info`, 778) |
| `op_webrtc_generate_certificate` (908) | `spawn_blocking(move \|\| rtci_host::generate_certificate(&alg, expires_at_ms))`, then `store.insert(cert)` |
| `op_webrtc_certificate_to_pem` (925) | `rtci_host::certificate_to_pem(&store.get(id)?)` |
| `op_webrtc_certificate_from_pem` (936) | `store.insert(rtci_host::certificate_from_pem(&pem)?)` |
| `op_webrtc_capabilities` (953) | `rtci_host::media_types::capabilities(&kind, sender)` |
| `pc_add_transceiver` | `peer.add_transceiver(arg)` |
| `pc_attach_track` | `peer.attach_track(key, track, streams)` |
| `pc_transceivers` | `peer.transceivers()` (returns empty when closed, as the op did) |
| `transceiver_set_direction` | `peer.set_transceiver_direction(key, &direction)` |
| `transceiver_stop` | `peer.stop_transceiver(key)` |
| `transceiver_set_codec_preferences` | `peer.set_codec_preferences(key, codecs)` |
| `transceiver_set_header_extensions` | `peer.set_header_extensions_to_negotiate(key, uris)` |
| `pc_set_negotiation_options` | `peer.set_negotiation_options(&policy, always)` |
| `sender_set_track_codec` | `peer.set_sender_track_codec(key, codec)` |
| `sender_set_paused` | `peer.set_sender_paused(key, paused)` |
| `sender_set_streams` | `peer.set_sender_streams(key, streams)` |
| `sender_parameters` / `receiver_parameters` / `receiver_sources` | same-named `Peer` methods |
| `sender_write_rtp` / `write_frame` / `write_fake` / `reserve_frame` / `write_frame_at` | same-named `Peer` methods (`write_frame_at` takes the `u32` timestamp) |
| `sender_fake_frame` | `peer.fake_frame(key, stereo)` + `map_payload(js)` |
| `receiver_transform` | `peer.set_receiver_transform(key, on)` |
| `receiver_read_rtp` | `peer.set_receiver_read_rtp(key, on)` |
| `receiver_read_frames` | `peer.set_receiver_read_frames(key, on)` |
| `receiver_muted` | `peer.set_receiver_muted(key, generation)` |
| `sender_send_dtmf` | `peer.send_dtmf(key, event, duration_ms)` (the `min(15)` moved inside) |
| `receiver_request_key_frame` | `peer.request_key_frame(key)` |
| `op_webrtc_fake_media_devices` | `rtci_host::fake_media_devices()` |
| `pc_selected_pair` / `pc_ice_selected_pair` | unchanged (`rtci_host::SelectedPair`) |
| `op_webrtc_ice_create` | `IceTransport::new(Rc::new(PermissionsGate(..)), Rc::new(RoutedNetIo))?` |
| `op_webrtc_ice_gather` | `parse_ice_servers` + the direct permission check, then `transport.gather(relay_only)` |
| other `ice_*` ops | unchanged (`rtci_host::IceEvent` for `ice_next_events`) |
| `op_webrtc_network_create` | `let options = NetworkOptions::parse(arg)?; Network::new(options, &PermissionsGate(..), &RoutedNetIo)?` (`rtci_host::{NetworkArg, NetworkOptions, Network}`) |
| `network_addresses` / `tcp_addresses` / `network_close` | unchanged |
| `op_webrtc_set_log_level` | `rtci_host::set_engine_log_level(level)?` |

## 7. F1 definition of done, adjusted

`cargo test -p deno_webrtc` no longer has the engine tests: they moved to
`rtci-host`. F1 should run `cargo test -p rtci-host` (from this repo, or
through a `[patch.crates-io]` in a scratch worktree) as well as the
fork's unit `webrtc_*` tests and WPT webrtc.

## 8. For H2

- `Reach` / `ReachKind` already carry what the async gate needs. `TcpDial`
  is defined but not emitted yet: ICE-TCP dials go through the send-path
  `SendTo` check with `Proto::Tcp`, as before.
- `NetGate::ask` / `ask_interfaces` have default bodies, so adding async
  call sites won't break `PermissionsGate`.
- Plan 1.3's `GateToken` parameter on `NetIo` methods is **not** in 0.1.
  Adding it changes `NetIo`'s signatures (a 0.x minor bump, `RoutedNetIo`
  and `PlainNetIo` adapt).
- The engine's synchronous check is the crate-private `GateExt::check`
  (`decide`, with `None` as a refusal). The send-path sites are
  `Core::permit` (peer.rs) and `IceCore::permit` (ice_transport.rs). The
  awaitable sites are `Peer::set_remote_description` /
  `add_ice_candidate` (RemoteCandidate), `add_server`
  (IceServerResolved), `mdns_permitted`, `net::bind_plan` and
  `ice_transport::host_addresses` (Bind).

## 9. Taking rtci-host 0.2 (rtci 0.4)

- `Cargo.toml`: `rtci-host = "0.2"`, and `rtci = "0.4"` wherever the fork
  names rtci itself (its lockfile moves every `rtci-*` crate to 0.4.0
  together). rtci 0.4 removes and changes no API, so code the fork writes
  against rtci types still builds.
- No `rtci-host` API changed: `JsEvent` has no new variant, `Peer`,
  `NetIo`, `NetGate` and the media methods keep their signatures. The JS
  files need nothing.
- Datagram-too-big reports need nothing from the front end: the host's own
  send path recognises `EMSGSIZE` / `WSAEMSGSIZE` on the sockets `NetIo`
  hands it (`RoutedNetIo`'s included, as long as a refused send comes back
  as that OS error) and tells the engine; `OnPathMtuExceeded` stays inside
  the host (no W3C event).
- WPT expectations to recheck: anything reading a received packet's
  `mid` / `rid` header extensions after the first RTCP report (rtci 0.4
  stops sending them, as libwebrtc does), and RTCP BYE timing in tests
  that call the engine's `replace_track(None)` directly (the host does not).
