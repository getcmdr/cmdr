//! A step's interrupt, fired at an exact volume call: the [`Script`] every
//! side's `ScriptedVolume` asks on each call (the shared `CallTrace`'s hook),
//! armed for one step at a time. A call's place in the step is its count since
//! the step was armed, across both sides; the interrupt fires once, at the
//! first call at or past its `k` where it can (a fault on a call that answers a
//! `Result`, a cancel or pause once the step's operation is registered, a
//! session drop on a side under the outage double, a late landing on a write to
//! a volume whose cut-off uploads land late, a name taken at an `exists` that
//! finds nothing). Three kinds go on after they fired, and answer some of the calls that come after. What each kind does:
//! `DETAILS.md` § "Interrupts".

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{EntryKind, InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::types::OperationId;
use futures_util::FutureExt;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use super::program::{Fault, Interrupt, InterruptKind};
use super::scripted_volume::{Call, CallHook, Side};
use crate::Operations;
use crate::transfer::outage_volume_test_support::ForwardingOutageVolume;
use crate::transfer::volume::Firing;

/// How long a pause holds before its resume (or cancel) lands, in virtual
/// time: under the paused clock it lands exactly when everything else waits.
const PAUSE_HOLD: Duration = Duration::from_secs(1);

/// What the script reaches on one side.
pub(crate) struct SideHooks {
    pub(crate) side: Side,
    /// The outage double, when the side's personality draws one.
    pub(crate) outage: Option<Arc<ForwardingOutageVolume>>,
    /// The store, for planting a late partial (another writer's write, so untraced).
    pub(crate) store: Arc<InMemoryVolume>,
}

/// Where and when an interrupt fired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fired {
    /// The call's count within its step.
    pub(crate) at: usize,
    pub(crate) side: Side,
    pub(crate) method: &'static str,
    /// The call's path arguments.
    pub(crate) paths: Vec<AppPathBuf>,
    /// For a late landing, where the partial was planted, once it was. For a name taken, the name. For a closed
    /// folder, that one.
    pub(crate) planted: Option<AppPathBuf>,
}

/// One step's interrupt, armed.
pub(crate) struct Armed {
    interrupt: Interrupt,
    /// The side the step names ([`Step::side`](super::program::Step::side)).
    from: Side,
    /// The step's index, which makes a late partial's bytes unique.
    step: usize,
    /// The trace's length when the step was armed: call `k` is `start + k`.
    start: usize,
    engine: Weak<crate::Inner>,
    sides: Vec<SideHooks>,
    handle: Handle,
    phase: Phase,
    /// How many calls [`InterruptKind::RefuseSome`] has met since it fired.
    since: usize,
    /// The pause's resume (or cancel), stopped when the step is disarmed.
    tasks: Vec<JoinHandle<()>>,
}

impl Armed {
    /// Arms `interrupt` for step `step`, whose calls count from `start`.
    pub(crate) fn new(
        interrupt: Interrupt,
        from: Side,
        step: usize,
        start: usize,
        engine: &Operations,
        sides: Vec<SideHooks>,
    ) -> Self {
        Self {
            interrupt,
            from,
            step,
            start,
            engine: Arc::downgrade(&engine.inner),
            sides,
            handle: Handle::current(),
            phase: Phase::Waiting,
            since: 0,
            tasks: Vec::new(),
        }
    }

    fn hooks(&self, side: Side) -> Option<&SideHooks> {
        self.sides.iter().find(|hooks| hooks.side == side)
    }

    /// The step's operation, once the engine has registered it.
    fn operation(&self) -> Option<(Operations, OperationId)> {
        let engine = Operations {
            inner: self.engine.upgrade()?,
        };
        let id = engine.live_operation_ids().into_iter().next()?;
        Some((engine, id))
    }

