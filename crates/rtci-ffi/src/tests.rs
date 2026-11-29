// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! Unit tests: the engine thread, the event queue and its waker, the gate,
//! the error mapping. None opens a socket (the gate is not attached,
//! refuses, or allows only a remote address, which nothing sends to without
//! a local candidate), except `loopback_data_channel`, which is
//! `#[ignore]`d.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use bytes::Bytes;
use dodo_bindgen::JsStr;
use rtci_host::ErrorKind;
use serde_json::Value;

use crate::Engine;
use crate::buf;
use crate::buf::InBuf;
use crate::buf::OutBuf;
use crate::error;
use crate::error::FfiError;
use crate::events::EventQueue;
use crate::events::Record;
use crate::events::decode;
use crate::gate::NOT_ATTACHED;

/// A result as the shim reads it: the string, or `""` on error (the
/// thread's last error then says which).
struct JsString(String);

/// Calls `f(out, cap)` with a 16-byte buffer, as the shim does with its
/// scratch buffer, so most results take the `take_result` path.
fn text(f: impl FnOnce(OutBuf, u32) -> i32) -> JsString {
  JsString(
    buf::call_bytes(16, f)
      .map(|b| String::from_utf8(b).unwrap())
      .unwrap_or_default(),
  )
}

/// A `nonblocking` call's result (a 4 KiB buffer, as the shim passes).
fn bounded(f: impl FnOnce(OutBuf, u32) -> i32) -> JsString {
  let mut out = vec![0u8; 4096];
  let n = f(OutBuf::of(&mut out), 4096);
  assert!(n >= 0, "{n}");
  out.truncate(n as usize);
  JsString(String::from_utf8(out).unwrap())
}

fn js_build_id() -> JsString {
  text(crate::build_id)
}

/// The calls as the shim makes them (crate::buf's convention).
trait JsApi {
  fn engine(&self) -> &Engine;
  fn js_last_error(&self) -> JsString {
    text(|o, c| self.engine().last_error(o, c))
  }
  /// A whole drain, as the shim does it (`drainSize`, then `drain`); an
  /// empty batch when nothing is queued.
  fn js_drain(&self) -> Vec<u8> {
    let e = self.engine();
    let size = e.drain_size(0) as usize;
    if size == 0 {
      return 0u32.to_le_bytes().to_vec();
    }
    let mut out = vec![0u8; size];
    let n = e.drain(OutBuf::of(&mut out), size as u32);
    assert_eq!(n as usize, size, "drainSize sized the batch");
    out
  }
  fn js_pc_create_offer(&self, pc: u32, restart: bool) -> JsString {
    text(|o, c| self.engine().pc_create_offer(pc, restart, o, c))
  }
  fn js_pc_create_answer(&self, pc: u32) -> JsString {
    text(|o, c| self.engine().pc_create_answer(pc, o, c))
  }
  fn js_pc_create_data_channel(&self, pc: u32, init: JsStr) -> JsString {
    text(|o, c| self.engine().pc_create_data_channel(pc, init, o, c))
  }
  fn js_pc_descriptions(&self, pc: u32) -> JsString {
    text(|o, c| self.engine().pc_descriptions(pc, o, c))
  }
  fn js_pc_get_stats(
    &self,
    pc: u32,
    key: u32,
    selected: bool,
    sender: bool,
  ) -> JsString {
    text(|o, c| self.engine().pc_get_stats(pc, key, selected, sender, o, c))
  }
  fn js_pc_selected_pair(&self, pc: u32) -> JsString {
    text(|o, c| self.engine().pc_selected_pair(pc, o, c))
  }
  fn js_pc_ice_selected_pair(&self, pc: u32) -> JsString {
    text(|o, c| self.engine().pc_ice_selected_pair(pc, o, c))
  }
  fn js_capabilities(&self, kind: JsStr, sender: bool) -> JsString {
    text(|o, c| self.engine().capabilities(kind, sender, o, c))
  }
  fn js_generate_certificate(&self, alg: JsStr, expires: f64) -> JsString {
    bounded(|o, c| self.engine().generate_certificate(alg, expires, o, c))
  }
  fn js_certificate_to_pem(&self, id: u32) -> JsString {
    text(|o, c| self.engine().certificate_to_pem(id, o, c))
  }
  fn js_certificate_from_pem(&self, pem: JsStr) -> JsString {
    text(|o, c| self.engine().certificate_from_pem(pem, o, c))
  }
  fn js_network_create(&self, options: JsStr) -> JsString {
    bounded(|o, c| self.engine().network_create(options, o, c))
  }
  fn js_network_addresses(&self, network: u32) -> JsString {
    text(|o, c| self.engine().network_addresses(network, o, c))
  }
  fn js_pc_transceivers(&self, pc: u32) -> JsString {
    text(|o, c| self.engine().pc_transceivers(pc, o, c))
  }
  fn js_sender_parameters(&self, pc: u32, key: u32) -> JsString {
    text(|o, c| self.engine().sender_parameters(pc, key, o, c))
  }
  fn js_receiver_parameters(&self, pc: u32, key: u32) -> JsString {
    text(|o, c| self.engine().receiver_parameters(pc, key, o, c))
  }
  fn js_receiver_sources(&self, pc: u32, key: u32) -> JsString {
    text(|o, c| self.engine().receiver_sources(pc, key, false, o, c))
  }
  fn js_ice_local_parameters(&self, ice: u32) -> JsString {
    text(|o, c| self.engine().ice_local_parameters(ice, o, c))
  }
  fn js_ice_selected_pair(&self, ice: u32) -> JsString {
    text(|o, c| self.engine().ice_selected_pair(ice, o, c))
  }
  fn js_dc_send(&self, pc: u32, ch: u32, text: bool, data: &[u8]) -> f64 {
    self
      .engine()
      .dc_send(pc, ch, text, InBuf::of(data), data.len() as u32)
  }
}

impl JsApi for Engine {
  fn engine(&self) -> &Engine {
    self
  }
}

fn engine() -> Engine {
  let engine = Engine::new(JsStr("{}"));
  assert!(!engine.is_poisoned(), "{}", engine.js_last_error().0);
  engine
}

const NO_SERVERS: &str = r#"{"iceServers":[],"iceTransportPolicy":"all"}"#;

fn json(s: &JsString) -> Value {
  serde_json::from_str(&s.0).unwrap_or_else(|e| panic!("{e}: {:?}", s.0))
}

