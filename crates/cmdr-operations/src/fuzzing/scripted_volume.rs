//! [`ScriptedVolume`]: the outermost layer of every side the harness hands the
//! engine. It forwards the whole `Volume` trait (`forward_volume_methods!`'s
//! full form, so no answer reaches a trait default unseen) and records every
//! async call in one [`CallTrace`] the two sides share: a call's place in that
//! trace is its global count, and the trace's [`CallHook`] (the interrupt
//! script, `interrupt.rs`) fires a step's interrupt at the call its `k` names.

use std::ops::ControlFlow;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::ThreadId;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{
    Answering, LandedWrite, SourceCheckProgress, StreamLength, StreamWriteProgress, Volume, VolumeError,
    VolumeReadStream, WriteMode,
};

use crate::transfer::volume::Firing;

/// Which side of the pair a volume plays. A same-volume pair is side A alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Side {
    /// The first side (bytes 1–2 of the input).
    A,
    /// The second side (bytes 3–4).
    B,
}

/// One async `Volume` call, as the engine made it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Call {
    /// The side whose volume took it.
    pub(crate) side: Side,
    /// The trait method's name.
    pub(crate) method: &'static str,
    /// Its `&AppPath` and `&[AppPathBuf]` arguments, in order.
    pub(crate) paths: Vec<AppPathBuf>,
    /// The thread that made the call, so a call off the runtime shows.
    pub(crate) thread: ThreadId,
}

/// What a traced call answers to once it's recorded: the interrupt script.
/// A trait here, so the wrapper knows nothing of what an interrupt does.
pub(crate) trait CallHook: Send + Sync {
    /// The call at trace index `index`, whose answer can carry a
    /// `VolumeError` when `fallible`: what the wrapper does with it.
    fn on_call(&self, index: usize, call: &Call, fallible: bool) -> Firing;
}

/// Hears of every traced call right before the inner volume gets it, and right after it returned:
/// where the crash points take the volumes as they are (`crash/capture.rs`).
pub(crate) trait CallWatch: Send + Sync {
    /// The call at trace index `index` is about to be made, or turned down by the hook.
    fn before(&self, index: usize, call: &Call);
    /// It returned, and the engine hasn't heard yet. Not told of a `get_metadata`, which changes
    /// nothing, nor of a call the hook answered.
    fn after(&self, index: usize, call: &Call);
}

/// Lets a call made on the blocking pool take its place in the trace only
/// while the runtime's one thread is parked, and keeps that thread from
/// running on until the call is recorded. A remote-backed archive reads its
/// parent from the pool (`cmdr-archive`'s `volume_streams.rs` `block_on`s
/// the parent's `read_range`), side by side with the runtime: without this,
/// where such a call lands among the runtime's calls is the wall clock's to
/// say, and so is which call an interrupt's `k` names (`DETAILS.md` §
/// "Determinism"). The runtime parks only once every task it could run has
/// run, which is the same point on every run.
pub(crate) struct Turnstile {
    runtime: ThreadId,
    state: Mutex<Gate>,
    changed: Condvar,
}

/// Where the runtime's thread is, and whether a pool call holds it back.
// DEFAULT-OK: the runtime starts out running, and nothing holds it.
#[derive(Default)]
struct Gate {
    parked: bool,
    held: bool,
    /// The program is over, and the runtime with it.
    over: bool,
}

