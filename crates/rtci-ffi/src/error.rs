// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! Errors across the C boundary: integer codes, the calling thread's last
//! error, and `ffi_guard!`, the panic boundary of every exported call.
//!
//! dodo-bindgen 2.0 has no `Result` returns and a panic across its
//! `extern "C"` wrappers aborts the process. So every exported method
//! returns a number (negative: an error code) or a string (empty: an error)
//! and keeps the error's code and message in a thread-local the shim reads
//! right after (`lastErrorCode()` / `lastError()`); a thread-local, so two
//! threads calling one engine (a worker in a later step) never see each
//! other's errors.

use std::cell::RefCell;

use dodo_bindgen::JsString;
use rtci_host::ErrorKind;

/// `TypeError`.
pub const TYPE_ERROR: i32 = -1;
/// `DOMException` `SyntaxError`.
pub const SYNTAX_ERROR: i32 = -2;
/// `DOMException` `InvalidAccessError`.
pub const INVALID_ACCESS_ERROR: i32 = -3;
/// `DOMException` `InvalidStateError`.
pub const INVALID_STATE_ERROR: i32 = -4;
/// `DOMException` `OperationError`.
pub const OPERATION_ERROR: i32 = -5;
/// `DOMException` `InvalidModificationError`.
pub const INVALID_MODIFICATION_ERROR: i32 = -6;
/// `DOMException` `NotSupportedError`.
pub const NOT_SUPPORTED_ERROR: i32 = -7;
/// `Deno.errors.NotCapable`: the permission gate refused.
pub const NOT_CAPABLE: i32 = -8;
/// `BadResource`: an unknown or closed handle (a `TypeError` in the
/// built-in front end's resource table).
pub const BAD_RESOURCE: i32 = -9;
/// The engine is poisoned (a panic, or its thread is gone): every later
/// call fails with this (an `OperationError`, "engine poisoned").
pub const POISONED: i32 = -10;
/// An internal failure no W3C class fits (`rtci_host::ErrorKind::Internal`,
/// a plain `Error`), not a poisoning.
pub const INTERNAL: i32 = -11;

/// An error for JavaScript: its code and message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FfiError {
  pub code: i32,
  pub message: String,
}

pub type FfiResult<T> = Result<T, FfiError>;

impl FfiError {
  pub fn new(code: i32, message: impl Into<String>) -> Self {
    Self {
      code,
      message: message.into(),
    }
  }

  pub fn poisoned() -> Self {
    Self::new(POISONED, "the WebRTC engine failed (engine poisoned)")
  }

  pub fn bad_resource(what: &str, handle: u32) -> Self {
    Self::new(BAD_RESOURCE, format!("Bad resource ID: {what} {handle}"))
  }

  pub fn type_error(message: impl Into<String>) -> Self {
    Self::new(TYPE_ERROR, message)
  }
}

/// The code of an `rtci-host` error kind (the table in the plan, 3.6).
pub fn code_of(kind: ErrorKind) -> i32 {
  match kind {
    ErrorKind::Type => TYPE_ERROR,
    ErrorKind::Syntax => SYNTAX_ERROR,
    ErrorKind::InvalidAccess => INVALID_ACCESS_ERROR,
    ErrorKind::InvalidState => INVALID_STATE_ERROR,
    ErrorKind::Operation => OPERATION_ERROR,
    ErrorKind::InvalidModification => INVALID_MODIFICATION_ERROR,
    ErrorKind::NotSupported => NOT_SUPPORTED_ERROR,
    ErrorKind::NotCapable => NOT_CAPABLE,
    // `Internal` and any kind a later rtci-host adds.
    _ => INTERNAL,
  }
}

impl From<rtci_host::Error> for FfiError {
  fn from(e: rtci_host::Error) -> Self {
    Self::new(code_of(e.kind), e.message)
  }
}

/// A JSON argument that doesn't parse is the `TypeError` Web IDL conversion
/// would have thrown.
pub fn parse_json<T: serde::de::DeserializeOwned>(
  what: &str,
  json: &str,
) -> FfiResult<T> {
  serde_json::from_str(json)
    .map_err(|e| FfiError::type_error(format!("Invalid {what}: {e}")))
}

/// A result as JSON for JavaScript.
pub fn to_json<T: serde::Serialize>(value: &T) -> FfiResult<JsString> {
  serde_json::to_string(value)
    .map(JsString)
    .map_err(|e| FfiError::new(INTERNAL, e.to_string()))
}

thread_local! {
  static LAST_ERROR: RefCell<FfiError> =
    const { RefCell::new(FfiError { code: 0, message: String::new() }) };
}

pub fn set_last_error(e: FfiError) {
  LAST_ERROR.with(|last| *last.borrow_mut() = e);
}

/// The calling thread's last error (code 0 and no message before any).
pub fn last_error() -> FfiError {
  LAST_ERROR.with(|last| last.borrow().clone())
}

/// How an exported method's return type carries an error.
pub trait FfiReturn: Sized {
  fn from_error(e: &FfiError) -> Self;
}

impl FfiReturn for i32 {
  fn from_error(e: &FfiError) -> Self {
    e.code
  }
}

impl FfiReturn for f64 {
  fn from_error(e: &FfiError) -> Self {
    f64::from(e.code)
  }
}

/// A string result is never empty on success (an SDP, or JSON, `null`
/// included), so the empty string is the error.
impl FfiReturn for JsString {
  fn from_error(_: &FfiError) -> Self {
    JsString(String::new())
  }
}

/// The body of `ffi_guard!`: runs `f`, turning an `Err` into the return
/// type's error value (keeping the error as the thread's last), and a panic
/// into a poisoning (`on_panic`) and [`POISONED`].
pub fn guarded<T: FfiReturn>(
  on_panic: impl FnOnce(),
  f: impl FnOnce() -> FfiResult<T>,
) -> T {
  let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
    Ok(result) => result,
    Err(_) => {
      // A panic while poisoning would cross the C boundary: contain it too.
      let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(on_panic));
      Err(FfiError::poisoned())
    }
  };
  match result {
    Ok(value) => value,
    Err(e) => {
      let value = T::from_error(&e);
      set_last_error(e);
      value
    }
  }
}

/// The panic boundary of an exported method: `ffi_guard!(self, { body })`,
/// where `body` is an `FfiResult` of the method's return type. A panic marks
/// the engine poisoned (every later call fails with [`POISONED`]).
macro_rules! ffi_guard {
  ($engine:expr, $body:block) => {
    $crate::error::guarded(|| $engine.poison(), || $body)
  };
}

pub(crate) use ffi_guard;