    /// What firing at `call` does, or `None` when the interrupt can't fire
    /// there and waits for a later call.
    fn fire(&mut self, at: usize, call: &Call, fallible: bool) -> Option<Action> {
        let mut fired = Fired {
            at,
            side: call.side,
            method: call.method,
            paths: call.paths.clone(),
            planted: None,
        };
        let action = match self.interrupt.kind {
            InterruptKind::None => return None,
            InterruptKind::Fail(fault) if fallible => Action::Fail(fault_error(fault, call)),
            InterruptKind::Fail(_) => return None,
            InterruptKind::RefuseSome if fallible && carries(call) => {
                self.phase = Phase::Refusing(fired);
                return Some(Action::Fail(fault_error(Fault::PermissionDenied, call)));
            }
            InterruptKind::RefuseSome => return None,
            InterruptKind::Cancel | InterruptKind::CancelWithRollback => {
                let (engine, id) = self.operation()?;
                let rollback = self.interrupt.kind == InterruptKind::CancelWithRollback;
                Action::Cancel { engine, id, rollback }
            }
            InterruptKind::PauseThenResume | InterruptKind::PauseThenCancel => {
                let (engine, id) = self.operation()?;
                let then_cancel = self.interrupt.kind == InterruptKind::PauseThenCancel;
                Action::Pause {
                    engine,
                    id,
                    then_cancel,
                }
            }
            InterruptKind::SessionBlip | InterruptKind::SessionGone => {
                let outage = Arc::clone(self.hooks(call.side)?.outage.as_ref()?);
                let blip = self.interrupt.kind == InterruptKind::SessionBlip;
                Action::Session { outage, blip }
            }
            InterruptKind::LateLanding => {
                let lands_late = self.hooks(call.side)?.store.cut_off_write_may_land_late();
                let target = call.paths.first()?;
                if !(lands_late && fallible && call.method == "write_from_stream") {
                    return None;
                }
                self.phase = Phase::Planting {
                    fired,
                    target: target.clone(),
                };
                return Some(Action::Fail(VolumeError::IoError {
                    message: "the upload was cut off".into(),
                    raw_os_error: None,
                }));
            }
            InterruptKind::BadSector if fallible && reads(call) => {
                self.phase = Phase::BadSpot {
                    path: call.paths.first()?.clone(),
                    fired,
                };
                return Some(Action::Fail(unreadable()));
            }
            InterruptKind::DyingDrive if fallible && reads(call) => {
                self.phase = Phase::Dying(fired);
                return Some(Action::Fail(unreadable()));
            }
            InterruptKind::BadSector | InterruptKind::DyingDrive => return None,
            InterruptKind::ClosedFolder => {
                if call.side != self.from {
                    return None;
                }
                let store = Arc::clone(&self.hooks(call.side)?.store);
                let folder = match call.method {
                    "list_directory" | "list_directory_as_source" => call.paths.first()?.clone(),
                    method if method.starts_with("scan_for_copy") => {
                        let mut below = folders_in(&store, &call.paths);
                        let at = usize::from(self.interrupt.k) % below.len().max(1);
                        (at < below.len()).then(|| below.swap_remove(at))?
                    }
                    _ => return None,
                };
                if folder.wire().split('/').any(cmdr_fs::staging::is_cmdr_scratch_name) {
                    return None;
                }
                // The call itself meets it, as every later one does.
                store.set_unreadable_folder(&folder);
                fired.planted = Some(folder);
                self.phase = Phase::Fired(fired);
                return None;
            }
            InterruptKind::LostLanding { performed } => {
                let hooks = self.hooks(call.side)?;
                let outage = Arc::clone(hooks.outage.as_ref()?);
                let [from, to] = &call.paths[..] else { return None };
                if call.method != "rename" {
                    return None;
                }
                if performed {
                    // ❗ Never onto a name that's taken, which the engine may not have asked for.
                    let done = hooks.store.rename(from, to, false).now_or_never();
                    done.expect("the store answers at once").ok()?;
                }
                Action::Session { outage, blip: false }
            }
            InterruptKind::NameTaken => {
                let target = call.paths.first().filter(|_| call.method == "exists")?.clone();
                let store = Arc::clone(&self.hooks(call.side)?.store);
                // The store answers at once, so one poll has it.
                let there = |path| store.exists(path).now_or_never().unwrap_or(true);
                let scratch = target.wire().split('/').any(cmdr_fs::staging::is_cmdr_scratch_name);
                if scratch || there(&target) || !target.parent().is_some_and(there) {
                    return None;
                }
                fired.planted = Some(target.clone());
                let bytes = taken_name_bytes(self.step);
                Action::Plant { store, target, bytes }
            }
        };
        self.phase = Phase::Fired(fired);
        Some(action)
    }

    /// For [`InterruptKind::RefuseSome`], once it fired: every third call that carries an item over.
    fn refuse_another(&mut self, call: &Call, fallible: bool) -> Option<Action> {
        if !(fallible && carries(call)) {
            return None;
        }
        self.since += 1;
        (self.since.is_multiple_of(3)).then(|| Action::Fail(fault_error(Fault::PermissionDenied, call)))
    }

