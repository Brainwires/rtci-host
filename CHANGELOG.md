# Changelog

All notable changes to this project are documented in this file. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
project uses [Semantic Versioning](https://semver.org/) (0.x: a minor bump
may break).

## [Unreleased]

### 0.1.0

First release, tested with `rtci` 0.2.

#### Added

- The engine host extracted from the Denext-Deno fork's `ext/webrtc`
  (branch `train/denext34`): `Peer`, `Network`, `IceTransport`, the media
  layer, the fake capture devices, and their tests, with no `deno_core`,
  `deno_permissions`, `deno_net`, `deno_net_route`, `deno_error` or V8
  dependency.
- `NetGate`, the net permission gate (replacing the fork's `NetGuard`):
  `Reach` / `ReachKind` / `Host` / `Proto` / `Direction` describe each
  question, `Verdict` answers it, `DenyAllGate` refuses everything. The
  engine asks synchronously (`decide`; `None` is a refusal); `ask` /
  `ask_interfaces` are reserved for asynchronous gates.
- `NetIo`, the socket factory (UDP, mDNS, TCP listen and connect, DNS, route
  probes), with `PlainNetIo` on the operating system's sockets and the
  `mdns_socket` helper for routed implementations.
- `Error { kind: ErrorKind, message }` in place of the fork's
  `WebRtcError`.
- `JsEvent<P>` / `FakeFrame<P>` hold received bytes as `Payload` (`Bytes`);
  `map_payload` swaps in a front end's own buffer type.
- The `serde` arguments and results the front ends share (`ConfigArg`,
  `IceServerArg`, `CandidateArg`, `DataChannelArg`, `CreatedChannel`,
  `KeygenArg`, `CertificateInfo`, `FingerprintInfo`), `parse_ice_servers`,
  `check_ice_servers`, `needs_tls`.
- Certificate helpers: `generate_certificate`, `certificate_fingerprints`,
  `certificate_to_pem`, `certificate_from_pem`, `expires_ms`,
  `CertificateStore`.
- The engine log-level helpers: `set_engine_log_level`,
  `engine_log_level`, `is_engine_log_target`.
- `Peer` methods for every media call the front ends make
  (`add_transceiver`, `write_frame`, `set_receiver_read_rtp`, ...).