/// Drains until `done` sees what it wants or `timeout` passes.
fn drain_until(
  engine: &Engine,
  timeout: Duration,
  mut done: impl FnMut(&Record) -> bool,
) -> bool {
  let deadline = Instant::now() + timeout;
  while Instant::now() < deadline {
    engine.wait(50);
    for record in decode(&engine.js_drain()) {
      if done(&record) {
        return true;
      }
    }
  }
  false
}

// --- Error mapping -----------------------------------------------------------

#[test]
fn error_kinds_map_to_the_plan_codes() {
  let table = [
    (ErrorKind::Type, -1),
    (ErrorKind::Syntax, -2),
    (ErrorKind::InvalidAccess, -3),
    (ErrorKind::InvalidState, -4),
    (ErrorKind::Operation, -5),
    (ErrorKind::InvalidModification, -6),
    (ErrorKind::NotSupported, -7),
    (ErrorKind::NotCapable, -8),
    (ErrorKind::Internal, -11),
  ];
  for (kind, code) in table {
    assert_eq!(error::code_of(kind), code, "{kind:?}");
    let e: FfiError = rtci_host::Error::new(kind, "m").into();
    assert_eq!((e.code, e.message.as_str()), (code, "m"));
  }
  assert_eq!(error::BAD_RESOURCE, -9);
  assert_eq!(error::POISONED, -10);
}

#[test]
fn guarded_returns_the_code_and_keeps_the_error() {
  let r: i32 = error::guarded(|| {}, || Err(FfiError::new(-4, "closed")));
  assert_eq!(r, -4);
  assert_eq!(error::last_error(), FfiError::new(-4, "closed"));
  let r: f64 = error::guarded(|| {}, || Err(FfiError::new(-8, "no")));
  assert_eq!(r, -8.0);
  let r: i32 = error::guarded(|| {}, || Ok(7));
  assert_eq!(r, 7);
}

#[test]
fn guarded_turns_a_panic_into_poisoned() {
  let poisoned = std::cell::Cell::new(false);
  let r: i32 = error::guarded(|| poisoned.set(true), || panic!("boom"));
  assert_eq!(r, error::POISONED);
  assert!(poisoned.get());
  assert_eq!(error::last_error().code, error::POISONED);
}

#[test]
fn last_error_is_per_thread() {
  error::set_last_error(FfiError::new(-3, "here"));
  std::thread::spawn(|| assert_eq!(error::last_error().code, 0))
    .join()
    .unwrap();
  assert_eq!(error::last_error().code, -3);
}

// --- Buffers (crate::buf) ------------------------------------------------------

#[test]
fn a_result_that_fits_is_written_in_place() {
  let mut out = vec![0u8; 64];
  let n = crate::build_id(OutBuf::of(&mut out), 64);
  let id = format!("rtci-ffi/{}", env!("CARGO_PKG_VERSION"));
  assert_eq!(n as usize, id.len());
  assert_eq!(&out[..id.len()], id.as_bytes());
}

#[test]
fn a_result_too_big_waits_for_take_result() {
  let engine = engine();
  let id = format!("rtci-ffi/{}", env!("CARGO_PKG_VERSION"));
  let mut small = vec![0u8; 4];
  let n = crate::build_id(OutBuf::of(&mut small), 4);
  assert_eq!(n as usize, id.len(), "the length it needs");
  assert_eq!(small, [0; 4], "nothing written");
  // Still too small: the length again, and the result is kept.
  assert_eq!(engine.take_result(OutBuf::of(&mut small), 4), n);
  let mut out = vec![0u8; id.len()];
  assert_eq!(engine.take_result(OutBuf::of(&mut out), n as u32), n);
  assert_eq!(out, id.as_bytes());
  // Taken: nothing waits any more.
  assert_eq!(
    engine.take_result(OutBuf::of(&mut out), n as u32),
    error::BAD_RESOURCE
  );
}

#[test]
fn the_result_slot_is_per_thread() {
  let mut small = vec![0u8; 1];
  assert!(crate::build_id(OutBuf::of(&mut small), 1) > 1);
  std::thread::spawn(|| {
    let engine = engine();
    let mut out = vec![0u8; 64];
    assert_eq!(engine.take_result(OutBuf::of(&mut out), 64), -9);
  })
  .join()
  .unwrap();
  let engine = engine();
  let mut out = vec![0u8; 64];
  assert!(engine.take_result(OutBuf::of(&mut out), 64) > 0);
}

#[test]
fn an_error_writes_nothing_and_returns_its_code() {
  let engine = engine();
  let mut out = vec![7u8; 64];
  assert_eq!(
    engine.pc_create_offer(42, false, OutBuf::of(&mut out), 64),
    error::BAD_RESOURCE
  );
  assert_eq!(out, vec![7u8; 64]);
  assert!(engine.js_last_error().0.contains("42"));
}

#[test]
fn a_null_buffer_with_a_length_is_a_type_error() {
  let engine = engine();
  assert_eq!(
    engine.dc_send(1, 0, true, InBuf::null(), 3),
    f64::from(error::TYPE_ERROR)
  );
  // Empty: no bytes to read, so the connection is what's wrong.
  assert_eq!(
    engine.dc_send(1, 0, true, InBuf::null(), 0),
    f64::from(error::BAD_RESOURCE)
  );
}

#[test]
fn a_bounded_result_that_does_not_fit_says_so() {
  let big = vec![b'x'; 100];
  let mut out = vec![0u8; 200];
  let n = unsafe { buf::put_bounded(&OutBuf::of(&mut out), 200, &big) };
  assert_eq!(n, 100);
  let mut out = vec![0u8; 90];
  let n = unsafe { buf::put_bounded(&OutBuf::of(&mut out), 90, &big) };
  let note: Value = serde_json::from_slice(&out[..n as usize]).unwrap();
  assert_eq!(note["error"], error::INTERNAL);
  let mut out = vec![0u8; 8];
  let n = unsafe { buf::put_bounded(&OutBuf::of(&mut out), 8, &big) };
  assert_eq!(n, error::INTERNAL);
}

#[test]
fn drain_into_takes_whole_records_that_fit() {
  let queue = EventQueue::new(905);
  let mut out = vec![0u8; 1024];
  assert_eq!(queue.batch_size(0), 0);
  assert_eq!(queue.drain_into(&mut out), 0, "nothing queued");
  for i in 1..=3 {
    queue.push(Record::with_payload(
      i,
      &(),
      Bytes::from(vec![i as u8; 100]),
    ));
  }
  // 4 + 3 * 116.
  assert_eq!(queue.batch_size(0), 352);
  assert_eq!(queue.batch_size(1), 120, "at least the oldest");
  assert_eq!(queue.batch_size(4 + 2 * 116), 236);
  // Too small for the oldest: its size, nothing taken.
  assert_eq!(queue.drain_into(&mut out[..100]), 120);
  assert_eq!(queue.len(), 3);
  // Room for two: two taken, one left.
  let n = queue.drain_into(&mut out[..300]);
  assert_eq!(n, 236);
  let records = decode(&out[..n]);
  assert_eq!(records.len(), 2);
  assert_eq!((records[0].handle, records[1].handle), (1, 2));
  assert_eq!(&records[1].bin[..], &[2u8; 100][..]);
  assert_eq!(queue.len(), 1);
  let n = queue.drain_into(&mut out);
  assert_eq!(decode(&out[..n])[0].handle, 3);
}

