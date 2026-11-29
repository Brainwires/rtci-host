// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! `FfiGate`: a sink's [`NetGate`] (one per JavaScript-side `Engine`
//! handle, so each thread answers with its own permissions), rtci-host's
//! [`AskGate`] with its questions forwarded to the shim as `gaterequest`
//! events (engine handle 0) and its answers coming back through
//! `Engine::gate_answer`.
//!
//! - Before `gate_attach()`, everything is refused at once
//!   ([`NOT_ATTACHED`]): deny by default, also for a script that loads the
//!   library without the shim. A refusal a connection got this way is kept
//!   for its life, which is why `pc_create` refuses to run before it.
//! - After it, a known answer is used (the gate remembers answers for every
//!   connection of the sink), and an unknown one is asked: the engine
//!   waits for the answer (no socket, name lookup or datagram before an
//!   allow), and an answer that doesn't come within the gate's timeout
//!   (10 s) is a refusal.
//!
//! Everything here lives on the engine thread (`AskGate` is `Rc`); the
//! notifier `AskGate` runs only wakes the forwarding task, which moves the
//! queued requests into the event queue.

use std::cell::Cell;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use rtci_host::AskGate;
use rtci_host::GateRequest;
use rtci_host::NetGate;
use rtci_host::Verdict;
use tokio::sync::Notify;

use crate::events::ENGINE_HANDLE;
use crate::events::EventQueue;
use crate::events::Record;

/// The refusal for every question asked before `gate_attach()`.
pub const NOT_ATTACHED: &str = rtci_host::NO_GATE_REGISTERED;

/// The most asked questions whose text is kept for a refusal's message
/// (the oldest go first: a ticket that timed out is never answered).
const MAX_ASKED: usize = 4096;

/// The engine's gate and the forwarding of its requests.
pub struct FfiGate {
  gate: AskGate,
  /// What each forwarded ticket asks, for a refusal's message.
  asked: Rc<RefCell<BTreeMap<u32, String>>>,
  /// Ends the forwarding task (the sink is gone).
  closed: Rc<Cell<bool>>,
  wake: Rc<Notify>,
}

impl FfiGate {
  /// A detached gate whose requests go to `events` as `gaterequest`
  /// records on handle 0. Spawns the forwarding task: call it on the engine
  /// thread, inside its `LocalSet`.
  pub fn new(events: Arc<EventQueue>) -> Self {
    let gate = AskGate::new();
    let asked = Rc::new(RefCell::new(BTreeMap::new()));
    let wake = Rc::new(Notify::new());
    // Runs on the engine thread, possibly while engine state is borrowed:
    // it only wakes the task (a permit is kept if the task isn't waiting).
    let notify = wake.clone();
    gate.set_notify(move || notify.notify_one());
    let source = gate.clone();
    let texts = asked.clone();
    let closed = Rc::new(Cell::new(false));
    let ended = closed.clone();
    let woken = wake.clone();
    tokio::task::spawn_local(async move {
      loop {
        woken.notified().await;
        if ended.get() {
          break;
        }
        for request in source.take_requests() {
          {
            let mut texts = texts.borrow_mut();
            texts.insert(request.ticket, describe(&request));
            while texts.len() > MAX_ASKED {
              texts.pop_first();
            }
          }
          events.push(Record::json(ENGINE_HANDLE, &request));
        }
      }
    });
    Self {
      gate,
      asked,
      closed,
      wake,
    }
  }

  /// The shim answers requests from now on.
  pub fn attach(&self) {
    self.gate.attach();
  }

  pub fn is_attached(&self) -> bool {
    self.gate.is_attached()
  }

  /// The shim's answer to `ticket`: allowed, or refused with `message`
  /// (the permission state, for the error text). `false` when nothing waits
  /// for it (an unknown ticket, answered already, timed out, or its
  /// connection closed).
  pub fn answer(&self, ticket: u32, allow: bool, message: &str) -> bool {
    let what = self.asked.borrow_mut().remove(&ticket);
    let verdict = match (allow, what) {
      (true, _) => Verdict::Allow,
      (false, Some(what)) => Verdict::Deny(denial(&what, message)),
      (false, None) => Verdict::Deny(denial("an unknown address", message)),
    };
    self.gate.answer(ticket, verdict)
  }

  /// How long a question waits for the shim (tests shorten it).
  #[cfg(test)]
  pub fn set_timeout(&self, timeout: std::time::Duration) {
    self.gate.set_timeout(timeout);
  }

  /// The engine or the sink closes: everything pending is refused, and
  /// nothing more is forwarded.
  pub fn detach(&self) {
    self.gate.detach();
    self.asked.borrow_mut().clear();
    self.closed.set(true);
    self.wake.notify_one();
  }

  /// The gate every connection and network gets.
  pub fn net_gate(&self) -> Rc<dyn NetGate> {
    Rc::new(self.gate.clone())
  }
}

/// What a request asks for, as Deno's permission messages name it
/// (`host:port`, `[v6]:port`, a bare host for a bind, `networkInterfaces`).
fn describe(request: &GateRequest) -> String {
  match (&request.host, request.port) {
    (None, _) => "networkInterfaces".to_string(),
    (Some(host), Some(port)) if host.contains(':') => {
      format!("[{host}]:{port}")
    }
    (Some(host), Some(port)) => format!("{host}:{port}"),
    (Some(host), None) => host.clone(),
  }
}

/// A refusal's message: Deno's `Requires ... access` text, or the shim's
/// permission state when it gave one.
fn denial(what: &str, message: &str) -> String {
  if !message.is_empty() {
    format!("Permission denied ({message}): {what}")
  } else if what == "networkInterfaces" {
    "Requires sys access to \"networkInterfaces\"".to_string()
  } else {
    format!("Requires net access to \"{what}\"")
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn request(host: Option<&str>, port: Option<u16>) -> GateRequest {
    GateRequest {
      ticket: 1,
      kind: "remoteCandidate",
      dir: Some("connect"),
      proto: Some("udp"),
      host: host.map(str::to_string),
      port,
      resolved_from: None,
      reach: None,
    }
  }

  #[test]
  fn describes_requests_as_deno_names_them() {
    assert_eq!(
      describe(&request(Some("192.0.2.1"), Some(5))),
      "192.0.2.1:5"
    );
    assert_eq!(describe(&request(Some("::1"), Some(5))), "[::1]:5");
    assert_eq!(describe(&request(Some("10.0.0.1"), None)), "10.0.0.1");
    assert_eq!(describe(&request(None, None)), "networkInterfaces");
    assert_eq!(
      denial("networkInterfaces", ""),
      "Requires sys access to \"networkInterfaces\""
    );
    assert_eq!(
      denial("192.0.2.1:5", "denied"),
      "Permission denied (denied): 192.0.2.1:5"
    );
  }
}