    /// For a bad spot, or a dying drive: every later read it's about.
    fn stays_unreadable(&self, call: &Call, fallible: bool) -> Option<Action> {
        let is_about_it = match &self.phase {
            Phase::BadSpot { path, fired } => call.side == fired.side && call.paths.first() == Some(path),
            Phase::Dying(fired) => call.side == fired.side,
            _ => false,
        };
        (fallible && reads(call) && is_about_it).then(|| Action::Fail(unreadable()))
    }

    /// For a late landing: at the engine's next call on the cut-off write's
    /// target, plant its partial there once that call returns, the way a
    /// server that reads the dropped request late stores what arrived.
    fn plant(&mut self, call: &Call) -> Option<Action> {
        let Phase::Planting { fired, target } = &self.phase else {
            return None;
        };
        if call.side != fired.side || !call.paths.contains(target) {
            return None;
        }
        let store = Arc::clone(&self.hooks(call.side)?.store);
        let target = target.clone();
        let mut fired = fired.clone();
        fired.planted = Some(target.clone());
        self.phase = Phase::Fired(fired);
        let bytes = format!("late{}|a cut-off upload's partial", self.step).into_bytes();
        Some(Action::Plant { store, target, bytes })
    }
}

/// The calls that carry an item over, which [`InterruptKind::RefuseSome`] refuses. ❌ No delete, no
/// barrier, no look, and no listing of an aside that is to go: each failing is another story, which
/// `Fail` tells.
const CARRIES: [&str; 11] = [
    "open_read_stream",
    "open_read_stream_with_hint",
    "open_read_stream_for_copy",
    "write_from_stream",
    "write_and_land",
    "publish_whole",
    "copy_on_server",
    "rename",
    "create_directory",
    "list_directory",
    "list_directory_as_source",
];

/// The calls that open a file to read it.
const READS: [&str; 5] = [
    "open_read_stream",
    "open_read_stream_with_hint",
    "open_read_stream_for_copy",
    "open_random_reader",
    "copy_on_server",
];

fn reads(call: &Call) -> bool {
    READS.contains(&call.method)
}

/// What a drive answers a read of a spot it can't make out.
fn unreadable() -> VolumeError {
    VolumeError::io_of_class("the drive can't read it", cmdr_fs::os_error::OsErrorClass::Io)
}

/// Every folder at or under `roots`, in the order of its path.
fn folders_in(store: &InMemoryVolume, roots: &[AppPathBuf]) -> Vec<AppPathBuf> {
    let mut found = Vec::new();
    let mut to_look_at = roots.to_vec();
    while let Some(path) = to_look_at.pop() {
        // One poll has the store's answer, and a file or a link lists nothing.
        let is_folder = matches!(store.entry_kind(&path).now_or_never(), Some(Ok(EntryKind::Directory)));
        if !is_folder {
            continue;
        }
        if let Some(Ok(entries)) = store.list_directory(&path, None).now_or_never() {
            to_look_at.extend(
                entries
                    .iter()
                    .filter(|entry| entry.is_directory)
                    .map(|entry| entry.path.clone()),
            );
        }
        found.push(path);
    }
    found.sort_by_key(|path| path.wire().into_owned());
    found
}

fn carries(call: &Call) -> bool {
    let is_aside = |path: &AppPathBuf| path.wire().contains(cmdr_fs::staging::STAGING_ASIDE_MARKER);
    CARRIES.contains(&call.method) && !(call.method == "list_directory" && call.paths.iter().any(is_aside))
}

/// What somebody else's file at a taken name holds in step `step`: bytes nothing else has.
pub(crate) fn taken_name_bytes(step: usize) -> Vec<u8> {
    format!("taken{step}|somebody else's file").into_bytes()
}

/// Where an armed interrupt is.
enum Phase {
    /// Not fired yet.
    Waiting,
    /// A late landing's write failed; its partial lands at the next call on `target`.
    Planting { fired: Fired, target: AppPathBuf },
    /// Fired, and refusing some of what comes after.
    Refusing(Fired),
    /// Fired, and the file at `path` can't be read any more.
    BadSpot { fired: Fired, path: AppPathBuf },
    /// Fired, and nothing on that side can be read any more.
    Dying(Fired),
    /// Done.
    Fired(Fired),
}

