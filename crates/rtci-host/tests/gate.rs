// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! The permission gate end to end, on the public API: nothing reaches the
//! network (no socket, no DNS lookup, no datagram) without an allow, an
//! asynchronous gate's answers arrive later by ticket, and a synchronous gate
//! behaves as before (its operations complete before the call returns).
//!
//! These bind loopback sockets: run them on CI (or a container), not on a
//! workstation that prompts for network access.

use std::cell::Cell;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::net::IpAddr;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;

use rtci::data_channel::RTCDataChannelInit;
use rtci_host::AskGate;
use rtci_host::DenyAllGate;
use rtci_host::Direction;
use rtci_host::ErrorKind;
use rtci_host::GateRequest;
use rtci_host::GateToken;
use rtci_host::Host;
use rtci_host::IceServerSpec;
use rtci_host::JsEvent;
use rtci_host::LocalBoxFuture;
use rtci_host::NO_GATE_REGISTERED;
use rtci_host::NetGate;
use rtci_host::NetIo;
use rtci_host::Network;
use rtci_host::NetworkArg;
use rtci_host::NetworkOptions;
use rtci_host::Peer;
use rtci_host::PeerOptions;
use rtci_host::PlainNetIo;
use rtci_host::Reach;
use rtci_host::ReachKind;
use rtci_host::UdpOpts;
use rtci_host::Verdict;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::net::UdpSocket;

// ---------------------------------------------------------------------------
// The counting socket factory
// ---------------------------------------------------------------------------

/// [`PlainNetIo`], recording every call with the token it carried, and
/// every token that doesn't match its call (checked at the end: a panic
/// here would be the engine task's, not the test's).
#[derive(Default)]
struct CountingNetIo {
  calls: RefCell<Vec<(&'static str, Reach)>>,
  probes: Cell<usize>,
  bad: RefCell<Vec<String>>,
}

impl CountingNetIo {
  fn record(&self, call: &'static str, token: &GateToken, ok: bool) {
    if !ok {
      self
        .bad
        .borrow_mut()
        .push(format!("{call} with a token for {:?}", token.reach()));
    }
    self.calls.borrow_mut().push((call, token.reach().clone()));
  }

  fn count(&self, call: &str) -> usize {
    self
      .calls
      .borrow()
      .iter()
      .filter(|(c, _)| *c == call)
      .count()
  }

  fn sockets_and_lookups(&self) -> usize {
    self.calls.borrow().len()
  }

  fn assert_tokens_matched(&self) {
    assert!(self.bad.borrow().is_empty(), "{:?}", self.bad.borrow());
  }
}

fn binds(token: &GateToken, kind: ReachKind, ip: IpAddr) -> bool {
  let r = token.reach();
  r.kind == kind && r.dir == Direction::Listen && r.host == Host::Ip(ip)
}

impl NetIo for CountingNetIo {
  fn bind_udp(
    &self,
    token: &GateToken,
    addr: SocketAddr,
    opts: UdpOpts,
  ) -> io::Result<UdpSocket> {
    self.record("bind_udp", token, binds(token, ReachKind::Bind, addr.ip()));
    PlainNetIo.bind_udp(token, addr, opts)
  }

  fn bind_mdns(
    &self,
    token: &GateToken,
    hosts: &[IpAddr],
  ) -> io::Result<UdpSocket> {
    let ok = binds(token, ReachKind::Mdns, "0.0.0.0".parse().unwrap());
    self.record("bind_mdns", token, ok);
    PlainNetIo.bind_mdns(token, hosts)
  }

  fn bind_tcp(
    &self,
    token: &GateToken,
    addr: SocketAddr,
  ) -> io::Result<TcpListener> {
    self.record("bind_tcp", token, binds(token, ReachKind::Bind, addr.ip()));
    PlainNetIo.bind_tcp(token, addr)
  }

  fn connect_tcp<'a>(
    &'a self,
    token: &'a GateToken,
    bind: Option<IpAddr>,
    to: SocketAddr,
    host: Option<&'a str>,
  ) -> LocalBoxFuture<'a, io::Result<TcpStream>> {
    let r = token.reach();
    let ok = r.dir == Direction::Connect
      && r.socket_addr() == Some(to)
      && matches!(r.kind, ReachKind::TcpDial | ReachKind::IceServerResolved);
    self.record("connect_tcp", token, ok);
    PlainNetIo.connect_tcp(token, bind, to, host)
  }

  fn resolve<'a>(
    &'a self,
    token: &'a GateToken,
    host: &'a str,
    port: u16,
  ) -> LocalBoxFuture<'a, io::Result<Vec<SocketAddr>>> {
    let r = token.reach();
    let ok = r.kind == ReachKind::IceServer
      && r.host == Host::Name(host.to_string())
      && r.port == Some(port);
    self.record("resolve", token, ok);
    PlainNetIo.resolve(token, host, port)
  }

  fn route_probe(&self, peer: IpAddr) -> Option<IpAddr> {
    self.probes.set(self.probes.get() + 1);
    PlainNetIo.route_probe(peer)
  }
}

// ---------------------------------------------------------------------------
// Gates
// ---------------------------------------------------------------------------

/// A synchronous gate that records every question: allows all but the
/// kinds in `deny`, and the interface list only when `interfaces`.
#[derive(Default)]
struct RecordingGate {
  asked: RefCell<Vec<Reach>>,
  interfaces_asked: Cell<usize>,
  interfaces: bool,
  deny: Vec<ReachKind>,
  /// Deny everything (as [`DenyAllGate`]).
  deny_all: bool,
}