impl Turnstile {
    /// A turnstile for the runtime that runs on `runtime`.
    pub(crate) fn new(runtime: ThreadId) -> Self {
        Self {
            runtime,
            state: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    /// The runtime's `on_thread_park`.
    pub(crate) fn parking(&self) {
        if std::thread::current().id() == self.runtime {
            self.state.lock_ignore_poison().parked = true;
            self.changed.notify_all();
        }
    }

    /// The runtime's `on_thread_unpark`: waits out a pool call being recorded.
    pub(crate) fn unparked(&self) {
        if std::thread::current().id() != self.runtime {
            return;
        }
        let mut gate = self.state.lock_ignore_poison();
        while gate.held {
            gate = self
                .changed
                .wait(gate)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        gate.parked = false;
    }

    /// Lets every call through from here on: the program is over, so the runtime parks no more. A pool
    /// call may still come then, from a reader whose copy was refused, and the runtime's drop waits
    /// for the pool: held back, the two would wait for each other.
    pub(crate) fn over(&self) {
        self.state.lock_ignore_poison().over = true;
        self.changed.notify_all();
    }

    /// Runs `record` on the runtime's thread at once, and on any other thread
    /// once the runtime has parked, holding it parked until `record` is done.
    fn admit<T>(&self, record: impl FnOnce() -> T) -> T {
        if std::thread::current().id() == self.runtime {
            return record();
        }
        let mut gate = self.state.lock_ignore_poison();
        while !gate.over && (!gate.parked || gate.held) {
            gate = self
                .changed
                .wait(gate)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        gate.held = true;
        drop(gate);
        let recorded = record();
        self.state.lock_ignore_poison().held = false;
        self.changed.notify_all();
        recorded
    }
}

/// Every call both sides took, in the order they were made, and the hook
/// each one answers to.
// DEFAULT-OK: an empty trace is the truth before the first call, and with no hook every call forwards.
#[derive(Default)]
pub(crate) struct CallTrace {
    calls: Mutex<Vec<Call>>,
    hook: Option<Arc<dyn CallHook>>,
    turnstile: Option<Arc<Turnstile>>,
    watch: OnceLock<Arc<dyn CallWatch>>,
}

impl std::fmt::Debug for CallTrace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallTrace")
            .field("calls", &self.calls)
            .field("hooked", &self.hook.is_some())
            .field("watched", &self.watch.get().is_some())
            .finish()
    }
}

impl CallTrace {
    /// A trace whose every call answers to `hook`.
    pub(crate) fn hooked(hook: Arc<dyn CallHook>) -> Self {
        Self {
            calls: Mutex::default(),
            hook: Some(hook),
            turnstile: None,
            watch: OnceLock::new(),
        }
    }

    /// This trace, admitting calls through `turnstile`.
    pub(crate) fn admitting_through(self, turnstile: Arc<Turnstile>) -> Self {
        Self {
            turnstile: Some(turnstile),
            ..self
        }
    }

    /// Tells `watch` of every call from now on. Once per trace.
    pub(crate) fn watch_with(&self, watch: Arc<dyn CallWatch>) {
        assert!(self.watch.set(watch).is_ok(), "a trace takes one watch");
    }

    /// The calls so far.
    pub(crate) fn calls(&self) -> Vec<Call> {
        self.calls.lock_ignore_poison().clone()
    }

    /// How many calls so far: the index the next one takes.
    pub(crate) fn len(&self) -> usize {
        self.calls.lock_ignore_poison().len()
    }

    /// Records `call` and asks the hook what it does with it.
    fn record(&self, call: Call, fallible: bool) -> (usize, Firing) {
        match &self.turnstile {
            Some(turnstile) => turnstile.admit(|| self.record_now(call, fallible)),
            None => self.record_now(call, fallible),
        }
    }

    fn record_now(&self, call: Call, fallible: bool) -> (usize, Firing) {
        let index = {
            let mut calls = self.calls.lock_ignore_poison();
            calls.push(call.clone());
            calls.len() - 1
        };
        if let Some(watch) = self.watch.get() {
            watch.before(index, &call);
        }
        let firing = match &self.hook {
            Some(hook) => hook.on_call(index, &call, fallible),
            None => Firing::default(),
        };
        (index, firing)
    }
}

/// A side's outermost wrapper: every answer is the inner volume's, and every
/// async call lands in the shared trace as it's made (sync capability getters
/// carry no I/O and stay out of it).
///
/// A derived method (`open_read_stream_for_copy`, `delete_files`) reaches the
/// inner volume whole, so the trace names the call the ENGINE made, once,
/// whatever the inner volume's default does with it.
pub(crate) struct ScriptedVolume {
    inner: Arc<dyn Volume>,
    side: Side,
    trace: Arc<CallTrace>,
}

impl ScriptedVolume {
    /// Wraps `inner` as `side`, recording into `trace`.
    pub(crate) fn wrap(inner: Arc<dyn Volume>, side: Side, trace: Arc<CallTrace>) -> Arc<Self> {
        Arc::new(Self { inner, side, trace })
    }

    /// The `traced by` hook: one call, recorded as it's made, and what the
    /// step's interrupt does with it.
    ///
    /// A stat on a server that takes requests side by side answers a turn of the runtime later, so
    /// what the engine asks together is under way together, as over a network: an interrupt then
    /// lands between one original's delete and the answers about its neighbors.
    fn trace(&self, method: &'static str, paths: Vec<AppPathBuf>, fallible: bool) -> Firing {
        let call = Call {
            side: self.side,
            method,
            paths,
            thread: std::thread::current().id(),
        };
        let (index, mut firing) = self.trace.record(call.clone(), fallible);
        let far_away = !self.inner.operations_are_local() && self.inner.max_concurrent_ops() > 1;
        if method == "get_metadata" && far_away && firing.after.is_none() {
            firing.after = Some(Box::pin(crate::rt::task::yield_now()));
        }
        if let Some(watch) = self.trace.watch.get().filter(|_| method != "get_metadata") {
            let (watch, then) = (Arc::clone(watch), firing.after.take());
            firing.after = Some(Box::pin(async move {
                watch.after(index, &call);
                if let Some(then) = then {
                    then.await;
                }
            }));
        }
        firing
    }
}

crate::forward_volume_methods!(impl Volume for ScriptedVolume, inner => every_other_method; traced by trace {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// Out of the trace, as the capability getters are: only a disk image does any I/O for it.
    fn check_before_copying_out<'a>(
        &'a self,
        on_progress: &'a (dyn Fn(SourceCheckProgress) + Sync),
    ) -> Answering<'a, Result<(), VolumeError>> {
        self.inner.check_before_copying_out(on_progress)
    }

    /// A small file's upload: a write onto the temp, then the rename onto its name, which a server
    /// that takes both in one frame does one after the other, so both are traced and an app can die
    /// between them. The engine asks for it only where the double writes a small file in one request.
    fn write_and_land<'a>(
        &'a self,
        temp: &'a AppPath,
        final_path: &'a AppPath,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<LandedWrite, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let written = self
                .write_from_stream(temp, WriteMode::CreateOrReplace, length, stream, on_progress)
                .await?;
            Ok(match self.rename(temp, final_path, false).await {
                Ok(()) => LandedWrite::Landed(written),
                Err(lost) if lost.transport_fault().is_some() => LandedWrite::CutOff(lost),
                Err(refused) => LandedWrite::RenameRefused(refused),
            })
        })
    }
});

#[cfg(test)]
#[path = "scripted_volume_tests.rs"]
mod tests;
