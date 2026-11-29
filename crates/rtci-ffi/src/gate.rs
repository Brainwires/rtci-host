// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! `FfiGate`: the engine's [`NetGate`] over FFI. Every question goes to the
//! shim as a `gaterequest` event (engine handle 0) and comes back through
//! `Engine::gate_answer`; the engine thread never waits on JavaScript.
//!
//! - Before `gate_attach()`, everything is refused at once ("no permission
//!   gate registered"): deny by default, also for a script that loads the
//!   library without the shim.
//! - After it, a known answer is used (answers are cached per address, as
//!   the built-in front end's checks are idempotent), and an unknown one is
//!   asked: one `gaterequest` per address while it is pending.
//!
//! rtci-host 0.1 (H1) asks synchronously only (`decide`): an unknown answer
//! is a refusal now, and the answer the shim sends serves the next attempt.
//! The asynchronous path (`ask`) is already implemented: it resolves on the
//! shim's answer, and to a refusal after [`ANSWER_TIMEOUT`], when the engine
//! closes, or when the request is dropped. Moving to H2's awaited gate is
//! then a change of the trait impl's signatures only (see the crate docs).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

use rtci_host::Direction;
use rtci_host::Host;
use rtci_host::LocalBoxFuture;
use rtci_host::NetGate;
use rtci_host::Proto;
use rtci_host::Reach;
use rtci_host::ReachKind;
use rtci_host::Verdict;
use serde::Serialize;
use tokio::sync::oneshot;

use crate::events::ENGINE_HANDLE;
use crate::events::EventQueue;
use crate::events::Record;

/// How long a question waits for the shim before it is a refusal.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// The most answers kept (the cache is emptied when it fills).
const MAX_ANSWERS: usize = 4096;

pub const NOT_ATTACHED: &str = "no permission gate registered";

/// What an answer is for: the address and direction (the permission
/// descriptor), not why the engine asks.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
  Reach {
    dir: Direction,
    host: Host,
    port: Option<u16>,
    resolved_from: Option<String>,
  },
  Interfaces,
}

impl Key {
  fn of(reach: &Reach) -> Self {
    Key::Reach {
      dir: reach.dir,
      host: reach.host.clone(),
      port: reach.port,
      resolved_from: reach.resolved_from.clone(),
    }
  }
}

/// The `gaterequest` event.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GateRequest {
  #[serde(rename = "type")]
  typ: &'static str,
  pub ticket: u32,
  /// `iceServer`, `iceServerResolved`, `remoteCandidate`, `sendTo`,
  /// `tcpDial`, `bind`, `mdns` or `interfaces`.
  pub kind: &'static str,
  /// `connect` or `listen` (`null` for `interfaces`).
  pub dir: Option<&'static str>,
  /// `udp`, `tcp` or `tls` (`null` for `interfaces`).
  pub proto: Option<&'static str>,
  /// A host name or IP (no brackets), `null` for `interfaces`.
  pub host: Option<String>,
  pub port: Option<u16>,
  pub resolved_from: Option<String>,
}

fn kind_name(kind: ReachKind) -> &'static str {
  match kind {
    ReachKind::IceServer => "iceServer",
    ReachKind::IceServerResolved => "iceServerResolved",
    ReachKind::RemoteCandidate => "remoteCandidate",
    ReachKind::SendTo => "sendTo",
    ReachKind::TcpDial => "tcpDial",
    ReachKind::Bind => "bind",
    ReachKind::Mdns => "mdns",
    _ => "other",
  }
}