#[test]
fn drain_into_wakes_like_drain() {
  let id = 906;
  let queue = EventQueue::new(id);
  let _notifier = queue.spawn_notifier().unwrap();
  queue.set_waker(count_wake);
  queue.push(Record::end(1));
  queue.push(Record::end(2));
  wait_for_wakes(id, 1);
  let mut out = vec![0u8; 4 + 16];
  // One record fits: the other wakes JavaScript again.
  let n = queue.drain_into(&mut out);
  assert_eq!(decode(&out[..n]).len(), 1);
  wait_for_wakes(id, 2);
  assert_eq!(wakes(id), 2);
  queue.drain_into(&mut out);
  std::thread::sleep(Duration::from_millis(50));
  assert_eq!(wakes(id), 2, "a full drain re-arms without a wake");
  queue.stop();
}

// --- Event queue -------------------------------------------------------------

#[test]
fn drain_encodes_records_in_order() {
  let queue = EventQueue::new(900);
  queue.push(Record::json(3, &serde_json::json!({"type": "a"})));
  queue.push(Record::with_payload(
    4,
    &serde_json::json!({"type": "dcmessage", "data": null}),
    Bytes::from_static(b"\x00\x01\x02"),
  ));
  queue.push(Record::end(3));
  let buf = queue.drain(0);
  assert_eq!(&buf[..4], &3u32.to_le_bytes());
  let records = decode(&buf);
  assert_eq!(records.len(), 3);
  assert_eq!(records[0].handle, 3);
  assert_eq!(records[0].json, br#"{"type":"a"}"#);
  assert!(records[0].bin.is_empty());
  assert_eq!(records[1].handle, 4);
  assert_eq!(&records[1].bin[..], b"\x00\x01\x02");
  assert_eq!(records[2].json, b"null");
  assert_eq!(decode(&queue.drain(0)).len(), 0);
}

#[test]
fn drain_respects_max_bytes_but_takes_at_least_one() {
  let queue = EventQueue::new(901);
  for i in 0..3 {
    queue.push(Record::with_payload(i, &(), Bytes::from(vec![0u8; 100])));
  }
  // Each record is 12 + 4 ("null") + 100 = 116 bytes.
  assert_eq!(decode(&queue.drain(1)).len(), 1);
  assert_eq!(decode(&queue.drain(4 + 2 * 116)).len(), 2);
  assert_eq!(queue.len(), 0);
}

static WAKES: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);

extern "C" fn count_wake(id: u32) {
  let mut wakes = WAKES.lock().unwrap();
  *wakes
    .get_or_insert_with(HashMap::new)
    .entry(id)
    .or_default() += 1;
}

fn wakes(id: u32) -> u32 {
  WAKES
    .lock()
    .unwrap()
    .as_ref()
    .and_then(|w| w.get(&id).copied())
    .unwrap_or(0)
}

fn wait_for_wakes(id: u32, n: u32) {
  let deadline = Instant::now() + Duration::from_secs(5);
  while wakes(id) < n && Instant::now() < deadline {
    std::thread::sleep(Duration::from_millis(5));
  }
}

#[test]
fn waker_is_coalesced_until_drain() {
  let id = 902;
  let queue = EventQueue::new(id);
  let _notifier = queue.spawn_notifier().unwrap();
  queue.set_waker(count_wake);
  queue.push(Record::end(1));
  wait_for_wakes(id, 1);
  assert_eq!(wakes(id), 1);
  // More events before the drain: no second wake.
  queue.push(Record::end(2));
  queue.push(Record::end(3));
  std::thread::sleep(Duration::from_millis(50));
  assert_eq!(wakes(id), 1);
  // A partial drain leaves records: wakes again.
  assert_eq!(decode(&queue.drain(1)).len(), 1);
  wait_for_wakes(id, 2);
  assert_eq!(wakes(id), 2);
  // A full drain re-arms: the next push wakes.
  assert_eq!(decode(&queue.drain(0)).len(), 2);
  std::thread::sleep(Duration::from_millis(50));
  assert_eq!(wakes(id), 2);
  queue.push(Record::end(4));
  wait_for_wakes(id, 3);
  assert_eq!(wakes(id), 3);
  queue.stop();
}

#[test]
fn records_before_the_waker_wake_it_when_set() {
  let id = 903;
  let queue = EventQueue::new(id);
  let _notifier = queue.spawn_notifier().unwrap();
  queue.push(Record::end(1));
  std::thread::sleep(Duration::from_millis(30));
  assert_eq!(wakes(id), 0);
  queue.set_waker(count_wake);
  wait_for_wakes(id, 1);
  assert_eq!(wakes(id), 1);
  queue.clear_waker();
  queue.drain(0);
  queue.push(Record::end(2));
  std::thread::sleep(Duration::from_millis(50));
  assert_eq!(wakes(id), 1);
  queue.stop();
}

#[test]
fn wait_returns_on_a_record_or_the_timeout() {
  let queue = EventQueue::new(904);
  assert_eq!(queue.wait(Duration::from_millis(20)), 0);
  let pusher = queue.clone();
  let t = std::thread::spawn(move || {
    std::thread::sleep(Duration::from_millis(20));
    pusher.push(Record::end(1));
  });
  assert_eq!(queue.wait(Duration::from_secs(5)), 1);
  t.join().unwrap();
  queue.stop();
  assert_eq!(queue.wait(Duration::from_secs(5)), 1);
}

// --- Gate --------------------------------------------------------------------

/// Events taken from the engine but not looked at yet.
#[derive(Default)]
struct Events(Vec<(u32, Value)>);

impl Events {
  /// The first event (oldest first) `want` matches, waiting up to
  /// `timeout` for it; the others stay for later calls.
  fn next(
    &mut self,
    engine: &Engine,
    timeout: Duration,
    want: impl Fn(u32, &Value) -> bool,
  ) -> Option<(u32, Value)> {
    let deadline = Instant::now() + timeout;
    loop {
      if let Some(i) = self.0.iter().position(|(h, e)| want(*h, e)) {
        return Some(self.0.remove(i));
      }
      if Instant::now() >= deadline {
        return None;
      }
      engine.wait(50);
      for record in decode(&engine.js_drain()) {
        let event = serde_json::from_slice(&record.json).unwrap_or(Value::Null);
        self.0.push((record.handle, event));
      }
    }
  }

