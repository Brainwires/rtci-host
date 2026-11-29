// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! Values across the C boundary in caller-provided buffers, so the shim
//! needs nothing of Deno's FFI that a path-scoped `--allow-ffi=<library>`
//! refuses.
//!
//! In Deno (`ext/ffi`), `Deno.dlopen` checks the grant against the library's
//! path, and calling a symbol (synchronously or `nonblocking`) checks nothing
//! more. But every `Deno.UnsafePointer` / `Deno.UnsafePointerView` operation,
//! `Deno.UnsafeFnPointer` calls and creating a `Deno.UnsafeCallback` check
//! `check_ffi_partial_no_path`, which only a bare `--allow-ffi` passes.
//! dodo-bindgen's `JsString` / `JsVec` returns are read through pointer views
//! and its `JsSlice` arguments through `UnsafePointer.of` / `.value`, so this
//! library uses neither:
//!
//! - **Bytes in** ([`InBuf`]): a `Uint8Array` passed as Deno's `buffer`
//!   parameter (Deno hands over the pointer to its data), with its length as
//!   the next argument.
//! - **Bytes out** ([`OutBuf`]): JavaScript passes a `Uint8Array` and its
//!   capacity; the call returns the result's length `n` (or a negative error
//!   code). `n <= capacity`: the result is in the first `n` bytes.
//!   `n > capacity`: nothing was written, and the result waits in this
//!   thread's result slot: `Engine.takeResult(buffer, capacity)` with a
//!   buffer of at least `n` bytes copies it out, so an operation never runs
//!   twice (a second `createDataChannel` would make a second channel).
//! - **Strings in** stay dodo-bindgen's `JsStr`, which the generated code
//!   passes as a length-prefixed `buffer`: no pointer operation either.
//!
//! Both are `Uint8Array<ArrayBuffer>` in the generated TypeScript and
//! passed through unchanged. The length arguments are trusted: the shim
//! passes each array's own `byteLength` (anything else reads or writes past
//! the array, as any FFI caller can).

use std::cell::RefCell;

use dodo_bindgen::__private::tag;
use dodo_bindgen::AbiType;
use dodo_bindgen::Describe;
use dodo_bindgen::Lift;
use dodo_bindgen::MetaBuf;
use dodo_bindgen::custom;

use crate::error;
use crate::error::FfiError;
use crate::error::FfiResult;

/// Deno's `buffer` parameter: the pointer to a typed array's data (null for
/// an empty one, on some runtimes).
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct BufferAbi(*mut u8);

impl AbiType for BufferAbi {
  const ABI: u8 = tag::abi::BUFFER;
}

/// Bytes JavaScript lends for the call (a `Uint8Array`); its length is the
/// next argument.
pub struct InBuf(*const u8);

impl Describe for InBuf {
  // A `Uint8Array`, passed through unchanged.
  const META: MetaBuf = custom("Uint8Array<ArrayBuffer>", "{}", "{}", "");
}

impl Lift for InBuf {
  type Abi = BufferAbi;
  unsafe fn lift(abi: BufferAbi) -> Self {
    InBuf(abi.0)
  }
}

impl InBuf {
  /// For Rust callers (the tests): lends `bytes` (pass `bytes.len()` as the
  /// length).
  pub fn of(bytes: &[u8]) -> Self {
    InBuf(bytes.as_ptr())
  }

  /// A null pointer, as a runtime may pass for an empty array (tests).
  #[cfg(test)]
  pub fn null() -> Self {
    InBuf(std::ptr::null())
  }

  /// The lent bytes.
  ///
  /// # Safety
  ///
  /// `len` is at most the array's length, and the array outlives the call
  /// (Deno keeps a `buffer` argument alive for a synchronous call, and the
  /// generated code pins it for a `nonblocking` one).
  pub unsafe fn bytes<'a>(&self, len: u32) -> FfiResult<&'a [u8]> {
    if len == 0 {
      return Ok(&[]);
    }
    if self.0.is_null() {
      return Err(FfiError::type_error("a null buffer with a length"));
    }
    Ok(unsafe { std::slice::from_raw_parts(self.0, len as usize) })
  }
}

/// A buffer JavaScript passes for a result (a `Uint8Array`); its capacity is
/// the next argument.
pub struct OutBuf(*mut u8);

impl Describe for OutBuf {
  // A `Uint8Array`, passed through unchanged.
  const META: MetaBuf = custom("Uint8Array<ArrayBuffer>", "{}", "{}", "");
}

impl Lift for OutBuf {
  type Abi = BufferAbi;
  unsafe fn lift(abi: BufferAbi) -> Self {
    OutBuf(abi.0)
  }
}

impl OutBuf {
  /// For Rust callers (the tests): writes into `buf` (pass `buf.len()` as
  /// the capacity).
  pub fn of(buf: &mut [u8]) -> Self {
    OutBuf(buf.as_mut_ptr())
  }