fn request(ticket: u32, reach: Option<&Reach>) -> GateRequest {
  match reach {
    Some(reach) => GateRequest {
      typ: "gaterequest",
      ticket,
      kind: kind_name(reach.kind),
      dir: Some(match reach.dir {
        Direction::Connect => "connect",
        Direction::Listen => "listen",
      }),
      proto: Some(match reach.proto {
        Proto::Udp => "udp",
        Proto::Tcp => "tcp",
        Proto::Tls => "tls",
      }),
      host: Some(match &reach.host {
        Host::Name(name) => name.clone(),
        Host::Ip(IpAddr::V4(ip)) => ip.to_string(),
        Host::Ip(IpAddr::V6(ip)) => ip.to_string(),
      }),
      port: reach.port,
      resolved_from: reach.resolved_from.clone(),
    },
    None => GateRequest {
      typ: "gaterequest",
      ticket,
      kind: "interfaces",
      dir: None,
      proto: None,
      host: None,
      port: None,
      resolved_from: None,
    },
  }
}

struct Pending {
  key: Key,
  asked: Instant,
  /// `ask()` callers waiting for the answer.
  waiters: Vec<oneshot::Sender<Verdict>>,
}

#[derive(Default)]
struct Inner {
  attached: bool,
  closed: bool,
  next_ticket: u32,
  pending: HashMap<u32, Pending>,
  by_key: HashMap<Key, u32>,
  answers: HashMap<Key, Verdict>,
  /// Tests: answers every question at once (H1's synchronous gate can't
  /// wait for a shim). `None` for `interfaces`.
  #[cfg(test)]
  policy: Option<fn(Option<&Reach>) -> bool>,
}

/// The gate's state, shared by the engine thread (questions) and
/// JavaScript's thread (`gate_attach`, `gate_answer`).
#[derive(Default)]
pub struct GateState {
  inner: Mutex<Inner>,
}

impl GateState {
  pub fn new() -> Arc<Self> {
    Arc::default()
  }

  fn lock(&self) -> MutexGuard<'_, Inner> {
    self.inner.lock().unwrap_or_else(|e| e.into_inner())
  }

  /// The shim is ready to answer.
  pub fn attach(&self) {
    self.lock().attached = true;
  }

  /// Tests: attaches with a policy answering every question at once.
  #[cfg(test)]
  pub fn attach_with_policy(&self, policy: fn(Option<&Reach>) -> bool) {
    let mut inner = self.lock();
    inner.attached = true;
    inner.policy = Some(policy);
  }

  pub fn is_attached(&self) -> bool {
    self.lock().attached
  }

  /// The shim's answer to `ticket`; `false` for an unknown (answered,
  /// expired) ticket.
  pub fn answer(&self, ticket: u32, allow: bool, message: &str) -> bool {
    let mut inner = self.lock();
    let Some(pending) = inner.pending.remove(&ticket) else {
      return false;
    };
    inner.by_key.remove(&pending.key);
    let verdict = if allow {
      Verdict::Allow
    } else if message.is_empty() {
      Verdict::Deny(denial(&pending.key))
    } else {
      Verdict::Deny(format!(
        "Permission denied ({message}): {}",
        describe(&pending.key)
      ))
    };
    if inner.answers.len() >= MAX_ANSWERS {
      inner.answers.clear();
    }
    inner.answers.insert(pending.key, verdict.clone());
    drop(inner);
    for waiter in pending.waiters {
      let _ = waiter.send(verdict.clone());
    }
    true
  }

  /// The engine closes: every question pending is refused, and no new one
  /// is asked.
  pub fn close(&self) {
    let mut inner = self.lock();
    inner.closed = true;
    inner.by_key.clear();
    // Dropping the senders resolves every `ask()` to a refusal.
    inner.pending.clear();
  }

  /// A known verdict, or `None` after asking the shim (once per key while
  /// pending). `waiter` joins the question's waiters.
  fn lookup(
    &self,
    key: Key,
    reach: Option<&Reach>,
    events: &EventQueue,
    waiter: Option<oneshot::Sender<Verdict>>,
  ) -> Option<Verdict> {
    let mut inner = self.lock();
    if !inner.attached || inner.closed {
      return Some(Verdict::Deny(NOT_ATTACHED.to_string()));
    }
    if let Some(verdict) = inner.answers.get(&key) {
      return Some(verdict.clone());
    }
    #[cfg(test)]
    if let Some(policy) = inner.policy {
      return Some(if policy(reach) {
        Verdict::Allow
      } else {
        Verdict::Deny(denial(&key))
      });
    }
    // Questions the shim left unanswered for too long may be asked again.
    let now = Instant::now();
    let expired: Vec<u32> = inner
      .pending
      .iter()
      .filter(|(_, p)| now.duration_since(p.asked) >= ANSWER_TIMEOUT)
      .map(|(t, _)| *t)
      .collect();
    for ticket in expired {
      if let Some(p) = inner.pending.remove(&ticket) {
        inner.by_key.remove(&p.key);
      }
    }
    if let Some(ticket) = inner.by_key.get(&key).copied() {
      if let (Some(waiter), Some(p)) = (waiter, inner.pending.get_mut(&ticket))
      {
        p.waiters.push(waiter);
      }
      return None;
    }
    inner.next_ticket = inner.next_ticket.wrapping_add(1).max(1);
    let ticket = inner.next_ticket;
    inner.by_key.insert(key.clone(), ticket);
    inner.pending.insert(
      ticket,
      Pending {
        key,
        asked: now,
        waiters: waiter.into_iter().collect(),
      },
    );
    drop(inner);
    events.push(Record::json(ENGINE_HANDLE, &request(ticket, reach)));
    None
  }

  /// Asynchronously: the verdict once the shim answers, a refusal after
  /// [`ANSWER_TIMEOUT`] or when the question is dropped (engine closed).
  fn ask_key(
    &self,
    key: Key,
    reach: Option<&Reach>,
    events: &EventQueue,
  ) -> LocalBoxFuture<'static, Verdict> {
    let (tx, rx) = oneshot::channel();
    let denied = denial(&key);
    match self.lookup(key, reach, events, Some(tx)) {
      Some(verdict) => Box::pin(std::future::ready(verdict)),
      None => Box::pin(async move {
        match tokio::time::timeout(ANSWER_TIMEOUT, rx).await {
          Ok(Ok(verdict)) => verdict,
          _ => Verdict::Deny(denied),
        }
      }),
    }
  }
}

