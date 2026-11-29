// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! The event queue between the engine thread and JavaScript: the engine
//! pushes records, a notifier thread calls the JavaScript waker (at most one
//! wake outstanding) or JavaScript polls (`wait`), and JavaScript takes a
//! batch into a buffer of its own: `batch_size`, then `drain_into`.
//!
//! The batch format (little-endian):
//!
//! ```text
//! u32 count
//! repeat count:
//!   u32 handle                 // the connection (or other resource); 0 = the engine
//!   u32 json_len, json bytes   // one event as JSON, `null` = the resource ended
//!   u32 bin_len,  bin bytes    // the event's payload (an event whose JSON has a
//!                              // `data` key gets these bytes as `data`)
//! ```

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::thread::JoinHandle;
use std::time::Duration;
use std::time::Instant;

use bytes::Bytes;
use serde::Serialize;

/// The JavaScript waker: `Deno.UnsafeCallback.threadSafe({ parameters:
/// ["u32"], result: "void" }, onWake).pointer`, called with the engine's id.
pub type Waker = extern "C" fn(u32);

/// The handle of an engine-wide event (a gate request).
pub const ENGINE_HANDLE: u32 = 0;

/// One queued event, already serialized on the engine thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
  pub handle: u32,
  pub json: Vec<u8>,
  pub bin: Bytes,
}

impl Record {
  /// `value` as JSON, with no payload.
  pub fn json(handle: u32, value: &impl Serialize) -> Self {
    Self::with_payload(handle, value, Bytes::new())
  }

  pub fn with_payload(handle: u32, value: &impl Serialize, bin: Bytes) -> Self {
    // The engine's events are plain data: serializing one can't fail; if it
    // ever did, JavaScript gets a `null` (the resource's end) rather than a
    // half-written record.
    let json = serde_json::to_vec(value).unwrap_or_else(|_| b"null".to_vec());
    Self { handle, json, bin }
  }

  /// The resource `handle` ended: `pc_next_events` resolves to `null`.
  pub fn end(handle: u32) -> Self {
    Self {
      handle,
      json: b"null".to_vec(),
      bin: Bytes::new(),
    }
  }

  fn encoded_len(&self) -> usize {
    12 + self.json.len() + self.bin.len()
  }
}

#[derive(Default)]
struct Inner {
  records: VecDeque<Record>,
  /// No wake is outstanding: the next push wakes JavaScript.
  armed: bool,
  /// The notifier should call the waker.
  wake_requested: bool,
  waker: Option<Waker>,
  stopped: bool,
}

/// The queue, shared by the engine thread (pushes), the notifier thread
/// (wakes) and JavaScript's thread (drains).
pub struct EventQueue {
  engine_id: u32,
  inner: Mutex<Inner>,
  changed: Condvar,
}

impl EventQueue {
  pub fn new(engine_id: u32) -> Arc<Self> {
    Arc::new(Self {
      engine_id,
      inner: Mutex::new(Inner {
        armed: true,
        ..Inner::default()
      }),
      changed: Condvar::new(),
    })
  }