impl RecordingGate {
  fn kinds(&self) -> Vec<ReachKind> {
    self.asked.borrow().iter().map(|r| r.kind).collect()
  }

  fn asked(&self, kind: ReachKind) -> Vec<Reach> {
    self
      .asked
      .borrow()
      .iter()
      .filter(|r| r.kind == kind)
      .cloned()
      .collect()
  }
}

impl NetGate for RecordingGate {
  fn decide(&self, reach: &Reach) -> Option<Verdict> {
    self.asked.borrow_mut().push(reach.clone());
    if self.deny_all {
      return DenyAllGate.decide(reach);
    }
    Some(if self.deny.contains(&reach.kind) {
      Verdict::Deny(format!("{:?} refused", reach.kind))
    } else {
      Verdict::Allow
    })
  }

  fn interfaces(&self) -> Option<Verdict> {
    self.interfaces_asked.set(self.interfaces_asked.get() + 1);
    Some(if self.interfaces && !self.deny_all {
      Verdict::Allow
    } else {
      Verdict::Deny("no interface list in tests".to_string())
    })
  }
}

/// Loopback only, everything allowed (the remote side of a test).
fn allow_all() -> Rc<RecordingGate> {
  Rc::new(RecordingGate::default())
}

/// An attached [`AskGate`] and the requests it queued, for a test acting as
/// the front end.
struct Front {
  gate: AskGate,
  queued: VecDeque<GateRequest>,
}

impl Front {
  fn new() -> Self {
    let gate = AskGate::new();
    gate.attach();
    Self {
      gate,
      queued: VecDeque::new(),
    }
  }

  fn gate(&self) -> Rc<dyn NetGate> {
    Rc::new(self.gate.clone())
  }

