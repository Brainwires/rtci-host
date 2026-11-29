// Copyright 2026 Brainwires. MIT OR Apache-2.0.

//! The engine thread. `rtci-host` is single-threaded (`Rc` / `RefCell`), so
//! every `Peer` and `Network` lives on one OS thread of the engine's,
//! running a current-thread tokio runtime inside a `LocalSet`. JavaScript's
//! thread posts commands (closures over a [`State`]) and blocks on each
//! reply; the engine thread never blocks on JavaScript (events and gate
//! questions go out through the queue, and what waits for a gate answer
//! waits in a task), so a reply always comes.
//!
//! # Sinks
//!
//! One engine thread can serve several JavaScript threads (the main thread
//! and its workers share the process-wide engine, `Engine::shared`). Each
//! JavaScript-side `Engine` handle is a *sink*: its own event queue (and
//! waker), its own permission gate (a worker's permissions are its own) and
//! the resources it made. A call runs with its handle's sink as
//! [`State::sink`]; a resource answers only its own sink's calls, its events
//! go to its sink's queue, and closing a sink closes its resources.

use std::cell::RefCell;
use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::rc::Weak;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;

use bytes::Bytes;
use rtci_host::IceTransport;
use rtci_host::JsEvent;
use rtci_host::NetIo;
use rtci_host::Network;
use rtci_host::Peer;
use rtci_host::PlainNetIo;
use serde::Serialize;
use tokio::sync::mpsc;

use crate::error::FfiError;
use crate::error::FfiResult;
use crate::events::EventQueue;
use crate::events::Record;
use crate::gate::FfiGate;

/// A resource of the engine, by handle.
pub enum Resource {
  Peer(Rc<Peer>),
  Network(Rc<Network>),
  /// A standalone `RTCIceTransport`.
  Ice(Rc<IceTransport>),
}

/// One JavaScript-side handle's part of the engine.
struct Sink {
  gate: FfiGate,
  events: Arc<EventQueue>,
}

/// What the engine thread owns: the resources (each with its sink), the
/// sinks, and the socket factory every resource gets.
pub struct State {
  next: u32,
  resources: HashMap<u32, (u32, Resource)>,
  sinks: HashMap<u32, Sink>,
  /// The sink of the call being run (`Engine`'s handle id).
  pub sink: u32,
  pub io: Rc<dyn NetIo>,
  /// A detached gate, for a call whose sink is gone (it refuses).
  orphan_gate: FfiGate,
  /// This state, for tasks that finish a call later (`network_create`):
  /// they borrow it between jobs, never during one.
  this: Weak<RefCell<State>>,
  /// The engine is shutting down: a resource a task finishes now is closed
  /// rather than kept.
  pub closing: bool,
}

impl State {
  /// On the engine thread, inside its `LocalSet` (the gate spawns its
  /// forwarding task).
  fn new() -> Self {
    Self {
      next: 0,
      resources: HashMap::new(),
      sinks: HashMap::new(),
      sink: 0,
      io: Rc::new(PlainNetIo),
      orphan_gate: FfiGate::new(EventQueue::new(0)),
      this: Weak::new(),
      closing: false,
    }
  }

  /// Adds sink `id` (a new JavaScript-side handle) with its queue; its gate
  /// starts detached.
  pub fn add_sink(&mut self, id: u32, events: Arc<EventQueue>) {
    let gate = FfiGate::new(events.clone());
    self.sinks.insert(id, Sink { gate, events });
  }

  /// Removes sink `id`: its gate refuses what it was asked, and its
  /// resources close (their events are dropped with the queue).
  pub fn remove_sink(&mut self, id: u32) {
    if let Some(sink) = self.sinks.remove(&id) {
      sink.gate.detach();
    }
    let owned: Vec<u32> = self
      .resources
      .iter()
      .filter(|(_, (owner, _))| *owner == id)
      .map(|(handle, _)| *handle)
      .collect();
    for handle in owned {
      if let Some((_, resource)) = self.resources.remove(&handle) {
        close(resource);
      }
    }
  }

  /// The current sink's gate (a detached one when the sink is gone).
  pub fn gate(&self) -> &FfiGate {
    self
      .sinks
      .get(&self.sink)
      .map_or(&self.orphan_gate, |sink| &sink.gate)
  }

  /// The current sink's queue.
  fn events(&self) -> Option<Arc<EventQueue>> {
    self.sinks.get(&self.sink).map(|sink| sink.events.clone())
  }

  /// A handle on this state for a task (see [`State::this`]).
  pub fn shared(&self) -> Weak<RefCell<State>> {
    self.this.clone()
  }