/// What a firing does, outside the script's lock.
enum Action {
    Fail(VolumeError),
    Cancel {
        engine: Operations,
        id: OperationId,
        rollback: bool,
    },
    Pause {
        engine: Operations,
        id: OperationId,
        then_cancel: bool,
    },
    Session {
        outage: Arc<ForwardingOutageVolume>,
        blip: bool,
    },
    Plant {
        store: Arc<InMemoryVolume>,
        target: AppPathBuf,
        bytes: Vec<u8>,
    },
}

impl Fired {
    /// The paths a delete the interrupt fired on didn't take: a fault answered
    /// it, or it met the dropped session. The volume turned that delete down,
    /// as a share that refuses deletes does, so Cmdr's scratch there may stay
    /// (clause 8's refused-delete leniency).
    ///
    /// A cross-type Overwrite's folder aside comes down through the tree sweep
    /// (`cleanup.rs::remove_tree`), which asks `entry_kind` and lists before
    /// any delete, so one of those failing at an aside is that removal turned
    /// down too: the aside keeps its record for the share's next sweep, as a
    /// refused delete's does. So is a zip edit's last look at what its swap set
    /// aside (`staged_write_landing_aside.rs::whats_aside`), which comes right
    /// before that delete: `fresh_metadata` where a stat lists the parent, and
    /// `get_metadata` everywhere else, as the trait has it. Only at an aside (`.cmdr-temp-`): nothing else
    /// probes one that way, so a probe failing at a landing's temp still owes
    /// its report.
    pub(crate) fn refused_deletes(&self, interrupt: InterruptKind) -> &[AppPathBuf] {
        let deletes = matches!(
            self.method,
            "delete" | "delete_with_cancel" | "delete_directory" | "delete_files"
        );
        let look_before_a_delete = matches!(
            self.method,
            "entry_kind" | "list_directory" | "fresh_metadata" | "get_metadata"
        ) && self.paths.iter().all(|path| {
            path.wire()
                .split('/')
                .any(|name| name.contains(cmdr_fs::staging::STAGING_ASIDE_MARKER))
        });
        let refused = matches!(
            interrupt,
            InterruptKind::Fail(_) | InterruptKind::SessionBlip | InterruptKind::SessionGone
        );
        if (deletes || look_before_a_delete) && refused {
            &self.paths
        } else {
            &[]
        }
    }

    /// The paths of a stat that the interrupt answered with an error. A move whose last look at an
    /// original fails that way can't tell whether it changed, so it keeps it (clause 4's
    /// refused-look leniency). A dropped session is none: the look is waited for, then asked again.
    pub(crate) fn refused_looks(&self, interrupt: InterruptKind) -> &[AppPathBuf] {
        if self.method == "get_metadata" && matches!(interrupt, InterruptKind::Fail(_)) {
            &self.paths
        } else {
            &[]
        }
    }

    /// The names the engine asked about while the session this dropped was away, of `calls`, the
    /// whole run's: from the drop to the first reconnect. Nobody can say then whether a replacement
    /// is at such a name, so what was set aside from it keeps its record for the share's return
    /// (`displaced_ledger.rs::settle_after_landing`).
    pub(crate) fn names_out_of_reach<'a>(
        &self,
        interrupt: InterruptKind,
        calls: &'a [Call],
    ) -> impl Iterator<Item = &'a AppPathBuf> {
        let dropped = matches!(interrupt, InterruptKind::SessionBlip | InterruptKind::SessionGone);
        let from = if dropped { self.at } else { calls.len() };
        let side = self.side;
        calls[from..]
            .iter()
            .filter(move |call| call.side == side)
            .take_while(|call| call.method != "attempt_reconnect")
            .filter(|call| matches!(call.method, "presence" | "entry_kind"))
            .flat_map(|call| &call.paths)
    }
}

/// The error a failed call answers with.
fn fault_error(fault: Fault, call: &Call) -> VolumeError {
    match fault {
        Fault::Io => VolumeError::IoError {
            message: "the volume answered with an I/O error".into(),
            raw_os_error: None,
        },
        Fault::PermissionDenied => VolumeError::PermissionDenied {
            path: call
                .paths
                .first()
                .map_or_else(|| "/".to_owned(), |path| path.wire().into_owned()),
            raw_os_error: None,
        },
        Fault::StorageFull => VolumeError::StorageFull {
            message: "the volume is full".into(),
        },
        Fault::DeviceDisconnected => VolumeError::DeviceDisconnected("the device went away".into()),
    }
}