  /// The next request `pick` matches (others stay queued), waiting for it.
  async fn next(&mut self, pick: impl Fn(&GateRequest) -> bool) -> GateRequest {
    let found = tokio::time::timeout(Duration::from_secs(10), async {
      loop {
        self.queued.extend(self.gate.take_requests());
        if let Some(i) = self.queued.iter().position(&pick) {
          return self.queued.remove(i).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    })
    .await;
    found.unwrap_or_else(|_| {
      panic!("no such gate request; queued {:?}", self.queued)
    })
  }

  /// The queued requests of one kind (every connection also asks for the
  /// interface list when it is made, for mDNS).
  fn drain(&mut self, kind: &str) -> Vec<GateRequest> {
    self.queued.extend(self.gate.take_requests());
    self
      .queued
      .iter()
      .filter(|r| r.kind == kind)
      .cloned()
      .collect()
  }
}

fn kind(kind: &'static str) -> impl Fn(&GateRequest) -> bool {
  move |r| r.kind == kind
}

// ---------------------------------------------------------------------------
// Peers and events
// ---------------------------------------------------------------------------

fn peer(gate: Rc<dyn NetGate>, io: Rc<dyn NetIo>) -> Rc<Peer> {
  Peer::new(PeerOptions::default(), gate, io).unwrap()
}

fn remote() -> Rc<Peer> {
  peer(allow_all(), Rc::new(PlainNetIo))
}

/// A data channel offer from `remote()`, with its candidates (or not).
async fn offer(candidates: bool) -> (Rc<Peer>, String) {
  let b = remote();
  b.create_data_channel("x", RTCDataChannelInit::default())
    .unwrap();
  let offer = b.create_offer(false).unwrap();
  b.set_local_description("offer", offer.clone()).unwrap();
  let sdp = if candidates {
    let mut seen = Vec::new();
    wait_for(&b, &mut seen, gathered).await;
    b.local_description().unwrap().1
  } else {
    without_candidates(&offer)
  };
  (b, sdp)
}

fn without_candidates(sdp: &str) -> String {
  sdp
    .split_inclusive('\n')
    .filter(|l| {
      !l.starts_with("a=candidate:") && l.trim_end() != "a=end-of-candidates"
    })
    .collect()
}

/// `sdp` with one host candidate for `addr` in its first media section.
fn with_candidate(sdp: &str, addr: SocketAddr) -> String {
  let line = candidate(addr);
  let mut out = String::new();
  let mut done = false;
  for l in sdp.split_inclusive('\n') {
    out.push_str(l);
    if !done && l.starts_with("a=mid:") {
      out.push_str(&format!("a={line}\r\n"));
      done = true;
    }
  }
  assert!(done, "{sdp}");
  out
}

fn candidate(addr: SocketAddr) -> String {
  format!(
    "candidate:1 1 udp 2130706431 {} {} typ host",
    addr.ip(),
    addr.port()
  )
}

fn add_candidate(peer: &Rc<Peer>, line: &str) -> u32 {
  peer
    .add_ice_candidate(line.to_string(), Some("0".to_string()), Some(0), None)
    .unwrap()
}

fn gathered(e: &JsEvent) -> bool {
  matches!(e, JsEvent::IceGatheringState { state } if state == "complete")
}

async fn wait_for(
  peer: &Rc<Peer>,
  seen: &mut Vec<JsEvent>,
  done: impl Fn(&JsEvent) -> bool,
) {
  if seen.iter().any(&done) {
    return;
  }
  let result = tokio::time::timeout(Duration::from_secs(10), async {
    loop {
      let batch = peer.next_events().await.expect("peer closed");
      let hit = batch.iter().any(&done);
      seen.extend(batch);
      if hit {
        return;
      }
    }
  })
  .await;
  assert!(result.is_ok(), "timed out; saw {seen:#?}");
}

/// The events that came within `d`.
async fn events_within(peer: &Rc<Peer>, d: Duration) -> Vec<JsEvent> {
  let mut seen = Vec::new();
  let _ = tokio::time::timeout(d, async {
    while let Some(batch) = peer.next_events().await {
      seen.extend(batch);
    }
  })
  .await;
  seen
}

fn op_done(seen: &[JsEvent], op: u32) -> Option<Result<(), rtci_host::Error>> {
  seen.iter().find_map(|e| match e {
    JsEvent::OpDone { op: id, error } if *id == op => {
      Some(error.clone().map_or(Ok(()), Err))
    }
    _ => None,
  })
}

/// Waits for operation `op`'s `opdone`.
async fn outcome(
  peer: &Rc<Peer>,
  seen: &mut Vec<JsEvent>,
  op: u32,
) -> Result<(), rtci_host::Error> {
  wait_for(
    peer,
    seen,
    |e| matches!(e, JsEvent::OpDone { op: id, .. } if *id == op),
  )
  .await;
  op_done(seen, op).unwrap()
}

fn not_capable(r: Result<(), rtci_host::Error>) -> String {
  match r {
    Err(e) if e.kind == ErrorKind::NotCapable => e.message,
    other => panic!("expected a NotCapable refusal, got {other:?}"),
  }
}

/// A UDP socket standing in for a remote candidate: what reaches it.
async fn listener() -> (UdpSocket, SocketAddr) {
  let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
  let addr = socket.local_addr().unwrap();
  (socket, addr)
}

async fn received_within(socket: &UdpSocket, d: Duration) -> bool {
  let mut buf = [0u8; 2048];
  tokio::time::timeout(d, socket.recv_from(&mut buf))
    .await
    .is_ok()
}

// ---------------------------------------------------------------------------
// No network without an allow
// ---------------------------------------------------------------------------

#[tokio::test]
async fn gate_deny_all_creates_no_socket() {
  run_local(async {
  let io = Rc::new(CountingNetIo::default());
  let gate = Rc::new(RecordingGate {
    deny_all: true,
    ..Default::default()
  });
  let stun =
    IceServerSpec::parse("stun:stun.example.com:3478", None, None).unwrap();
  let turn = IceServerSpec::parse(
    "turn:turn.example.com:3478?transport=tcp",
    Some("user"),
    Some("pass"),
  )
  .unwrap();
  let a = Peer::new(
    PeerOptions {
      ice_servers: vec![stun, turn],
      ..Default::default()
    },
    gate.clone(),
    io.clone(),
  )
  .unwrap();
  let mut seen = Vec::new();
  a.create_data_channel("x", RTCDataChannelInit::default())
    .unwrap();
  let offer = a.create_offer(false).unwrap();
  a.set_local_description("offer", offer.clone()).unwrap();
  wait_for(&a, &mut seen, gathered).await;
  // The remote answers with its candidates; host, srflx, prflx-like and
  // `.local` candidates are signalled.
  let b = remote();
  b.set_remote_description("offer", without_candidates(&offer))
    .unwrap();
  let answer = b.create_answer().unwrap();
  b.set_local_description("answer", answer).unwrap();
  let mut seen_b = Vec::new();
  wait_for(&b, &mut seen_b, gathered).await;
  let answer = b.local_description().unwrap().1;
  let op = a.set_remote_description("answer", answer).unwrap();
  not_capable(outcome(&a, &mut seen, op).await);
  let op = a.set_remote_description(
    "answer",
    without_candidates(&b.local_description().unwrap().1),
  );
  let op = op.unwrap();
  outcome(&a, &mut seen, op).await.unwrap();
  for line in [
    "candidate:1 1 udp 2130706431 192.0.2.10 5000 typ host".to_string(),
    "candidate:2 1 udp 1694498815 198.51.100.7 6000 typ srflx raddr 0.0.0.0 rport 0"
      .to_string(),
    "candidate:3 1 udp 1845501695 203.0.113.9 7000 typ prflx raddr 0.0.0.0 rport 0"
      .to_string(),
  ] {
    let op = add_candidate(&a, &line);
    not_capable(outcome(&a, &mut seen, op).await);
  }
  let op = add_candidate(
    &a,
    "candidate:4 1 udp 2130706431 0a1b2c3d-0000-4000-8000-000000000001.local 7001 typ host",
  );
  outcome(&a, &mut seen, op).await.unwrap();
  events_within(&a, Duration::from_secs(2)).await;
  assert_eq!(io.sockets_and_lookups(), 0, "{:?}", io.calls.borrow());
  // Every reach was asked (and refused).
  let kinds = gate.kinds();
  for k in [
    ReachKind::Bind,
    ReachKind::IceServer,
    ReachKind::RemoteCandidate,
  ] {
    assert!(kinds.contains(&k), "{k:?} asked: {kinds:?}");
  }
  assert!(gate.interfaces_asked.get() > 0);
  a.close();
  b.close();
  })
  .await;
}

#[tokio::test]
async fn detached_ask_gate_denies_by_default() {
  run_local(async {
    let io = Rc::new(CountingNetIo::default());
    let gate = AskGate::new();
    let a = peer(Rc::new(gate.clone()), io.clone());
    let mut seen = Vec::new();
    a.create_data_channel("x", RTCDataChannelInit::default())
      .unwrap();
    let offer = a.create_offer(false).unwrap();
    a.set_local_description("offer", offer).unwrap();
    wait_for(&a, &mut seen, gathered).await;
    let op = add_candidate(&a, &candidate("127.0.0.1:40000".parse().unwrap()));
    let message = not_capable(outcome(&a, &mut seen, op).await);
    assert_eq!(message, NO_GATE_REGISTERED);
    assert_eq!(io.sockets_and_lookups(), 0);
    assert!(gate.take_requests().is_empty());
    a.close();
  })
  .await;
}

#[tokio::test]
async fn gate_pending_blocks_until_answer() {
  run_local(async {
    let io = Rc::new(CountingNetIo::default());
    let mut front = Front::new();
    let a = peer(front.gate(), io.clone());
    let mut seen = Vec::new();
    a.create_data_channel("x", RTCDataChannelInit::default())
      .unwrap();
    let offer = a.create_offer(false).unwrap();
    a.set_local_description("offer", offer.clone()).unwrap();

    // The binds wait for the gate: interfaces first, then the loopback bind.
    let req = front.next(kind("interfaces")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(io.sockets_and_lookups(), 0);
    assert!(
      front
        .gate
        .answer(req.ticket, Verdict::Deny("no".to_string()))
    );
    let req = front.next(kind("bind")).await;
    assert_eq!(req.host.as_deref(), Some("127.0.0.1"));
    assert_eq!(req.dir, Some("listen"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(io.sockets_and_lookups(), 0, "no socket before the allow");
    assert!(!seen.iter().any(gathered));
    assert!(front.gate.answer(req.ticket, Verdict::Allow));
    wait_for(&a, &mut seen, gathered).await;
    assert_eq!(io.count("bind_udp"), 1);

    // The remote description names a candidate the test listens on: nothing
    // reaches it, and the operation doesn't finish, before the allow.
    let (allowed_sock, allowed) = listener().await;
    let b = remote();
    b.set_remote_description("offer", without_candidates(&offer))
      .unwrap();
    let answer = b.create_answer().unwrap();
    b.set_local_description("answer", answer.clone()).unwrap();
    let answer = with_candidate(&without_candidates(&answer), allowed);
    let op = a.set_remote_description("answer", answer).unwrap();
    let req = front.next(kind("remoteCandidate")).await;
    assert_eq!(req.port, Some(allowed.port()));
    assert!(!received_within(&allowed_sock, Duration::from_secs(1)).await);
    seen.extend(events_within(&a, Duration::from_millis(100)).await);
    assert!(op_done(&seen, op).is_none(), "pending until answered");

    // A late allow (well within the timeout): the operation finishes and
    // the address gets ICE's checks.
    assert!(front.gate.answer(req.ticket, Verdict::Allow));
    outcome(&a, &mut seen, op).await.unwrap();
    assert!(received_within(&allowed_sock, Duration::from_secs(5)).await);

    // Another address, refused: the operation fails and nothing reaches it.
    let (refused_sock, refused) = listener().await;
    let op = add_candidate(&a, &candidate(refused));
    let req = front.next(kind("remoteCandidate")).await;
    assert_eq!(req.port, Some(refused.port()));
    assert!(
      front
        .gate
        .answer(req.ticket, Verdict::Deny("refused".to_string()))
    );
    assert_eq!(not_capable(outcome(&a, &mut seen, op).await), "refused");
    assert!(!received_within(&refused_sock, Duration::from_secs(1)).await);

    assert_eq!(io.count("resolve"), 0);
    assert_eq!(io.count("connect_tcp"), 0);
    assert_eq!(io.count("bind_mdns"), 0);
    io.assert_tokens_matched();
    a.close();
    b.close();
  })
  .await;
}

#[tokio::test]
async fn unanswered_question_times_out_as_deny() {
  run_local(async {
    let mut front = Front::new();
    front.gate.set_timeout(Duration::from_millis(300));
    let a = peer(front.gate(), Rc::new(PlainNetIo));
    let (_b, sdp) = offer(false).await;
    let mut seen = Vec::new();
    let op = a.set_remote_description("offer", sdp).unwrap();
    outcome(&a, &mut seen, op).await.unwrap();
    let op = add_candidate(&a, &candidate("127.0.0.1:40000".parse().unwrap()));
    let req = front.next(kind("remoteCandidate")).await;
    let message = not_capable(outcome(&a, &mut seen, op).await);
    assert!(message.contains("not answered within 300 ms"), "{message}");
    // Too late: no one waits, and the ticket is gone.
    assert!(!front.gate.answer(req.ticket, Verdict::Allow));
    assert_eq!(front.gate.pending(), 0);
    a.close();
  })
  .await;
}

/// A gate whose asks fail.
struct BrokenGate {
  panic_in_ask: bool,
}

impl NetGate for BrokenGate {
  fn decide(&self, _reach: &Reach) -> Option<Verdict> {
    None
  }

  fn ask(&self, _reach: Reach) -> LocalBoxFuture<'static, Verdict> {
    if self.panic_in_ask {
      panic!("the gate broke");
    }
    Box::pin(async { panic!("the gate's future broke") })
  }

  fn interfaces(&self) -> Option<Verdict> {
    Some(Verdict::Deny("no".to_string()))
  }
}

#[tokio::test]
async fn gate_error_is_deny() {
  run_local(async {
    for panic_in_ask in [true, false] {
      let a = peer(Rc::new(BrokenGate { panic_in_ask }), Rc::new(PlainNetIo));
      let (_b, sdp) = offer(false).await;
      let mut seen = Vec::new();
      let op = a.set_remote_description("offer", sdp).unwrap();
      outcome(&a, &mut seen, op).await.unwrap();
      let op =
        add_candidate(&a, &candidate("127.0.0.1:40000".parse().unwrap()));
      let message = not_capable(outcome(&a, &mut seen, op).await);
      assert!(message.contains("failed"), "{message}");
      a.close();
    }
    // A front end that goes away (detach) refuses what it was asked.
    let mut front = Front::new();
    let a = peer(front.gate(), Rc::new(PlainNetIo));
    let (_b, sdp) = offer(false).await;
    let mut seen = Vec::new();
    let op = a.set_remote_description("offer", sdp).unwrap();
    outcome(&a, &mut seen, op).await.unwrap();
    let op = add_candidate(&a, &candidate("127.0.0.1:40000".parse().unwrap()));
    front.next(kind("remoteCandidate")).await;
    front.gate.detach();
    assert_eq!(
      not_capable(outcome(&a, &mut seen, op).await),
      NO_GATE_REGISTERED
    );
    a.close();
  })
  .await;
}

#[tokio::test]
async fn answers_are_cached_and_asks_deduped() {
  run_local(async {
    let mut front = Front::new();
    let a = peer(front.gate(), Rc::new(PlainNetIo));
    let (_b, sdp) = offer(false).await;
    let mut seen = Vec::new();
    let op = a.set_remote_description("offer", sdp.clone()).unwrap();
    outcome(&a, &mut seen, op).await.unwrap();
    let x: SocketAddr = "127.0.0.1:40000".parse().unwrap();
    // Two operations on one address: one request.
    let first = add_candidate(&a, &candidate(x));
    let second = add_candidate(&a, &candidate(x));
    let req = front.next(kind("remoteCandidate")).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(front.drain("remoteCandidate").is_empty(), "asked once");
    front.gate.answer(req.ticket, Verdict::Allow);
    outcome(&a, &mut seen, first).await.unwrap();
    outcome(&a, &mut seen, second).await.unwrap();
    // Asked again later: answered from the cache.
    let third = add_candidate(&a, &candidate(x));
    outcome(&a, &mut seen, third).await.unwrap();
    // A refusal is remembered too.
    let y: SocketAddr = "127.0.0.1:40001".parse().unwrap();
    let op = add_candidate(&a, &candidate(y));
    let req = front.next(kind("remoteCandidate")).await;
    front
      .gate
      .answer(req.ticket, Verdict::Deny("no".to_string()));
    not_capable(outcome(&a, &mut seen, op).await);
    let op = add_candidate(&a, &candidate(y));
    not_capable(outcome(&a, &mut seen, op).await);
    // Another connection on the same gate: the gate's memory answers at
    // once (`decide`), so its operation finishes before the call returns.
    let c = peer(front.gate(), Rc::new(PlainNetIo));
    let (_d, sdp) = offer(false).await;
    let mut seen_c = Vec::new();
    let op = c.set_remote_description("offer", sdp).unwrap();
    outcome(&c, &mut seen_c, op).await.unwrap();
    let op = add_candidate(&c, &candidate(x));
    let batch = c.next_events().await.unwrap();
    assert_eq!(op_done(&batch, op), Some(Ok(())), "{batch:?}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(front.drain("remoteCandidate").is_empty());
    a.close();
    c.close();
  })
  .await;
}

#[tokio::test]
async fn operations_complete_in_order() {
  run_local(async {
    let mut front = Front::new();
    let a = peer(front.gate(), Rc::new(PlainNetIo));
    let (_b, sdp) = offer(false).await;
    let mut seen = Vec::new();
    let op = a.set_remote_description("offer", sdp).unwrap();
    outcome(&a, &mut seen, op).await.unwrap();
    let first =
      add_candidate(&a, &candidate("127.0.0.1:40000".parse().unwrap()));
    // End-of-candidates needs no answer, but waits for the one before it.
    let second = add_candidate(&a, "");
    let req = front.next(kind("remoteCandidate")).await;
    seen.extend(events_within(&a, Duration::from_millis(200)).await);
    assert!(op_done(&seen, second).is_none());
    front.gate.answer(req.ticket, Verdict::Allow);
    outcome(&a, &mut seen, second).await.unwrap();
    let order: Vec<u32> = seen
      .iter()
      .filter_map(|e| match e {
        JsEvent::OpDone { op, .. } => Some(*op),
        _ => None,
      })
      .collect();
    let i = order.iter().position(|o| *o == first).unwrap();
    let j = order.iter().position(|o| *o == second).unwrap();
    assert!(i < j, "{order:?}");
    a.close();
  })
  .await;
}

#[tokio::test]
async fn closing_finishes_waiting_operations() {
  run_local(async {
    let mut front = Front::new();
    let a = peer(front.gate(), Rc::new(PlainNetIo));
    let (_b, sdp) = offer(false).await;
    let mut seen = Vec::new();
    let op = a.set_remote_description("offer", sdp).unwrap();
    outcome(&a, &mut seen, op).await.unwrap();
    let op = add_candidate(&a, &candidate("127.0.0.1:40000".parse().unwrap()));
    let req = front.next(kind("remoteCandidate")).await;
    a.close();
    while let Some(batch) = a.next_events().await {
      seen.extend(batch);
    }
    match op_done(&seen, op) {
      Some(Err(e)) => assert_eq!(e.kind, ErrorKind::InvalidState),
      other => panic!("{other:?}"),
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!front.gate.answer(req.ticket, Verdict::Allow));
  })
  .await;
}

// ---------------------------------------------------------------------------
// A synchronous gate behaves as before
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sync_gate_finishes_operations_before_returning() {
  run_local(async {
    let refuse: SocketAddr = "127.0.0.1:40000".parse().unwrap();
    let gate = Rc::new(RecordingGate {
      deny: vec![],
      ..Default::default()
    });
    let a = peer(gate, Rc::new(PlainNetIo));
    let (_b, sdp) = offer(true).await;
    let op = a.set_remote_description("offer", sdp).unwrap();
    // Applied already: the answer can be made at once, and the `opdone` is
    // the first event out.
    a.create_answer().unwrap();
    let batch = a.next_events().await.unwrap();
    assert_eq!(op_done(&batch, op), Some(Ok(())), "{batch:?}");
    let denying = Rc::new(RecordingGate {
      deny: vec![ReachKind::RemoteCandidate],
      ..Default::default()
    });
    let c = peer(denying, Rc::new(PlainNetIo));
    let (_d, sdp) = offer(false).await;
    let op = c.set_remote_description("offer", sdp).unwrap();
    let batch = c.next_events().await.unwrap();
    assert_eq!(op_done(&batch, op), Some(Ok(())));
    let op = add_candidate(&c, &candidate(refuse));
    let batch = c.next_events().await.unwrap();
    not_capable(op_done(&batch, op).unwrap());
    a.close();
    c.close();
  })
  .await;
}

#[tokio::test]
async fn sync_gate_connects_with_a_token_for_every_socket() {
  run_local(async {
    let io = Rc::new(CountingNetIo::default());
    let a = peer(allow_all(), io.clone());
    let b = remote();
    let (mut ea, mut eb) = (Vec::new(), Vec::new());
    a.create_data_channel("chat", RTCDataChannelInit::default())
      .unwrap();
    let offer = a.create_offer(false).unwrap();
    a.set_local_description("offer", offer).unwrap();
    wait_for(&a, &mut ea, gathered).await;
    b.set_remote_description("offer", a.local_description().unwrap().1)
      .unwrap();
    let answer = b.create_answer().unwrap();
    b.set_local_description("answer", answer).unwrap();
    wait_for(&b, &mut eb, gathered).await;
    a.set_remote_description("answer", b.local_description().unwrap().1)
      .unwrap();
    let open = |e: &JsEvent| matches!(e, JsEvent::DataChannelOpen { .. });
    wait_for(&a, &mut ea, open).await;
    wait_for(&b, &mut eb, open).await;
    assert!(io.count("bind_udp") >= 1);
    io.assert_tokens_matched();
    a.close();
    b.close();
  })
  .await;
}

// ---------------------------------------------------------------------------
// One test per ReachKind
// ---------------------------------------------------------------------------

#[tokio::test]
async fn reach_kind_bind() {
  run_local(async {
    let io = Rc::new(CountingNetIo::default());
    let gate = allow_all();
    let a = peer(gate.clone(), io.clone());
    let mut seen = Vec::new();
    a.create_data_channel("x", RTCDataChannelInit::default())
      .unwrap();
    let offer = a.create_offer(false).unwrap();
    a.set_local_description("offer", offer).unwrap();
    wait_for(&a, &mut seen, gathered).await;
    let asked = gate.asked(ReachKind::Bind);
    assert!(
      asked
        .iter()
        .any(|r| r.dir == Direction::Listen && r.port.is_none()),
      "{asked:?}"
    );
    assert_eq!(io.count("bind_udp"), 1);
    io.assert_tokens_matched();
    a.close();
  })
  .await;
}

#[tokio::test]
async fn reach_kind_ice_server_and_resolved() {
  run_local(async {
    let (server, addr) = listener().await;
    let io = Rc::new(CountingNetIo::default());
    let gate = allow_all();
    let url = format!("stun:127.0.0.1:{}", addr.port());
    let a = Peer::new(
      PeerOptions {
        ice_servers: vec![IceServerSpec::parse(&url, None, None).unwrap()],
        ..Default::default()
      },
      gate.clone(),
      io.clone(),
    )
    .unwrap();
    a.create_data_channel("x", RTCDataChannelInit::default())
      .unwrap();
    let offer = a.create_offer(false).unwrap();
    a.set_local_description("offer", offer).unwrap();
    // The binding request reaches the server once both were allowed.
    assert!(received_within(&server, Duration::from_secs(5)).await);
    let before_dns = gate.asked(ReachKind::IceServer);
    assert_eq!(before_dns.len(), 1, "{before_dns:?}");
    assert_eq!(before_dns[0].host, Host::Name("127.0.0.1".to_string()));
    assert_eq!(before_dns[0].port, Some(addr.port()));
    let resolved = gate.asked(ReachKind::IceServerResolved);
    assert_eq!(resolved.len(), 1, "{resolved:?}");
    assert_eq!(resolved[0].socket_addr(), Some(addr));
    assert_eq!(resolved[0].resolved_from.as_deref(), Some("127.0.0.1"));
    assert_eq!(io.count("resolve"), 1);
    io.assert_tokens_matched();
    a.close();
  })
  .await;
}

#[tokio::test]
async fn reach_kind_ice_server_denied_is_not_resolved() {
  run_local(async {
    let io = Rc::new(CountingNetIo::default());
    let gate = Rc::new(RecordingGate {
      deny: vec![ReachKind::IceServer],
      ..Default::default()
    });
    let a = Peer::new(
      PeerOptions {
        ice_servers: vec![
          IceServerSpec::parse("stun:stun.example.com", None, None).unwrap(),
        ],
        ..Default::default()
      },
      gate.clone(),
      io.clone(),
    )
    .unwrap();
    let mut seen = Vec::new();
    a.create_data_channel("x", RTCDataChannelInit::default())
      .unwrap();
    let offer = a.create_offer(false).unwrap();
    a.set_local_description("offer", offer).unwrap();
    wait_for(&a, &mut seen, gathered).await;
    assert_eq!(io.count("resolve"), 0);
    assert!(seen.iter().any(|e| matches!(
      e,
      JsEvent::IceCandidateError { url, .. } if url.starts_with("stun:")
    )));
    a.close();
  })
  .await;
}

#[tokio::test]
async fn reach_kind_remote_candidate() {
  run_local(async {
    let gate = allow_all();
    let a = peer(gate.clone(), Rc::new(PlainNetIo));
    let (_b, sdp) = offer(false).await;
    let mut seen = Vec::new();
    let op = a.set_remote_description("offer", sdp).unwrap();
    outcome(&a, &mut seen, op).await.unwrap();
    let x: SocketAddr = "127.0.0.1:40000".parse().unwrap();
    let op = add_candidate(&a, &candidate(x));
    outcome(&a, &mut seen, op).await.unwrap();
    let asked = gate.asked(ReachKind::RemoteCandidate);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].socket_addr(), Some(x));
    assert_eq!(asked[0].dir, Direction::Connect);
    a.close();
  })
  .await;
}

#[tokio::test]
async fn reach_kind_send_to() {
  run_local(async {
    // A learns B only from B's checks (peer-reflexive): its answers are the
    // first datagrams to a new address.
    let gate = allow_all();
    let a = peer(gate.clone(), Rc::new(PlainNetIo));
    let b = remote();
    let (mut ea, mut eb) = (Vec::new(), Vec::new());
    a.create_data_channel("x", RTCDataChannelInit::default())
      .unwrap();
    let offer = a.create_offer(false).unwrap();
    a.set_local_description("offer", offer).unwrap();
    wait_for(&a, &mut ea, gathered).await;
    b.set_remote_description("offer", a.local_description().unwrap().1)
      .unwrap();
    let answer = b.create_answer().unwrap();
    b.set_local_description("answer", answer).unwrap();
    wait_for(&b, &mut eb, gathered).await;
    let answer = without_candidates(&b.local_description().unwrap().1);
    a.set_remote_description("answer", answer).unwrap();
    let found = tokio::time::timeout(Duration::from_secs(10), async {
      while gate.asked(ReachKind::SendTo).is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
      }
    })
    .await;
    assert!(found.is_ok(), "asked {:?}", gate.kinds());
    a.close();
    b.close();
  })
  .await;
}

fn tcp_network(gate: &dyn NetGate, io: &dyn NetIo) -> Rc<Network> {
  let options = NetworkOptions::parse(NetworkArg {
    tcp_port: Some(0),
    include_loopback: true,
    ..Default::default()
  })
  .unwrap();
  Network::new(options, gate, io).unwrap()
}

#[tokio::test]
async fn reach_kind_tcp_dial() {
  run_local(async {
    let io = Rc::new(CountingNetIo::default());
    let gate = allow_all();
    let net_a = tcp_network(&*gate, &*io);
    let net_b = tcp_network(&*allow_all(), &PlainNetIo);
    assert_eq!(io.count("bind_tcp"), 1);
    let a = Peer::new(
      PeerOptions {
        network: Some(net_a.clone()),
        ..Default::default()
      },
      gate.clone(),
      io.clone(),
    )
    .unwrap();
    let b = Peer::new(
      PeerOptions {
        network: Some(net_b.clone()),
        ..Default::default()
      },
      allow_all(),
      Rc::new(PlainNetIo),
    )
    .unwrap();
    let (mut ea, mut eb) = (Vec::new(), Vec::new());
    a.create_data_channel("tcp", RTCDataChannelInit::default())
      .unwrap();
    let offer = a.create_offer(false).unwrap();
    a.set_local_description("offer", offer).unwrap();
    wait_for(&a, &mut ea, gathered).await;
    // A dials: B sees only A's active candidate, A only B's passive one.
    let keep = |sdp: &str, keep: &str| -> String {
      sdp
        .split_inclusive('\n')
        .filter(|l| !l.starts_with("a=candidate:") || l.contains(keep))
        .collect()
    };
    let offer = keep(&a.local_description().unwrap().1, "tcptype active");
    b.set_remote_description("offer", offer).unwrap();
    let answer = b.create_answer().unwrap();
    b.set_local_description("answer", answer).unwrap();
    wait_for(&b, &mut eb, gathered).await;
    let answer = keep(&b.local_description().unwrap().1, "tcptype passive");
    a.set_remote_description("answer", answer).unwrap();
    let open = |e: &JsEvent| matches!(e, JsEvent::DataChannelOpen { .. });
    wait_for(&a, &mut ea, open).await;
    let dials = gate.asked(ReachKind::TcpDial);
    assert!(!dials.is_empty(), "asked {:?}", gate.kinds());
    assert!(dials.iter().all(|r| r.proto == rtci_host::Proto::Tcp));
    assert!(io.count("connect_tcp") >= 1);
    assert!(
      io.calls
        .borrow()
        .iter()
        .filter(|(c, _)| *c == "connect_tcp")
        .all(|(_, r)| r.kind == ReachKind::TcpDial)
    );
    io.assert_tokens_matched();
    a.close();
    b.close();
    net_a.close();
    net_b.close();
  })
  .await;
}

#[tokio::test]
async fn reach_kind_mdns() {
  run_local(async {
    let io = Rc::new(CountingNetIo::default());
    let gate = Rc::new(RecordingGate {
      interfaces: true,
      deny: vec![ReachKind::Mdns],
      ..Default::default()
    });
    // No port and no TCP port: the network binds nothing.
    let net = Network::new(
      NetworkOptions::parse(NetworkArg {
        mdns: Some(true),
        ..Default::default()
      })
      .unwrap(),
      &*gate,
      &*io,
    )
    .unwrap();
    let a = Peer::new(
      PeerOptions {
        network: Some(net.clone()),
        ..Default::default()
      },
      gate.clone(),
      io.clone(),
    )
    .unwrap();
    let asked = gate.asked(ReachKind::Mdns);
    assert_eq!(asked.len(), 1, "stops at the first refusal: {asked:?}");
    assert_eq!(asked[0].dir, Direction::Listen);
    assert_eq!(io.count("bind_mdns"), 0);
    let batch = a.next_events().await.unwrap();
    assert!(batch.iter().any(|e| matches!(
    e,
    JsEvent::IceCandidateError { error_text, .. } if error_text.contains("mDNS")
  )));
    a.close();
    net.close();
  })
  .await;
}

#[tokio::test]
async fn reach_kind_mdns_asked_when_a_name_needs_resolving() {
  run_local(async {
  // An asynchronous gate hasn't answered at construction: the connection
  // asks again for the first `.local` candidate, and binds nothing on a
  // refusal.
  let io = Rc::new(CountingNetIo::default());
  let mut front = Front::new();
  let a = peer(front.gate(), io.clone());
  let req = front.next(kind("interfaces")).await;
  front.gate.answer(req.ticket, Verdict::Allow);
  let (_b, sdp) = offer(false).await;
  let mut seen = Vec::new();
  let op = a.set_remote_description("offer", sdp).unwrap();
  outcome(&a, &mut seen, op).await.unwrap();
  let op = add_candidate(
    &a,
    "candidate:4 1 udp 2130706431 0a1b2c3d-0000-4000-8000-000000000001.local 7001 typ host",
  );
  let req = front.next(kind("mdns")).await;
  assert_eq!(req.host.as_deref(), Some("0.0.0.0"));
  assert_eq!(io.count("bind_mdns"), 0);
  front
    .gate
    .answer(req.ticket, Verdict::Deny("no".to_string()));
  // Skipped, as a browser skips a candidate it can't use.
  outcome(&a, &mut seen, op).await.unwrap();
  assert_eq!(io.count("bind_mdns"), 0);
  a.close();
  })
  .await;
}

// ---------------------------------------------------------------------------
// Event shapes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn event_shapes() {
  run_local(async {
    let mut front = Front::new();
    let a = peer(front.gate(), Rc::new(PlainNetIo));
    let (_b, sdp) = offer(false).await;
    let mut seen = Vec::new();
    let op = a.set_remote_description("offer", sdp).unwrap();
    outcome(&a, &mut seen, op).await.unwrap();
    let ok = serde_json::to_value(
      seen
        .iter()
        .find(|e| matches!(e, JsEvent::OpDone { .. }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(ok, serde_json::json!({ "type": "opdone", "op": op }));
    let op = add_candidate(&a, &candidate("[::1]:40000".parse().unwrap()));
    let req = front.next(kind("remoteCandidate")).await;
    assert_eq!(
      serde_json::to_value(&req).unwrap(),
      serde_json::json!({
        "type": "gaterequest",
        "ticket": req.ticket,
        "kind": "remoteCandidate",
        "dir": "connect",
        "proto": "udp",
        "host": "::1",
        "port": 40000,
        "resolvedFrom": null,
      })
    );
    front
      .gate
      .answer(req.ticket, Verdict::Deny("refused".to_string()));
    not_capable(outcome(&a, &mut seen, op).await);
    let done = seen
      .iter()
      .find(|e| matches!(e, JsEvent::OpDone { op: id, .. } if *id == op))
      .unwrap();
    assert_eq!(
      serde_json::to_value(done).unwrap(),
      serde_json::json!({
        "type": "opdone",
        "op": op,
        "error": { "kind": "NotCapable", "message": "refused" },
      })
    );
    a.close();
    // The interface-list question.
    let front = Front::new();
    let c = peer(front.gate(), Rc::new(PlainNetIo));
    let mut front = front;
    let req = front.next(kind("interfaces")).await;
    assert_eq!(
      serde_json::to_value(&req).unwrap(),
      serde_json::json!({
        "type": "gaterequest",
        "ticket": req.ticket,
        "kind": "interfaces",
        "dir": null,
        "proto": null,
        "host": null,
        "port": null,
        "resolvedFrom": null,
      })
    );
    c.close();
  })
  .await;
}

/// Runs an async test body inside a [`tokio::task::LocalSet`] so
/// `!Send` tasks work identically with and without `deno-runtime`.
async fn run_local<F: std::future::Future>(f: F) -> F::Output {
  tokio::task::LocalSet::new().run_until(f).await
}