  /// The next `gaterequest` of `kind` (handle 0). The interface-list
  /// questions met meanwhile (every connection asks one) are refused.
  fn request(&mut self, engine: &Engine, kind: &str) -> Value {
    loop {
      let (_, request) = self
        .next(engine, Duration::from_secs(5), |h, e| {
          h == 0
            && e["type"] == "gaterequest"
            && (e["kind"] == kind || e["kind"] == "interfaces")
        })
        .unwrap_or_else(|| panic!("no {kind} gaterequest"));
      if request["kind"] == kind {
        return request;
      }
      assert_eq!(engine.gate_answer(ticket(&request), false, JsStr("")), 0);
    }
  }

  /// Connection `pc`'s `opdone` for operation `op`.
  fn opdone(&mut self, engine: &Engine, pc: u32, op: i32) -> Value {
    self
      .next(engine, Duration::from_secs(5), |h, e| {
        h == pc && e["type"] == "opdone" && e["op"] == op
      })
      .unwrap_or_else(|| panic!("no opdone for operation {op}"))
      .1
  }
}

fn ticket(request: &Value) -> u32 {
  request["ticket"].as_u64().unwrap() as u32
}

/// The engine's gate timeout, shortened.
fn set_gate_timeout(engine: &Engine, timeout: Duration) {
  engine
    .call(move |state| {
      state.gate().set_timeout(timeout);
      Ok(())
    })
    .unwrap();
}

/// A connection with a remote offer applied, ready for `addIceCandidate`:
/// `(pc, sdpMid)`.
fn answerer(engine: &Engine, events: &mut Events) -> (u32, String) {
  let offerer = engine.pc_create(JsStr(NO_SERVERS));
  let pc = engine.pc_create(JsStr(NO_SERVERS));
  assert!(offerer > 0 && pc > 0, "{}", engine.js_last_error().0);
  let (offerer, pc) = (offerer as u32, pc as u32);
  engine.js_pc_create_data_channel(
    offerer,
    JsStr(r#"{"label":"x","ordered":true,"protocol":"","negotiated":false}"#),
  );
  let offer = engine.js_pc_create_offer(offerer, false).0;
  let mid = offer
    .lines()
    .find_map(|l| l.strip_prefix("a=mid:"))
    .expect("the offer has a mid")
    .trim()
    .to_string();
  let op = engine.pc_set_remote_description(pc, JsStr("offer"), JsStr(&offer));
  assert!(op > 0, "{}", engine.js_last_error().0);
  let done = events.opdone(engine, pc, op);
  assert_eq!(done.get("error"), None, "{done}");
  (pc, mid)
}

fn candidate(mid: &str) -> String {
  serde_json::json!({
    "candidate": "candidate:1 1 udp 2130706431 192.0.2.7 4000 typ host",
    "sdpMid": mid,
  })
  .to_string()
}

#[test]
fn gate_describes_its_refusals() {
  // Before `gateAttach()`, nothing is asked and connections are refused.
  let engine = engine();
  assert_eq!(
    engine.pc_create(JsStr(NO_SERVERS)),
    error::INVALID_STATE_ERROR
  );
  assert!(engine.js_last_error().0.contains("gateAttach"));
  let refused = json(
    &engine
      .js_network_create(JsStr(r#"{"port":0,"bindAddresses":["127.0.0.1"]}"#)),
  );
  assert_eq!(refused["error"], error::NOT_CAPABLE, "{refused}");
  assert!(refused["message"].as_str().unwrap().contains(NOT_ATTACHED));
  assert_eq!(decode(&engine.js_drain()).len(), 0, "nothing was asked");
}

#[test]
fn gate_request_answered_lets_the_operation_proceed() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  let mut events = Events::default();
  let (pc, mid) = answerer(&engine, &mut events);
  let op = engine.pc_add_ice_candidate(pc, JsStr(&candidate(&mid)));
  assert!(op > 0, "{}", engine.js_last_error().0);
  let request = events.request(&engine, "remoteCandidate");
  assert_eq!(request["dir"], "connect");
  assert_eq!(request["proto"], "udp");
  assert_eq!(request["host"], "192.0.2.7");
  assert_eq!(request["port"], 4000);
  assert_eq!(request["resolvedFrom"], Value::Null);
  assert_eq!(
    engine.gate_answer(ticket(&request), true, JsStr("granted")),
    0
  );
  let done = events.opdone(&engine, pc, op);
  assert_eq!(done.get("error"), None, "{done}");
  assert_eq!(
    engine.gate_answer(ticket(&request), true, JsStr("granted")),
    error::BAD_RESOURCE,
    "answered already"
  );
  // The answer is remembered: the same address isn't asked again.
  let again = engine.pc_add_ice_candidate(pc, JsStr(&candidate(&mid)));
  assert!(again > op);
  assert_eq!(events.opdone(&engine, pc, again).get("error"), None);
  assert!(
    events
      .next(&engine, Duration::from_millis(100), |h, e| h == 0
        && e["kind"] == "remoteCandidate")
      .is_none()
  );
  assert_eq!(engine.pc_close(pc), 0);
}

#[test]
fn gate_denial_fails_the_operation_with_not_capable() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  let mut events = Events::default();
  let (pc, mid) = answerer(&engine, &mut events);
  let op = engine.pc_add_ice_candidate(pc, JsStr(&candidate(&mid)));
  assert!(op > 0, "{}", engine.js_last_error().0);
  let request = events.request(&engine, "remoteCandidate");
  assert_eq!(
    engine.gate_answer(ticket(&request), false, JsStr("denied")),
    0
  );
  let done = events.opdone(&engine, pc, op);
  assert_eq!(done["error"]["kind"], "NotCapable", "{done}");
  let message = done["error"]["message"].as_str().unwrap();
  assert!(message.contains("denied"), "{message}");
  assert!(message.contains("192.0.2.7:4000"), "{message}");
  assert_eq!(engine.pc_close(pc), 0);
}

#[test]
fn an_unanswered_gate_request_times_out_as_a_refusal() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  set_gate_timeout(&engine, Duration::from_millis(200));
  let mut events = Events::default();
  let (pc, mid) = answerer(&engine, &mut events);
  let op = engine.pc_add_ice_candidate(pc, JsStr(&candidate(&mid)));
  assert!(op > 0, "{}", engine.js_last_error().0);
  let request = events.request(&engine, "remoteCandidate");
  let done = events.opdone(&engine, pc, op);
  assert_eq!(done["error"]["kind"], "NotCapable", "{done}");
  assert_eq!(
    engine.gate_answer(ticket(&request), true, JsStr("")),
    error::BAD_RESOURCE,
    "no one waits for a timed-out ticket"
  );
  assert_eq!(engine.pc_close(pc), 0);
}