  /// Keeps `resource` under a new handle (never 0, the engine's own), owned
  /// by the current sink.
  pub fn insert(&mut self, resource: Resource) -> u32 {
    loop {
      self.next = self.next.wrapping_add(1);
      // Handles stay positive `i32`s: the calls that return one use the
      // negative range for errors.
      if self.next == 0 || self.next > i32::MAX as u32 {
        self.next = 1;
      }
      if !self.resources.contains_key(&self.next) {
        break;
      }
    }
    self.resources.insert(self.next, (self.sink, resource));
    self.next
  }

  /// Keeps `resource` for `sink` (a task finishing a call later, when
  /// [`State::sink`] is another call's).
  pub fn insert_for(&mut self, sink: u32, resource: Resource) -> u32 {
    let current = std::mem::replace(&mut self.sink, sink);
    let handle = self.insert(resource);
    self.sink = current;
    handle
  }

  /// The current sink's resource `handle`.
  fn own(&self, handle: u32) -> Option<&Resource> {
    match self.resources.get(&handle) {
      Some((owner, resource)) if *owner == self.sink => Some(resource),
      _ => None,
    }
  }

  pub fn peer(&self, handle: u32) -> FfiResult<Rc<Peer>> {
    match self.own(handle) {
      Some(Resource::Peer(peer)) => Ok(peer.clone()),
      _ => Err(FfiError::bad_resource("rtcPeerConnection", handle)),
    }
  }

  pub fn ice(&self, handle: u32) -> FfiResult<Rc<IceTransport>> {
    match self.own(handle) {
      Some(Resource::Ice(ice)) => Ok(ice.clone()),
      _ => Err(FfiError::bad_resource("rtcIceTransport", handle)),
    }
  }

  /// Removes and stops one of the current sink's ICE transports; unknown
  /// handles are ignored (as the built-in `op_webrtc_ice_stop`).
  pub fn stop_ice(&mut self, handle: u32) {
    if matches!(self.own(handle), Some(Resource::Ice(_)))
      && let Some((_, Resource::Ice(ice))) = self.resources.remove(&handle)
    {
      ice.stop();
    }
  }

  /// Delivers an ICE transport's events to the current sink's queue under
  /// `handle` until it stops, then the end record (`ice_next_events`
  /// resolves to `null`).
  pub fn spawn_ice_pump(&self, handle: u32, ice: Rc<IceTransport>) {
    let Some(events) = self.events() else {
      ice.stop();
      return;
    };
    tokio::task::spawn_local(async move {
      while let Some(batch) = ice.next_events().await {
        for event in batch {
          events.push(Record::json(handle, &event));
        }
      }
      events.push(Record::end(handle));
    });
  }

  pub fn network(&self, handle: u32) -> FfiResult<Rc<Network>> {
    match self.own(handle) {
      Some(Resource::Network(network)) => Ok(network.clone()),
      _ => Err(FfiError::bad_resource("webrtcNetwork", handle)),
    }
  }

  /// Removes and closes one of the current sink's connections; unknown
  /// handles are ignored (as the built-in `op_webrtc_pc_close`).
  pub fn close_peer(&mut self, handle: u32) {
    if matches!(self.own(handle), Some(Resource::Peer(_)))
      && let Some((_, Resource::Peer(peer))) = self.resources.remove(&handle)
    {
      peer.close();
    }
  }

  pub fn close_network(&mut self, handle: u32) {
    if matches!(self.own(handle), Some(Resource::Network(_)))
      && let Some((_, Resource::Network(network))) =
        self.resources.remove(&handle)
    {
      network.close();
    }
  }

  /// Delivers `peer`'s events to the current sink's queue under `handle`
  /// until it closes, then the end record (`pc_next_events` resolves to
  /// `null`).
  pub fn spawn_pump(&self, handle: u32, peer: Rc<Peer>) {
    let Some(events) = self.events() else {
      peer.close();
      return;
    };
    tokio::task::spawn_local(async move {
      while let Some(batch) = peer.next_events().await {
        for event in batch {
          events.push(record_of(handle, event));
        }
      }
      events.push(Record::end(handle));
    });
  }

  fn close_all(&mut self) {
    for (_, (_, resource)) in self.resources.drain() {
      close(resource);
    }
  }
}

fn close(resource: Resource) {
  match resource {
    Resource::Peer(peer) => peer.close(),
    Resource::Network(network) => network.close(),
    Resource::Ice(ice) => ice.stop(),
  }
}

/// Where an event's payload was: the JSON keeps the `data` key (as `null`)
/// and the record carries the bytes.
#[derive(Serialize, Debug)]
pub struct InRecord;