  /// The buffer, `cap` bytes.
  ///
  /// # Safety
  ///
  /// As [`InBuf::bytes`], and nothing else reads or writes the array during
  /// the call.
  unsafe fn slice<'a>(&self, cap: u32) -> Option<&'a mut [u8]> {
    if cap == 0 || self.0.is_null() {
      return None;
    }
    Some(unsafe { std::slice::from_raw_parts_mut(self.0, cap as usize) })
  }

  /// Writes `bytes` when they fit in `cap`; returns whether they did.
  ///
  /// # Safety
  ///
  /// As [`OutBuf::slice`].
  pub unsafe fn write(&self, cap: u32, bytes: &[u8]) -> bool {
    if bytes.is_empty() {
      return true;
    }
    if bytes.len() > cap as usize {
      return false;
    }
    match unsafe { self.slice(cap) } {
      Some(out) => {
        out[..bytes.len()].copy_from_slice(bytes);
        true
      }
      None => false,
    }
  }

  /// The buffer itself, for a writer that fills it in place (the drain).
  ///
  /// # Safety
  ///
  /// As [`OutBuf::slice`].
  pub unsafe fn as_mut_slice<'a>(&self, cap: u32) -> &'a mut [u8] {
    unsafe { self.slice(cap) }.unwrap_or(&mut [])
  }
}

thread_local! {
  /// A result that didn't fit its buffer, for `take_result` (per thread:
  /// each JavaScript thread calls on its own).
  static RESULT_SLOT: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

/// A result's length as the call's return value (lengths stay positive
/// `i32`s: the negative range is error codes).
fn length(n: usize) -> FfiResult<i32> {
  i32::try_from(n)
    .map_err(|_| FfiError::new(error::INTERNAL, "a result over 2 GiB"))
}

/// Puts `bytes` in `out` when they fit, else in this thread's result slot;
/// returns their length either way (the convention in the module docs).
///
/// # Safety
///
/// As [`OutBuf::write`].
pub unsafe fn put(out: &OutBuf, cap: u32, bytes: Vec<u8>) -> FfiResult<i32> {
  let n = length(bytes.len())?;
  if !unsafe { out.write(cap, &bytes) } {
    RESULT_SLOT.with(|slot| *slot.borrow_mut() = Some(bytes));
  }
  Ok(n)
}

/// `take_result`: copies this thread's waiting result into `out` (and
/// forgets it) when it fits, returning its length; with a buffer still too
/// small, returns the length and keeps it. `BAD_RESOURCE` when nothing
/// waits.
///
/// # Safety
///
/// As [`OutBuf::write`].
pub unsafe fn take(out: &OutBuf, cap: u32) -> FfiResult<i32> {
  RESULT_SLOT.with(|slot| {
    let mut slot = slot.borrow_mut();
    let Some(bytes) = slot.as_ref() else {
      return Err(FfiError::new(
        error::BAD_RESOURCE,
        "no result is waiting to be taken",
      ));
    };
    let n = length(bytes.len())?;
    if unsafe { out.write(cap, bytes) } {
      *slot = None;
    }
    Ok(n)
  })
}

/// For a `nonblocking` call (run on a pool thread, whose result slot the
/// caller can't reach): `bytes` when they fit, else an `{ error, message }`
/// JSON saying so, else the code alone. Results of those calls are small
/// (a certificate's id and fingerprints, a network's handle).
///
/// # Safety
///
/// As [`OutBuf::write`].
pub unsafe fn put_bounded(out: &OutBuf, cap: u32, bytes: &[u8]) -> i32 {
  if unsafe { out.write(cap, bytes) } {
    return length(bytes.len()).unwrap_or(error::INTERNAL);
  }
  let note = format!(
    "{{\"error\":{},\"message\":\"the result ({} bytes) is larger than the {cap}-byte buffer\"}}",
    error::INTERNAL,
    bytes.len()
  );
  if unsafe { out.write(cap, note.as_bytes()) } {
    length(note.len()).unwrap_or(error::INTERNAL)
  } else {
    error::INTERNAL
  }
}

/// Test helper: calls `f(out, cap)` as the shim does, growing the buffer
/// through `take_result` when the result didn't fit.
#[cfg(test)]
pub fn call_bytes(
  start: usize,
  f: impl FnOnce(OutBuf, u32) -> i32,
) -> Result<Vec<u8>, i32> {
  let mut buf = vec![0u8; start];
  let cap = u32::try_from(buf.len()).unwrap();
  let n = f(OutBuf::of(&mut buf), cap);
  if n < 0 {
    return Err(n);
  }
  let n = n as usize;
  if n > buf.len() {
    buf = vec![0u8; n];
    let cap = u32::try_from(buf.len()).unwrap();
    let again = unsafe { take(&OutBuf::of(&mut buf), cap) };
    assert_eq!(again, Ok(n as i32));
  }
  buf.truncate(n);
  Ok(buf)
}
