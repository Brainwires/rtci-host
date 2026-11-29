// Copyright 2026 the Denext authors. MIT OR Apache-2.0.

//! The engine's log level (`Deno.webrtc.setLogLevel`): which records of the
//! `rtci` crates a host's logger shows.

use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use crate::error::Error;
use crate::error::ErrorKind;

/// How verbose the engine's log is, as a `log::LevelFilter` (0 = off, the
/// default). Process-wide, like the log.
static ENGINE_LOG_LEVEL: AtomicUsize = AtomicUsize::new(0);

const LOG_LEVELS: [log::LevelFilter; 6] = [
  log::LevelFilter::Off,
  log::LevelFilter::Error,
  log::LevelFilter::Warn,
  log::LevelFilter::Info,
  log::LevelFilter::Debug,
  log::LevelFilter::Trace,
];

/// Whether a log record comes from the WebRTC engine (the `rtci` and `rtci_*`
/// crates), whose records [`set_engine_log_level`] governs. This crate's own
/// records (`rtci_host::*`) are not the engine's: they follow the host's
/// log filter, as they did inside the Deno extension.
pub fn is_engine_log_target(target: &str) -> bool {
  if target == "rtci_host" || target.starts_with("rtci_host::") {
    return false;
  }
  target == "rtci"
    || target.starts_with("rtci::")
    || target.starts_with("rtci_")
}

/// The engine's log level (off by default: its outcomes are
/// `RTCPeerConnection` events). A host's logger shows engine records at or
/// above it, and no others.
pub fn engine_log_level() -> log::LevelFilter {
  LOG_LEVELS
    .get(ENGINE_LOG_LEVEL.load(Ordering::Relaxed))
    .copied()
    .unwrap_or(log::LevelFilter::Off)
}

/// Sets the engine's log level by name: `off`, `error`, `warn`, `info`,
/// `debug` or `trace` (a [`ErrorKind::Type`] error for any other).
pub fn set_engine_log_level(name: &str) -> Result<(), Error> {
  let Some(index) = LOG_LEVELS
    .iter()
    .position(|l| l.as_str().eq_ignore_ascii_case(name))
  else {
    return Err(Error::new(
      ErrorKind::Type,
      format!(
        "'{name}' is not a log level: use 'off', 'error', 'warn', 'info', \
         'debug' or 'trace'"
      ),
    ));
  };
  ENGINE_LOG_LEVEL.store(index, Ordering::Relaxed);
  // The `log` macros skip records above the global maximum before asking
  // the logger, so it has to admit the engine's level (it is never lowered
  // here: other targets may need it).
  if LOG_LEVELS[index] > log::max_level() {
    log::set_max_level(LOG_LEVELS[index]);
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::is_engine_log_target;

  #[test]
  fn engine_targets_are_the_rtci_crates_only() {
    assert!(is_engine_log_target("rtci"));
    assert!(is_engine_log_target("rtci::peer_connection"));
    assert!(is_engine_log_target("rtci_ice::agent"));
    assert!(!is_engine_log_target("rtcp_like"));
    assert!(!is_engine_log_target("rtci_host"));
    assert!(!is_engine_log_target("rtci_host::peer"));
  }
}