/// The interrupt both sides' wrappers ask on every call: armed for one step at
/// a time by `run.rs`, idle between steps.
// DEFAULT-OK: an unarmed script fires nothing, which is the truth between steps.
#[derive(Default)]
pub(crate) struct Script {
    armed: Mutex<Option<Armed>>,
}

impl std::fmt::Debug for Script {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let interrupt = self.armed.lock_ignore_poison().as_ref().map(|armed| armed.interrupt);
        f.debug_struct("Script").field("armed", &interrupt).finish()
    }
}

impl Script {
    /// Arms one step's interrupt.
    pub(crate) fn arm(&self, armed: Armed) {
        *self.armed.lock_ignore_poison() = Some(armed);
    }

    /// Ends the step: stops the pause's pending task and answers where the
    /// interrupt fired (`None`: it never did).
    pub(crate) fn disarm(&self) -> Option<Fired> {
        let armed = self.armed.lock_ignore_poison().take()?;
        for task in &armed.tasks {
            task.abort();
        }
        for hooks in &armed.sides {
            hooks.store.clear_unreadable_folders();
        }
        match armed.phase {
            Phase::Waiting => None,
            Phase::Planting { fired, .. }
            | Phase::BadSpot { fired, .. }
            | Phase::Refusing(fired)
            | Phase::Dying(fired)
            | Phase::Fired(fired) => Some(fired),
        }
    }

    /// The pause's other half: after [`PAUSE_HOLD`], resume `id` (or cancel
    /// it, keeping what it copied).
    fn hold_then_release(&self, engine: &Operations, id: OperationId, then_cancel: bool) {
        let mut guard = self.armed.lock_ignore_poison();
        let Some(armed) = guard.as_mut() else { return };
        // A blocking thread parked on the gate holds the paused clock still, so
        // its park releases the pause too: the op reached the gate, and no
        // virtual second can pass until something opens it.
        let parks = engine.registry().get(&id).map(|state| state.pause_gate.sync_parks());
        let engine = Arc::downgrade(&engine.inner);
        let task = armed.handle.spawn(async move {
            let parked = async move {
                match parks {
                    Some(mut parks) => {
                        let _ = parks.changed().await;
                    }
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                () = crate::rt::time::sleep(PAUSE_HOLD) => {}
                () = parked => {}
            }
            let Some(inner) = engine.upgrade() else { return };
            let engine = Operations { inner };
            if then_cancel {
                engine.cancel_write_operation(&id, false);
            } else {
                crate::testing::resume_write_operation(&engine, &id);
            }
        });
        armed.tasks.push(task);
    }
}

impl CallHook for Script {
    /// Fires the interrupt if this is its call.
    fn on_call(&self, index: usize, call: &Call, fallible: bool) -> Firing {
        let action = {
            let mut guard = self.armed.lock_ignore_poison();
            let Some(armed) = guard.as_mut() else {
                return Firing::default();
            };
            let at = index.saturating_sub(armed.start);
            match armed.phase {
                Phase::Waiting if at >= usize::from(armed.interrupt.k) => armed.fire(at, call, fallible),
                Phase::Planting { .. } => armed.plant(call),
                Phase::Refusing(_) => armed.refuse_another(call, fallible),
                Phase::BadSpot { .. } | Phase::Dying(_) => armed.stays_unreadable(call, fallible),
                Phase::Waiting | Phase::Fired(_) => None,
            }
        };
        match action {
            None => Firing::default(),
            Some(Action::Fail(error)) => Firing {
                fail: Some(error),
                after: None,
            },
            Some(Action::Cancel { engine, id, rollback }) => {
                engine.cancel_write_operation(&id, rollback);
                Firing::default()
            }
            Some(Action::Pause {
                engine,
                id,
                then_cancel,
            }) => {
                crate::testing::pause_write_operation(&engine, &id);
                self.hold_then_release(&engine, id, then_cancel);
                Firing::default()
            }
            Some(Action::Session { outage, blip }) => {
                outage.go_away();
                if blip {
                    outage.become_reachable();
                }
                Firing::default()
            }
            Some(Action::Plant { store, target, bytes }) => Firing {
                fail: None,
                after: Some(Box::pin(async move {
                    if !store.exists(&target).await {
                        store
                            .import_file_at(&target, bytes, None)
                            .await
                            .expect("a planted file lands in its folder");
                    }
                })),
            },
        }
    }
}

#[cfg(test)]
#[path = "interrupt_tests.rs"]
mod tests;