fn describe(key: &Key) -> String {
  match key {
    Key::Reach {
      host: Host::Ip(IpAddr::V6(ip)),
      port: Some(port),
      ..
    } => format!("[{ip}]:{port}"),
    Key::Reach {
      host,
      port: Some(port),
      ..
    } => format!("{host}:{port}"),
    Key::Reach { host, .. } => host.to_string(),
    Key::Interfaces => "networkInterfaces".to_string(),
  }
}

fn denial(key: &Key) -> String {
  match key {
    Key::Interfaces => {
      "Requires sys access to \"networkInterfaces\"".to_string()
    }
    key => format!("Requires net access to \"{}\"", describe(key)),
  }
}

/// The engine's gate: [`GateState`] plus the queue its questions go to.
pub struct FfiGate {
  state: Arc<GateState>,
  events: Arc<EventQueue>,
}

impl FfiGate {
  pub fn new(state: Arc<GateState>, events: Arc<EventQueue>) -> Self {
    Self { state, events }
  }
}

impl NetGate for FfiGate {
  fn decide(&self, reach: &Reach) -> Option<Verdict> {
    self
      .state
      .lookup(Key::of(reach), Some(reach), &self.events, None)
  }

  fn ask(&self, reach: Reach) -> LocalBoxFuture<'static, Verdict> {
    self
      .state
      .ask_key(Key::of(&reach), Some(&reach), &self.events)
  }

  fn interfaces(&self) -> Option<Verdict> {
    self.state.lookup(Key::Interfaces, None, &self.events, None)
  }

  fn ask_interfaces(&self) -> LocalBoxFuture<'static, Verdict> {
    self.state.ask_key(Key::Interfaces, None, &self.events)
  }
}