  // A panic while holding the lock can only come from this module's own
  // bookkeeping; the queue stays usable (the data is a plain deque).
  fn lock(&self) -> MutexGuard<'_, Inner> {
    self.inner.lock().unwrap_or_else(|e| e.into_inner())
  }

  fn request_wake(&self, inner: &mut Inner) {
    inner.armed = false;
    inner.wake_requested = true;
    self.changed.notify_all();
  }

  pub fn push(&self, record: Record) {
    let mut inner = self.lock();
    if inner.stopped {
      return;
    }
    inner.records.push_back(record);
    if inner.armed {
      self.request_wake(&mut inner);
    } else {
      // A `wait()` poller may be waiting for any record.
      self.changed.notify_all();
    }
  }

  pub fn len(&self) -> usize {
    self.lock().records.len()
  }

  pub fn is_empty(&self) -> bool {
    self.lock().records.is_empty()
  }

  /// Takes a batch: at least one record (when there is one), then more while
  /// the batch stays within `max_bytes` (0: no limit), encoded as the module
  /// describes. With records left over, JavaScript is woken again; with
  /// none, the next push wakes it.
  pub fn drain(&self, max_bytes: u32) -> Vec<u8> {
    let limit = if max_bytes == 0 {
      usize::MAX
    } else {
      max_bytes as usize
    };
    let mut inner = self.lock();
    let mut taken = Vec::new();
    let mut size = 4usize;
    while let Some(next) = inner.records.front() {
      let len = next.encoded_len();
      if !taken.is_empty() && size.saturating_add(len) > limit {
        break;
      }
      size = size.saturating_add(len);
      taken.extend(inner.records.pop_front());
    }
    if inner.records.is_empty() {
      inner.armed = true;
      inner.wake_requested = false;
    } else {
      self.request_wake(&mut inner);
    }
    drop(inner);
    encode(&taken, size)
  }

  /// The size of the batch `drain(max_bytes)` would take now (0 when
  /// nothing is queued): what to allocate for `drain_into`.
  pub fn batch_size(&self, max_bytes: u32) -> usize {
    let limit = if max_bytes == 0 {
      usize::MAX
    } else {
      max_bytes as usize
    };
    let inner = self.lock();
    let mut size = 4usize;
    for (i, record) in inner.records.iter().enumerate() {
      let len = record.encoded_len();
      if i > 0 && size.saturating_add(len) > limit {
        break;
      }
      size = size.saturating_add(len);
    }
    if inner.records.is_empty() { 0 } else { size }
  }

  /// Takes the records that fit in `out`, oldest first, and writes them as
  /// one batch; returns the bytes written (0 when nothing is queued). When
  /// even the oldest doesn't fit, nothing is taken and the size it needs
  /// (more than `out.len()`) is returned. Only this takes records, so a
  /// buffer of `batch_size(n)` bytes takes exactly that batch. Wakes as
  /// `drain` does.
  pub fn drain_into(&self, out: &mut [u8]) -> usize {
    let mut inner = self.lock();
    let Some(first) = inner.records.front() else {
      return 0;
    };
    let first = 4usize.saturating_add(first.encoded_len());
    if first > out.len() {
      return first;
    }
    let mut size = 4usize;
    let mut count = 0usize;
    while let Some(next) = inner.records.front() {
      let len = next.encoded_len();
      if size.saturating_add(len) > out.len() {
        break;
      }
      let Some(record) = inner.records.pop_front() else {
        break;
      };
      let at = size;
      out[at..at + 4].copy_from_slice(&record.handle.to_le_bytes());
      let json_end = at + 8 + record.json.len();
      out[at + 4..at + 8].copy_from_slice(&len_u32(record.json.len()));
      out[at + 8..json_end].copy_from_slice(&record.json);
      out[json_end..json_end + 4].copy_from_slice(&len_u32(record.bin.len()));
      out[json_end + 4..at + len].copy_from_slice(&record.bin);
      size += len;
      count += 1;
    }
    out[..4].copy_from_slice(&len_u32(count));
    if inner.records.is_empty() {
      inner.armed = true;
      inner.wake_requested = false;
    } else {
      self.request_wake(&mut inner);
    }
    size
  }

  /// Sets the waker; JavaScript is woken at once if records are waiting.
  pub fn set_waker(&self, waker: Waker) {
    let mut inner = self.lock();
    inner.waker = Some(waker);
    if inner.records.is_empty() {
      inner.armed = true;
    } else {
      self.request_wake(&mut inner);
    }
  }

  /// Removes the waker. A call already in flight on the notifier thread
  /// still completes: the shim keeps its callback alive (unref'd) for the
  /// engine's lifetime and never closes it.
  pub fn clear_waker(&self) {
    self.lock().waker = None;
  }

  /// The fallback to the waker (a runtime without thread-safe callbacks):
  /// waits up to `timeout` for a record and returns how many are queued.
  pub fn wait(&self, timeout: Duration) -> u32 {
    let deadline = Instant::now() + timeout;
    let mut inner = self.lock();
    loop {
      if !inner.records.is_empty() || inner.stopped {
        return u32::try_from(inner.records.len()).unwrap_or(u32::MAX);
      }
      let now = Instant::now();
      if now >= deadline {
        return 0;
      }
      inner = self
        .changed
        .wait_timeout(inner, deadline - now)
        .unwrap_or_else(|e| e.into_inner())
        .0;
    }
  }

  /// Stops the notifier and any `wait()`; later pushes are dropped.
  pub fn stop(&self) {
    let mut inner = self.lock();
    inner.stopped = true;
    inner.waker = None;
    self.changed.notify_all();
  }

  /// The notifier thread's loop: calls the waker whenever a wake is
  /// requested. `UnsafeCallback.threadSafe` blocks this thread until
  /// JavaScript has run the callback; this thread holds no lock meanwhile,
  /// and the engine thread never waits for it.
  fn notify_loop(&self) {
    loop {
      let waker = {
        let mut inner = self.lock();
        loop {
          if inner.stopped {
            return;
          }
          if inner.wake_requested
            && let Some(waker) = inner.waker
          {
            inner.wake_requested = false;
            break waker;
          }
          inner = self.changed.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
      };
      waker(self.engine_id);
    }
  }

  /// Starts the notifier thread. It is never joined from JavaScript's
  /// thread (it may be blocked in a waker call that JavaScript's thread
  /// would have to run): it exits on its own once the queue is stopped.
  pub fn spawn_notifier(self: &Arc<Self>) -> std::io::Result<JoinHandle<()>> {
    let queue = self.clone();
    std::thread::Builder::new()
      .name(format!("rtci-ffi-notify-{}", self.engine_id))
      .spawn(move || queue.notify_loop())
  }
}

fn len_u32(n: usize) -> [u8; 4] {
  u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes()
}

fn put_u32(out: &mut Vec<u8>, n: usize) {
  out.extend_from_slice(&len_u32(n));
}

fn encode(records: &[Record], size: usize) -> Vec<u8> {
  let mut out = Vec::with_capacity(size);
  put_u32(&mut out, records.len());
  for record in records {
    out.extend_from_slice(&record.handle.to_le_bytes());
    put_u32(&mut out, record.json.len());
    out.extend_from_slice(&record.json);
    put_u32(&mut out, record.bin.len());
    out.extend_from_slice(&record.bin);
  }
  out
}

/// Decodes a batch (the shim's job; here for the tests).
#[cfg(test)]
pub fn decode(mut buf: &[u8]) -> Vec<Record> {
  fn take_u32(buf: &mut &[u8]) -> u32 {
    let (head, rest) = buf.split_at(4);
    *buf = rest;
    u32::from_le_bytes(head.try_into().unwrap())
  }
  fn take<'a>(buf: &mut &'a [u8], n: usize) -> &'a [u8] {
    let (head, rest) = buf.split_at(n);
    *buf = rest;
    head
  }
  let count = take_u32(&mut buf);
  let mut records = Vec::new();
  for _ in 0..count {
    let handle = take_u32(&mut buf);
    let len = take_u32(&mut buf) as usize;
    let json = take(&mut buf, len).to_vec();
    let len = take_u32(&mut buf) as usize;
    let bin = Bytes::copy_from_slice(take(&mut buf, len));
    records.push(Record { handle, json, bin });
  }
  assert!(buf.is_empty(), "trailing bytes in a batch");
  records
}