/// One engine event as a queue record.
pub fn record_of(handle: u32, event: JsEvent) -> Record {
  let mut bin = Bytes::new();
  let event = event.map_payload(|payload| {
    bin = payload.into_bytes();
    InRecord
  });
  Record::with_payload(handle, &event, bin)
}

type Job = Box<dyn FnOnce(&mut State) + Send>;

enum Command {
  Run(Job),
  Shutdown,
}

/// JavaScript's side of the engine thread.
pub struct EngineThread {
  tx: mpsc::UnboundedSender<Command>,
  thread: Option<JoinHandle<()>>,
  poisoned: Arc<AtomicBool>,
}

impl EngineThread {
  pub fn spawn(
    engine_id: u32,
    poisoned: Arc<AtomicBool>,
  ) -> std::io::Result<Self> {
    let (tx, rx) = mpsc::unbounded_channel();
    let flag = poisoned.clone();
    let thread = std::thread::Builder::new()
      .name(format!("rtci-ffi-engine-{engine_id}"))
      .spawn(move || run(rx, flag))?;
    Ok(Self {
      tx,
      thread: Some(thread),
      poisoned,
    })
  }

  /// A handle with no thread behind it (the thread could not start): every
  /// call answers `POISONED`.
  pub fn spawn_dead(poisoned: Arc<AtomicBool>) -> Self {
    poisoned.store(true, Ordering::Release);
    let (tx, _) = mpsc::unbounded_channel();
    Self {
      tx,
      thread: None,
      poisoned,
    }
  }

  /// Closes every resource (after a panic on JavaScript's side of a call),
  /// without waiting.
  pub fn close_all(&self) {
    let _ = self.tx.send(Command::Run(Box::new(|state: &mut State| {
      state.close_all()
    })));
  }

  pub fn is_poisoned(&self) -> bool {
    self.poisoned.load(Ordering::Acquire)
  }

  /// Runs `f` on the engine thread and waits for its result. A panic in
  /// `f`, or an engine thread that is gone, poisons the engine.
  pub fn call<R: Send + 'static>(
    &self,
    f: impl FnOnce(&mut State) -> FfiResult<R> + Send + 'static,
  ) -> FfiResult<R> {
    if self.is_poisoned() {
      return Err(FfiError::poisoned());
    }
    let (reply, result) = std::sync::mpsc::sync_channel(1);
    let job: Job = Box::new(move |state| {
      let _ = reply.send(f(state));
    });
    if self.tx.send(Command::Run(job)).is_err() {
      self.poisoned.store(true, Ordering::Release);
      return Err(FfiError::poisoned());
    }
    result.recv().unwrap_or_else(|_| {
      // The job was dropped unanswered: it panicked (and poisoned the
      // engine), or the thread ended.
      self.poisoned.store(true, Ordering::Release);
      Err(FfiError::poisoned())
    })
  }

  /// Closes every resource and joins the thread (it never waits on
  /// JavaScript, so this returns).
  pub fn shutdown(&mut self) {
    let _ = self.tx.send(Command::Shutdown);
    if let Some(thread) = self.thread.take() {
      let _ = thread.join();
    }
  }
}

impl Drop for EngineThread {
  fn drop(&mut self) {
    self.shutdown();
  }
}

fn run(mut rx: mpsc::UnboundedReceiver<Command>, poisoned: Arc<AtomicBool>) {
  let runtime = match tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()
  {
    Ok(runtime) => runtime,
    Err(e) => {
      log::error!(target: "rtci_ffi", "could not start the engine runtime: {e}");
      poisoned.store(true, Ordering::Release);
      return;
    }
  };
  let local = tokio::task::LocalSet::new();
  local.block_on(&runtime, async move {
    let state = Rc::new(RefCell::new(State::new()));
    state.borrow_mut().this = Rc::downgrade(&state);
    while let Some(command) = rx.recv().await {
      match command {
        Command::Run(job) => {
          let ran = std::panic::catch_unwind(AssertUnwindSafe(|| {
            job(&mut state.borrow_mut())
          }));
          if ran.is_err() {
            // Peers report `failed` and close, as the built-in front end's
            // panic boundary does; every later call is `POISONED`.
            poisoned.store(true, Ordering::Release);
            let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
              state.borrow_mut().close_all();
            }));
          }
        }
        Command::Shutdown => break,
      }
    }
    // Everything still asking is refused (and nothing new is asked).
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
      let mut state = state.borrow_mut();
      state.closing = true;
      for sink in state.sinks.values() {
        sink.gate.detach();
      }
      state.orphan_gate.detach();
      state.close_all();
    }));
    // Let the drivers and pumps see the close (a graceful close sends DTLS
    // close_notify / SCTP ABORT from their tasks).
    for _ in 0..8 {
      tokio::task::yield_now().await;
    }
  });
}
