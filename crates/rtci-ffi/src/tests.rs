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
use dodo_bindgen::JsSlice;
use dodo_bindgen::JsStr;
use dodo_bindgen::JsString;
use rtci_host::ErrorKind;
use serde_json::Value;

use crate::Engine;
use crate::error;
use crate::error::FfiError;
use crate::events::EventQueue;
use crate::events::Record;
use crate::events::decode;
use crate::gate::NOT_ATTACHED;

fn engine() -> Engine {
  let engine = Engine::new(JsStr("{}"));
  assert!(!engine.is_poisoned(), "{}", engine.last_error().0);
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
    for record in decode(&engine.drain(0).0) {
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
  let r: JsString = error::guarded(|| {}, || Err(FfiError::new(-2, "bad sdp")));
  assert_eq!(r.0, "");
  assert_eq!(error::last_error().code, -2);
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
      for record in decode(&engine.drain(0).0) {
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
    .thread
    .call(move |state| {
      state.gate.set_timeout(timeout);
      Ok(())
    })
    .unwrap();
}

/// A connection with a remote offer applied, ready for `addIceCandidate`:
/// `(pc, sdpMid)`.
fn answerer(engine: &Engine, events: &mut Events) -> (u32, String) {
  let offerer = engine.pc_create(JsStr(NO_SERVERS));
  let pc = engine.pc_create(JsStr(NO_SERVERS));
  assert!(offerer > 0 && pc > 0, "{}", engine.last_error().0);
  let (offerer, pc) = (offerer as u32, pc as u32);
  engine.pc_create_data_channel(
    offerer,
    JsStr(r#"{"label":"x","ordered":true,"protocol":"","negotiated":false}"#),
  );
  let offer = engine.pc_create_offer(offerer, false).0;
  let mid = offer
    .lines()
    .find_map(|l| l.strip_prefix("a=mid:"))
    .expect("the offer has a mid")
    .trim()
    .to_string();
  let op = engine.pc_set_remote_description(pc, JsStr("offer"), JsStr(&offer));
  assert!(op > 0, "{}", engine.last_error().0);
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
  assert!(engine.last_error().0.contains("gateAttach"));
  let refused = json(
    &engine
      .network_create(JsStr(r#"{"port":0,"bindAddresses":["127.0.0.1"]}"#)),
  );
  assert_eq!(refused["error"], error::NOT_CAPABLE, "{refused}");
  assert!(refused["message"].as_str().unwrap().contains(NOT_ATTACHED));
  assert_eq!(decode(&engine.drain(0).0).len(), 0, "nothing was asked");
}

#[test]
fn gate_request_answered_lets_the_operation_proceed() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  let mut events = Events::default();
  let (pc, mid) = answerer(&engine, &mut events);
  let op = engine.pc_add_ice_candidate(pc, JsStr(&candidate(&mid)));
  assert!(op > 0, "{}", engine.last_error().0);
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
  assert!(op > 0, "{}", engine.last_error().0);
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
  assert!(op > 0, "{}", engine.last_error().0);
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
        .network_create(JsStr(r#"{"port":0,"bindAddresses":["127.0.0.1"]}"#))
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
        .network_create(JsStr(r#"{"port":0,"bindAddresses":["127.0.0.1"]}"#))
    });
    let mut events = Events::default();
    events.request(&engine, "bind");
    // What `Drop` does, without ending the borrow.
    engine.events.stop();
    engine
      .thread
      .call(|state| {
        state.gate.detach();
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
  assert!(crate::build_id().0.starts_with("rtci-ffi/"));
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
  assert!(engine.last_error().0.contains("RTCConfiguration"));
  assert_eq!(engine.set_log_level(JsStr("loud")), error::TYPE_ERROR);
  assert_eq!(engine.set_log_level(JsStr("off")), 0);
}

#[test]
fn unknown_handles_are_bad_resources() {
  let engine = engine();
  assert_eq!(engine.pc_create_offer(42, false).0, "");
  assert_eq!(engine.last_error_code(), error::BAD_RESOURCE);
  assert_eq!(engine.dc_send(42, 0, true, JsSlice(b"x")), -9.0);
  assert_eq!(engine.dc_id(42, 0), -1);
  assert_eq!(engine.network_addresses(42).0, "");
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
    engine.last_error().0
  );
}

#[test]
fn connection_offer_channel_and_close() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  let pc = engine.pc_create(JsStr(NO_SERVERS));
  assert!(pc > 0, "{}", engine.last_error().0);
  let pc = pc as u32;
  let created = engine.pc_create_data_channel(
    pc,
    JsStr(
      r#"{"label":"chat","ordered":true,"protocol":"","negotiated":false}"#,
    ),
  );
  let created = json(&created);
  assert!(created["channel"].is_u64(), "{created}");
  let offer = engine.pc_create_offer(pc, false);
  assert!(offer.0.starts_with("v=0"), "{:?}", offer.0);
  assert!(offer.0.contains("m=application"));
  let descriptions = json(&engine.pc_descriptions(pc));
  assert_eq!(descriptions["currentLocal"], Value::Null);
  assert_eq!(json(&engine.pc_ice_selected_pair(pc)), Value::Null);
  assert_eq!(json(&engine.pc_selected_pair(pc)), Value::Null);
  assert!(json(&engine.pc_get_stats(pc, 0, false, false)).is_array());
  assert_eq!(engine.pc_close(pc), 0);
  // The connection's events end with `null`.
  assert!(drain_until(&engine, Duration::from_secs(5), |r| {
    r.handle == pc && r.json == b"null"
  }));
  assert_eq!(engine.pc_create_offer(pc, false).0, "");
  assert_eq!(engine.last_error_code(), error::BAD_RESOURCE);
}

#[test]
fn a_panic_on_the_engine_thread_poisons_the_engine() {
  let engine = engine();
  assert_eq!(engine.gate_attach(), 0);
  let pc = engine.pc_create(JsStr(NO_SERVERS)) as u32;
  let r: Result<(), FfiError> = engine.thread.call(|_| panic!("engine bug"));
  assert_eq!(r.unwrap_err().code, error::POISONED);
  assert!(engine.is_poisoned());
  assert_eq!(engine.pc_create_offer(pc, false).0, "");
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
  let info = json(&engine.generate_certificate(
    JsStr(r#"{"name":"ECDSA","namedCurve":"P-256"}"#),
    expires,
  ));
  let id = info["id"].as_u64().unwrap() as u32;
  assert!(info["fingerprints"][0]["value"].is_string(), "{info}");
  let pem = engine.certificate_to_pem(id);
  assert!(pem.0.contains("BEGIN"), "{:?}", pem.0);
  let again = json(&engine.certificate_from_pem(JsStr(&pem.0)));
  assert_eq!(again["fingerprints"], info["fingerprints"]);
  let config = format!(
    r#"{{"iceServers":[],"iceTransportPolicy":"all","certificates":[{id}]}}"#
  );
  assert!(engine.pc_create(JsStr(&config)) > 0);
  engine.certificate_drop(id);
  assert_eq!(engine.certificate_to_pem(id).0, "");
  assert_eq!(engine.last_error_code(), error::INVALID_ACCESS_ERROR);
  assert_eq!(
    engine.pc_create(JsStr(&config)),
    error::INVALID_ACCESS_ERROR
  );

  let refused =
    json(&engine.generate_certificate(JsStr(r#"{"name":"Ed25519"}"#), expires));
  assert_eq!(refused["error"], error::NOT_SUPPORTED_ERROR);
  assert!(refused["message"].is_string());
  assert_eq!(
    engine.certificate_from_pem(JsStr("junk")).0,
    "",
    "not a certificate"
  );
  assert_eq!(engine.last_error_code(), error::SYNTAX_ERROR);
}

#[test]
fn capabilities_as_json() {
  let engine = engine();
  let audio = json(&engine.capabilities(JsStr("audio"), true));
  assert!(audio["codecs"].is_array(), "{audio}");
  assert_eq!(json(&engine.capabilities(JsStr("text"), true)), Value::Null);
}

#[test]
fn a_network_bind_is_refused_without_a_gate() {
  let engine = engine();
  let refused = json(
    &engine
      .network_create(JsStr(r#"{"port":0,"bindAddresses":["127.0.0.1"]}"#)),
  );
  assert_eq!(refused["error"], error::NOT_CAPABLE, "{refused}");
  let bad =
    json(&engine.network_create(JsStr(r#"{"bindAddresses":["nope"]}"#)));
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
  assert!(a > 0 && b > 0, "{}", engine.last_error().0);
  let (a, b) = (a as u32, b as u32);
  let created = json(&engine.pc_create_data_channel(
    a,
    JsStr(r#"{"label":"x","ordered":true,"protocol":"","negotiated":false}"#),
  ));
  let channel = created["channel"].as_u64().unwrap() as u32;
  let offer = engine.pc_create_offer(a, false);
  assert_eq!(
    engine.pc_set_local_description(a, JsStr("offer"), JsStr(&offer.0)),
    0
  );
  let op = engine.pc_set_remote_description(b, JsStr("offer"), JsStr(&offer.0));
  assert!(op > 0, "{}", engine.last_error().0);
  let answer = engine.pc_create_answer(b);
  assert_eq!(
    engine.pc_set_local_description(b, JsStr("answer"), JsStr(&answer.0)),
    0
  );
  let op =
    engine.pc_set_remote_description(a, JsStr("answer"), JsStr(&answer.0));
  assert!(op > 0, "{}", engine.last_error().0);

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
        let buffered = engine.dc_send(a, channel, true, JsSlice(b"hello"));
        assert!(buffered >= 0.0, "{}", engine.last_error().0);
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
