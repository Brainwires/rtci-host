// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! The library's own logger. A cdylib has its own copy of the `log` crate,
//! which no host logger is attached to, so `setLogLevel` installs this one:
//! the engine's records (the `rtci` crates) at or above
//! `rtci_host::engine_log_level()`, and this library's and `rtci-host`'s
//! warnings and errors, to standard error.

use std::io::Write;

use log::Level;
use log::Log;
use log::Metadata;
use log::Record;

struct StderrLogger;

static LOGGER: StderrLogger = StderrLogger;

impl Log for StderrLogger {
  fn enabled(&self, metadata: &Metadata) -> bool {
    if rtci_host::is_engine_log_target(metadata.target()) {
      metadata.level() <= rtci_host::engine_log_level()
    } else {
      metadata.level() <= Level::Warn
    }
  }

  fn log(&self, record: &Record) {
    if self.enabled(record.metadata()) {
      let _ = writeln!(
        std::io::stderr(),
        "{} {}: {}",
        record.level(),
        record.target(),
        record.args()
      );
    }
  }

  fn flush(&self) {}
}

/// Installs the logger once (a no-op when one is installed already).
pub fn install() {
  let _ = log::set_logger(&LOGGER);
  if log::max_level() < log::LevelFilter::Warn {
    log::set_max_level(log::LevelFilter::Warn);
  }
}