#[test]
fn network_create_waits_for_the_gate() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  std::thread::scope(|scope| {
    let created = scope.spawn(|| {
      engine
        .js_network_create(JsStr(r#"{"port":0,"bindAddresses":["127.0.0.1"]}"#))
    });
    let mut events = Events::default();
    let request = events.request(&engine, "bind");
    assert_eq!(request["dir"], "listen");
    assert_eq!(request["host"], "127.0.0.1");
    assert_eq!(request["port"], Value::Null);
    // Refused (an allow would bind a socket).
    assert_eq!(
      engine.gate_answer(ticket(&request), false, JsStr("denied")),
      0
    );
    let created = json(&created.join().unwrap());
    assert_eq!(created["error"], error::NOT_CAPABLE, "{created}");
    assert!(created["message"].as_str().unwrap().contains("denied"));
  });
}

#[test]
fn closing_the_engine_refuses_what_is_asked() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  std::thread::scope(|scope| {
    let created = scope.spawn(|| {
      engine
        .js_network_create(JsStr(r#"{"port":0,"bindAddresses":["127.0.0.1"]}"#))
    });
    let mut events = Events::default();
    events.request(&engine, "bind");
    // What `Drop` does, without ending the borrow.
    engine.events.stop();
    engine
      .call(|state| {
        state.gate().detach();
        Ok(())
      })
      .unwrap();
    let created = json(&created.join().unwrap());
    assert_eq!(created["error"], error::NOT_CAPABLE, "{created}");
  });
}

// --- Engine ------------------------------------------------------------------

#[test]
fn engine_starts_and_stops() {
  let a = engine();
  let b = engine();
  assert_ne!(a.id(), b.id());
  assert!(js_build_id().0.starts_with("rtci-ffi/"));
  drop(a);
  drop(b);
}

#[test]
fn invalid_options_poison_the_engine() {
  let engine = Engine::new(JsStr("{\"nope\":1}"));
  assert!(engine.is_poisoned());
  assert_eq!(engine.last_error_code(), error::TYPE_ERROR);
  assert_eq!(engine.pc_create(JsStr(NO_SERVERS)), error::POISONED);
}

#[test]
fn bad_arguments_are_type_errors() {
  let engine = engine();
  assert_eq!(engine.pc_create(JsStr("{")), error::TYPE_ERROR);
  assert_eq!(engine.last_error_code(), error::TYPE_ERROR);
  assert!(engine.js_last_error().0.contains("RTCConfiguration"));
  assert_eq!(engine.set_log_level(JsStr("loud")), error::TYPE_ERROR);
  assert_eq!(engine.set_log_level(JsStr("off")), 0);
}

#[test]
fn unknown_handles_are_bad_resources() {
  let engine = engine();
  assert_eq!(engine.js_pc_create_offer(42, false).0, "");
  assert_eq!(engine.last_error_code(), error::BAD_RESOURCE);
  assert_eq!(engine.js_dc_send(42, 0, true, b"x"), -9.0);
  assert_eq!(engine.dc_id(42, 0), -1);
  assert_eq!(engine.js_network_addresses(42).0, "");
  assert_eq!(
    engine.pc_close(42),
    0,
    "closing an unknown handle is a no-op"
  );
  assert_eq!(engine.gate_answer(42, true, JsStr("")), error::BAD_RESOURCE);
}

#[test]
fn ice_servers_are_asked_when_used() {
  let engine = engine();
  let config = r#"{"iceServers":[{"urls":["stun:stun.example.com:3478"]}],
    "iceTransportPolicy":"all"}"#;
  assert_eq!(engine.pc_create(JsStr(config)), error::INVALID_STATE_ERROR);
  let bad =
    r#"{"iceServers":[{"urls":["http://x"]}],"iceTransportPolicy":"all"}"#;
  assert_eq!(engine.pc_create(JsStr(bad)), error::SYNTAX_ERROR);
  // Not asked at construction: the connection asks when it gathers.
  assert_eq!(engine.gate_attach(), 0);
  assert!(
    engine.pc_create(JsStr(config)) > 0,
    "{}",
    engine.js_last_error().0
  );
}

#[test]
fn connection_offer_channel_and_close() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  let pc = engine.pc_create(JsStr(NO_SERVERS));
  assert!(pc > 0, "{}", engine.js_last_error().0);
  let pc = pc as u32;
  let created = engine.js_pc_create_data_channel(
    pc,
    JsStr(
      r#"{"label":"chat","ordered":true,"protocol":"","negotiated":false}"#,
    ),
  );
  let created = json(&created);
  assert!(created["channel"].is_u64(), "{created}");
  let offer = engine.js_pc_create_offer(pc, false);
  assert!(offer.0.starts_with("v=0"), "{:?}", offer.0);
  assert!(offer.0.contains("m=application"));
  let descriptions = json(&engine.js_pc_descriptions(pc));
  assert_eq!(descriptions["currentLocal"], Value::Null);
  assert_eq!(json(&engine.js_pc_ice_selected_pair(pc)), Value::Null);
  assert_eq!(json(&engine.js_pc_selected_pair(pc)), Value::Null);
  assert!(json(&engine.js_pc_get_stats(pc, 0, false, false)).is_array());
  assert_eq!(engine.pc_close(pc), 0);
  // The connection's events end with `null`.
  assert!(drain_until(&engine, Duration::from_secs(5), |r| {
    r.handle == pc && r.json == b"null"
  }));
  assert_eq!(engine.js_pc_create_offer(pc, false).0, "");
  assert_eq!(engine.last_error_code(), error::BAD_RESOURCE);
}

// --- Media (no network: nothing is negotiated) ------------------------------

const AUDIO: &str = r#"{"kind":"audio","track":{"id":"t1","label":"mic"},"direction":"sendrecv","streams":["s1"],"sendEncodings":[],"codec":null}"#;

fn media_peer(engine: &Engine) -> u32 {
  assert_eq!(engine.gate_attach(), 0);
  let pc = engine.pc_create(JsStr(NO_SERVERS));
  assert!(pc > 0, "{}", engine.js_last_error().0);
  pc as u32
}

