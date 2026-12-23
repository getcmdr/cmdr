//! What goes along while a replacement's old entry moves file by file, on a store that renames no
//! folder (`carry.rs`): each file is held to the review again, and the person sees it move. Such a
//! move takes a server-side copy and a delete per file, so a big folder takes minutes, and after a
//! Cancel nothing else would say that Cmdr is still at it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;

use super::super::super::super::carry::Along;
use super::super::super::super::event_sinks::OperationEventSink;
use super::super::super::super::state::WriteOperationState;
use super::super::super::super::target_binding::TargetExpectation;
use super::super::super::super::transfer::volume::label_of;
use super::super::super::super::types::WriteProgressEvent;

/// Reports each file that moved, at the run's own pace.
pub(super) struct Shown {
    state: Arc<WriteOperationState>,
    events: Arc<dyn OperationEventSink>,
    /// The frame every report starts from.
    frame: WriteProgressEvent,
    /// Whether the frame counts these files. Not on the way aside: the run's own steps are what's
    /// counted then, and moving the old entry finishes none of them.
    counts: bool,
    moved: AtomicUsize,
    last: Mutex<Option<cmdr_fs::rt::Instant>>,
}

impl Shown {
    /// Files on their way aside, named under the run's own `frame`.
    pub(super) fn going_aside(
        state: &Arc<WriteOperationState>,
        events: &Arc<dyn OperationEventSink>,
        frame: WriteProgressEvent,
    ) -> Self {
        Self {
            state: Arc::clone(state),
            events: Arc::clone(events),
            frame,
            counts: false,
            moved: AtomicUsize::new(0),
            last: Mutex::new(None),
        }
    }

    /// Files on their way back, counted by `frame`, which goes out right away: the person may have
    /// just pressed Cancel.
    pub(super) fn coming_back(
        state: &Arc<WriteOperationState>,
        events: &Arc<dyn OperationEventSink>,
        frame: WriteProgressEvent,
    ) -> Self {
        let shown = Self {
            counts: true,
            ..Self::going_aside(state, events, frame)
        };
        shown.report(None);
        shown
    }

    /// How many files moved.
    pub(super) fn moved_so_far(&self) -> usize {
        self.moved.load(Ordering::Relaxed)
    }

    fn report(&self, file: Option<&AppPath>) {
        let mut event = self.frame.clone();
        event.current_file = file.and_then(label_of);
        if self.counts {
            event.files_done = self.moved_so_far();
        }
        self.state.scope().status().update(
            &event.operation_id,
            event.phase,
            event.current_file.clone(),
            event.files_done,
            event.files_total,
            event.bytes_done,
            event.bytes_total,
        );
        self.state.emit_progress_via_sink(&*self.events, event);
    }
}

impl Along for Shown {
    fn moved(&self, file: &AppPath) {
        self.moved.fetch_add(1, Ordering::Relaxed);
        {
            let mut last = self.last.lock_ignore_poison();
            if last.is_some_and(|last| crate::rt::since(last) < self.state.progress_interval) {
                return;
            }
            *last = Some(crate::rt::now());
        }
        self.report(Some(file));
    }
}

/// The old entry on its way aside. Each file is held to the review again as its turn comes: once
/// it's aside, its new date says nothing (`run_replacement.rs::still_reviewed`).
pub(super) struct GoingAside<'a> {
    pub(super) state: &'a WriteOperationState,
    pub(super) reviewed: HashMap<&'a AppPath, &'a TargetExpectation>,
    pub(super) shown: Shown,
}

impl Along for GoingAside<'_> {
    fn stops(&self) -> bool {
        self.state.work_stopped()
    }

    fn takes(&self, file: &FileEntry) -> bool {
        let live = TargetExpectation::of_entry(file);
        self.reviewed
            .get(file.path.as_app_path())
            .is_some_and(|reviewed| reviewed.is_met_by(&live))
    }

    fn moved(&self, file: &AppPath) {
        self.shown.moved(file);
    }
}