#[test]
fn transceivers_are_added_listed_and_offered() {
  let engine = engine();
  let pc = media_peer(&engine);
  let key = engine.pc_add_transceiver(pc, JsStr(AUDIO));
  assert!(key > 0, "{}", engine.js_last_error().0);
  let video = engine.pc_add_transceiver(
    pc,
    JsStr(
      r#"{"kind":"video","track":null,"direction":"recvonly","streams":[],"sendEncodings":[],"codec":null}"#,
    ),
  );
  assert!(video > key);
  let list = json(&engine.js_pc_transceivers(pc));
  let list = list.as_array().unwrap();
  assert_eq!(list.len(), 2);
  assert_eq!(list[0]["key"], key);
  assert_eq!(list[0]["kind"], "audio");
  assert_eq!(list[1]["kind"], "video");
  let offer = engine.js_pc_create_offer(pc, false).0;
  assert!(offer.contains("m=audio"), "{offer}");
  assert!(offer.contains("m=video"), "{offer}");
  assert!(offer.contains("a=msid:s1"), "{offer}");
}

#[test]
fn transceiver_calls_check_their_arguments() {
  let engine = engine();
  let pc = media_peer(&engine);
  let key = engine.pc_add_transceiver(pc, JsStr(AUDIO)) as u32;
  assert_eq!(engine.pc_add_transceiver(pc, JsStr("{")), error::TYPE_ERROR);
  assert_eq!(
    engine.pc_add_transceiver(
      pc,
      JsStr(
        r#"{"kind":"text","track":null,"direction":"sendrecv","streams":[],"sendEncodings":[],"codec":null}"#,
      ),
    ),
    error::TYPE_ERROR
  );
  assert_eq!(
    engine.transceiver_set_direction(pc, key, JsStr("recvonly")),
    0
  );
  let list = json(&engine.js_pc_transceivers(pc));
  assert_eq!(list[0]["direction"], "recvonly");
  assert!(engine.transceiver_set_direction(pc, key, JsStr("sideways")) < 0);
  // An unknown key or connection.
  assert!(engine.transceiver_stop(pc, 99) < 0);
  assert_eq!(engine.transceiver_stop(42, key), error::BAD_RESOURCE);
  assert_eq!(
    engine.pc_attach_track(pc, key, JsStr("{}"), JsStr("[]")),
    error::TYPE_ERROR
  );
  assert_eq!(
    engine.pc_attach_track(
      pc,
      key,
      JsStr(r#"{"id":"t2","label":"x"}"#),
      JsStr(r#"["s2"]"#)
    ),
    0
  );
  assert_eq!(engine.sender_set_streams(pc, key, JsStr(r#"["s3"]"#)), 0);
  assert_eq!(engine.sender_set_paused(pc, key, true), 0);
  assert_eq!(engine.sender_set_track_codec(pc, key, JsStr("null")), 0);
  // Stopping every extension stops the mandatory ones too (RFC 8834 5.2):
  // the engine refuses, as webrtc-extensions says.
  assert_eq!(
    engine.transceiver_set_header_extensions(pc, key, JsStr("[]")),
    error::INVALID_MODIFICATION_ERROR
  );
  assert_eq!(engine.receiver_read_rtp(pc, key, true), 0);
  assert_eq!(engine.receiver_read_frames(pc, key, true), 0);
  assert_eq!(engine.receiver_transform(pc, key, true), 0);
  assert_eq!(engine.receiver_muted(pc, key, 1), 0);
  assert_eq!(
    engine.pc_set_negotiation_options(pc, JsStr("negotiate"), false),
    0
  );
  assert_eq!(engine.transceiver_stop(pc, key), 0);
}

#[test]
fn codec_preferences_take_the_capabilities() {
  let engine = engine();
  let pc = media_peer(&engine);
  let key = engine.pc_add_transceiver(pc, JsStr(AUDIO)) as u32;
  let caps = json(&engine.js_capabilities(JsStr("audio"), false));
  let opus: Vec<Value> = caps["codecs"]
    .as_array()
    .unwrap()
    .iter()
    .filter(|c| c["mimeType"] == "audio/opus")
    .cloned()
    .collect();
  assert!(!opus.is_empty(), "{caps}");
  let prefs = serde_json::to_string(&opus).unwrap();
  assert_eq!(
    engine.transceiver_set_codec_preferences(pc, key, JsStr(&prefs)),
    0,
    "{}",
    engine.js_last_error().0
  );
  let offer = engine.js_pc_create_offer(pc, false).0;
  assert!(offer.to_ascii_lowercase().contains("opus/48000"), "{offer}");
  assert_eq!(
    engine.transceiver_set_codec_preferences(pc, key, JsStr("[{}]")),
    error::TYPE_ERROR
  );
}

#[test]
fn senders_before_negotiation_send_nothing() {
  let engine = engine();
  let pc = media_peer(&engine);
  let key = engine.pc_add_transceiver(pc, JsStr(AUDIO)) as u32;
  // Parameters before negotiation: an object, or null with no receiver
  // yet; never an error.
  let sender = json(&engine.js_sender_parameters(pc, key));
  assert!(sender.is_object() || sender.is_null(), "{sender}");
  let receiver = json(&engine.js_receiver_parameters(pc, key));
  assert!(receiver.is_object() || receiver.is_null(), "{receiver}");
  assert_eq!(
    json(&engine.js_receiver_sources(pc, key)),
    Value::Array(vec![])
  );
  // Writes before negotiation: 0 (dropped) or 1 (queued), never an error.
  let rtp = [0x80u8, 111, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0xfc];
  let frame = [0xfcu8, 0xff, 0xfe];
  for sent in [
    engine.sender_write_rtp(pc, key, InBuf::of(&rtp), rtp.len() as u32),
    engine.sender_write_frame(pc, key, InBuf::of(&frame), 3, 20.0),
    engine.sender_write_frame_at(pc, key, InBuf::of(&frame), 3, 20.0, 960),
    engine.sender_write_fake(pc, key, false),
    engine.sender_send_dtmf(pc, key, 1, 100),
    engine.receiver_request_key_frame(pc, key),
  ] {
    assert!(
      matches!(sent, 0 | 1),
      "{sent}: {}",
      engine.js_last_error().0
    );
  }
  // Not an RTP packet: a TypeError.
  assert_eq!(
    engine.sender_write_rtp(pc, key, InBuf::of(b"x"), 1),
    error::TYPE_ERROR
  );
  // No fake frame before negotiation: the JSON is `null`, no payload.
  let fake =
    buf::call_bytes(4, |o, c| engine.sender_fake_frame(pc, key, false, o, c))
      .unwrap();
  assert_eq!(&fake[..4], &4u32.to_le_bytes());
  assert_eq!(&fake[4..], b"null");
  // Media calls on an unknown connection.
  assert_eq!(
    engine.sender_write_fake(42, key, false),
    error::BAD_RESOURCE
  );
  assert_eq!(
    buf::call_bytes(4, |o, c| engine.pc_transceivers(42, o, c)),
    Err(error::BAD_RESOURCE)
  );
}

#[test]
fn json_and_bytes_frames_a_payload() {
  let out = crate::json_and_bytes(r#"{"data":null}"#, b"\x01\x02");
  assert_eq!(&out[..4], &13u32.to_le_bytes());
  assert_eq!(&out[4..17], br#"{"data":null}"#);
  assert_eq!(&out[17..], b"\x01\x02");
}

// --- RTCIceTransport (no socket: the gate refuses) ---------------------------

#[test]
fn ice_transports_need_the_gate_and_have_local_parameters() {
  let engine = engine();
  assert_eq!(engine.ice_create(), error::INVALID_STATE_ERROR);
  assert_eq!(engine.gate_attach(), 0);
  let ice = engine.ice_create();
  assert!(ice > 0, "{}", engine.js_last_error().0);
  let ice = ice as u32;
  let params = json(&engine.js_ice_local_parameters(ice));
  let params = params.as_array().unwrap();
  assert_eq!(params.len(), 2);
  // RFC 8445 5.3: at least 4 ufrag and 22 password characters.
  assert!(params[0].as_str().unwrap().len() >= 4, "{params:?}");
  assert!(params[1].as_str().unwrap().len() >= 22, "{params:?}");
  assert_eq!(json(&engine.js_ice_selected_pair(ice)), Value::Null);
  assert_eq!(
    engine.ice_start(ice, JsStr("abcd"), JsStr("0123456789012345678901"), true),
    0,
    "{}",
    engine.js_last_error().0
  );
  // A malformed candidate, a malformed server list.
  assert!(engine.ice_add_remote_candidate(ice, JsStr("nonsense")) < 0);
  assert_eq!(engine.ice_gather(ice, JsStr("{"), false), error::TYPE_ERROR);
  assert_eq!(
    engine.ice_gather(ice, JsStr(r#"[{"urls":["http://x"]}]"#), false),
    error::SYNTAX_ERROR
  );
  // Stopped: its events end, and it is gone.
  assert_eq!(engine.ice_stop(ice), 0);
  assert!(drain_until(&engine, Duration::from_secs(5), |r| {
    r.handle == ice && r.json == b"null"
  }));
  assert_eq!(engine.ice_start(ice, JsStr("a"), JsStr("b"), true), -9);
  assert_eq!(engine.ice_stop(ice), 0, "unknown: ignored");
}

#[test]
fn ice_gather_asks_the_gate_before_binding() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  let ice = engine.ice_create() as u32;
  assert_eq!(engine.ice_gather(ice, JsStr("[]"), false), 0);
  // The first question (the interface list, or a bind): refused, so
  // nothing is bound.
  let mut events = Events::default();
  let (_, request) = events
    .next(&engine, Duration::from_secs(5), |h, e| {
      h == 0 && e["type"] == "gaterequest"
    })
    .expect("a gaterequest for gathering");
  assert!(
    request["kind"] == "interfaces" || request["kind"] == "bind",
    "{request}"
  );
  assert_eq!(engine.gate_answer(ticket(&request), false, JsStr("")), 0);
  assert_eq!(engine.ice_stop(ice), 0);
}

// --- Shared engine: one thread, a sink per handle -----------------------------

#[test]
fn new_engines_have_their_own_thread() {
  let a = engine();
  let b = engine();
  assert!(!std::sync::Arc::ptr_eq(&a.core, &b.core));
}

#[test]
fn shared_handles_share_one_engine_with_their_own_sinks() {
  let a = Engine::shared(JsStr("{}"));
  let b = Engine::shared(JsStr("{}"));
  assert!(!a.is_poisoned() && !b.is_poisoned());
  assert!(std::sync::Arc::ptr_eq(&a.core, &b.core));
  assert_ne!(a.id(), b.id(), "each handle wakes with its own id");
  // Each handle's gate is its own: a attached, b not.
  assert_eq!(a.gate_attach(), 0);
  let pc = a.pc_create(JsStr(NO_SERVERS));
  assert!(pc > 0, "{}", a.js_last_error().0);
  let pc = pc as u32;
  assert_eq!(b.pc_create(JsStr(NO_SERVERS)), error::INVALID_STATE_ERROR);
  // b can't reach a's connection, nor close it.
  assert_eq!(b.js_pc_create_offer(pc, false).0, "");
  assert_eq!(b.last_error_code(), error::BAD_RESOURCE);
  assert_eq!(b.pc_close(pc), 0, "unknown to b: ignored");
  assert!(a.js_pc_create_offer(pc, false).0.starts_with("v=0"));
  // a's connection's events go to a's queue only.
  assert_eq!(a.pc_close(pc), 0);
  assert!(drain_until(&a, Duration::from_secs(5), |r| {
    r.handle == pc && r.json == b"null"
  }));
  assert_eq!(b.drain_size(0), 0);
}

#[test]
fn dropping_a_shared_handle_closes_only_what_it_made() {
  let a = Engine::shared(JsStr("{}"));
  let b = Engine::shared(JsStr("{}"));
  assert_eq!(a.gate_attach(), 0);
  assert_eq!(b.gate_attach(), 0);
  let pa = a.pc_create(JsStr(NO_SERVERS));
  let pb = b.pc_create(JsStr(NO_SERVERS)) as u32;
  assert!(pa > 0 && pb > 0);
  drop(a);
  // b and its connection carry on, on the same engine thread.
  assert!(b.js_pc_create_offer(pb, false).0.starts_with("v=0"));
  let pc = b.pc_create(JsStr(NO_SERVERS));
  assert!(pc > 0, "{}", b.js_last_error().0);
}

#[test]
fn invalid_options_fail_the_handle_not_the_shared_engine() {
  let good = Engine::shared(JsStr("{}"));
  let bad = Engine::shared(JsStr("{\"nope\":1}"));
  assert!(bad.is_poisoned());
  assert_eq!(bad.pc_create(JsStr(NO_SERVERS)), error::POISONED);
  assert!(!good.is_poisoned());
  assert_eq!(good.gate_attach(), 0);
  assert!(good.pc_create(JsStr(NO_SERVERS)) > 0);
}

#[test]
fn a_panic_on_the_engine_thread_poisons_the_engine() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  let pc = engine.pc_create(JsStr(NO_SERVERS)) as u32;
  let r: Result<(), FfiError> = engine.call(|_| panic!("engine bug"));
  assert_eq!(r.unwrap_err().code, error::POISONED);
  assert!(engine.is_poisoned());
  assert_eq!(engine.js_pc_create_offer(pc, false).0, "");
  assert_eq!(engine.last_error_code(), error::POISONED);
  // The connection was closed: its events end.
  assert!(drain_until(&engine, Duration::from_secs(5), |r| {
    r.handle == pc && r.json == b"null"
  }));
}

#[test]
fn certificates_round_trip() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  let expires = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_millis() as f64
    + 86_400_000.0;
  let info = json(&engine.js_generate_certificate(
    JsStr(r#"{"name":"ECDSA","namedCurve":"P-256"}"#),
    expires,
  ));
  let id = info["id"].as_u64().unwrap() as u32;
  assert!(info["fingerprints"][0]["value"].is_string(), "{info}");
  let pem = engine.js_certificate_to_pem(id);
  assert!(pem.0.contains("BEGIN"), "{:?}", pem.0);
  let again = json(&engine.js_certificate_from_pem(JsStr(&pem.0)));
  assert_eq!(again["fingerprints"], info["fingerprints"]);
  let config = format!(
    r#"{{"iceServers":[],"iceTransportPolicy":"all","certificates":[{id}]}}"#
  );
  assert!(engine.pc_create(JsStr(&config)) > 0);
  engine.certificate_drop(id);
  assert_eq!(engine.js_certificate_to_pem(id).0, "");
  assert_eq!(engine.last_error_code(), error::INVALID_ACCESS_ERROR);
  assert_eq!(
    engine.pc_create(JsStr(&config)),
    error::INVALID_ACCESS_ERROR
  );

  let refused = json(
    &engine.js_generate_certificate(JsStr(r#"{"name":"Ed25519"}"#), expires),
  );
  assert_eq!(refused["error"], error::NOT_SUPPORTED_ERROR);
  assert!(refused["message"].is_string());
  assert_eq!(
    engine.js_certificate_from_pem(JsStr("junk")).0,
    "",
    "not a certificate"
  );
  assert_eq!(engine.last_error_code(), error::SYNTAX_ERROR);
}

#[test]
fn capabilities_as_json() {
  let engine = engine();
  let audio = json(&engine.js_capabilities(JsStr("audio"), true));
  assert!(audio["codecs"].is_array(), "{audio}");
  assert_eq!(
    json(&engine.js_capabilities(JsStr("text"), true)),
    Value::Null
  );
}

#[test]
fn a_network_bind_is_refused_without_a_gate() {
  let engine = engine();
  let refused = json(
    &engine
      .js_network_create(JsStr(r#"{"port":0,"bindAddresses":["127.0.0.1"]}"#)),
  );
  assert_eq!(refused["error"], error::NOT_CAPABLE, "{refused}");
  let bad =
    json(&engine.js_network_create(JsStr(r#"{"bindAddresses":["nope"]}"#)));
  assert_eq!(bad["error"], error::TYPE_ERROR, "{bad}");
}

// --- Loopback (not run by default) -------------------------------------------

/// The shim's part, for the loopback test: loopback addresses only.
fn loopback_only(request: &Value) -> bool {
  request["host"]
    .as_str()
    .and_then(|h| h.parse::<std::net::IpAddr>().ok())
    .is_some_and(|ip| ip.is_loopback())
}

fn candidate_init(event: &Value) -> String {
  serde_json::json!({
    "candidate": event["candidate"],
    "sdpMid": event["sdpMid"],
    "sdpMLineIndex": event["sdpMLineIndex"],
    "usernameFragment": event["usernameFragment"],
  })
  .to_string()
}

/// Two connections of one engine over 127.0.0.1: a data channel opens and a
/// message crosses. Opens loopback sockets: `cargo test -p rtci-ffi --
/// --ignored loopback`.
#[test]
#[ignore = "opens loopback UDP sockets"]
fn loopback_data_channel() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  let a = engine.pc_create(JsStr(NO_SERVERS));
  let b = engine.pc_create(JsStr(NO_SERVERS));
  assert!(a > 0 && b > 0, "{}", engine.js_last_error().0);
  let (a, b) = (a as u32, b as u32);
  let created = json(&engine.js_pc_create_data_channel(
    a,
    JsStr(r#"{"label":"x","ordered":true,"protocol":"","negotiated":false}"#),
  ));
  let channel = created["channel"].as_u64().unwrap() as u32;
  let offer = engine.js_pc_create_offer(a, false);
  assert_eq!(
    engine.pc_set_local_description(a, JsStr("offer"), JsStr(&offer.0)),
    0
  );
  let op = engine.pc_set_remote_description(b, JsStr("offer"), JsStr(&offer.0));
  assert!(op > 0, "{}", engine.js_last_error().0);
  let answer = engine.js_pc_create_answer(b);
  assert_eq!(
    engine.pc_set_local_description(b, JsStr("answer"), JsStr(&answer.0)),
    0
  );
  let op =
    engine.pc_set_remote_description(a, JsStr("answer"), JsStr(&answer.0));
  assert!(op > 0, "{}", engine.js_last_error().0);

  let mut sent = false;
  let received = drain_until(&engine, Duration::from_secs(20), |record| {
    let event: Value = match serde_json::from_slice(&record.json) {
      Ok(event) => event,
      Err(_) => return false,
    };
    match event["type"].as_str() {
      Some("gaterequest") if record.handle == 0 => {
        let allow = loopback_only(&event);
        let ticket = event["ticket"].as_u64().unwrap() as u32;
        let _ = engine.gate_answer(ticket, allow, JsStr("denied"));
        false
      }
      Some("opdone") => {
        assert_eq!(event.get("error"), None, "{event}");
        false
      }
      Some("icecandidate") => {
        let other = if record.handle == a { b } else { a };
        let _ =
          engine.pc_add_ice_candidate(other, JsStr(&candidate_init(&event)));
        false
      }
      Some("dcopen") if record.handle == a && !sent => {
        sent = true;
        let buffered = engine.js_dc_send(a, channel, true, b"hello");
        assert!(buffered >= 0.0, "{}", engine.js_last_error().0);
        false
      }
      Some("dcmessage") if record.handle == b => {
        assert!(event.get("data").is_some(), "the payload's key is kept");
        assert_eq!(event["text"], true);
        &record.bin[..] == b"hello"
      }
      _ => false,
    }
  });
  assert!(sent, "the channel never opened");
  assert!(received, "the message never arrived");
  assert_eq!(engine.pc_close(a), 0);
  assert_eq!(engine.pc_close(b), 0);
}
