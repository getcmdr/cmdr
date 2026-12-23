//! What a person reads while a reversal waits for something in use, as a cell sees it.

use cmdr_fs::ignore_poison::IgnorePoison;

use super::event_sinks::CollectorEventSink;
use super::host::{OperationEventSink, SinkDecorator};
use super::types::{TransferWaitReason, WriteProgressEvent};

/// What `event` says the reversal waits for: a name, a count, or `None` for no such line.
pub(crate) fn wait_line(event: &WriteProgressEvent) -> Option<String> {
    let activity = event.activity.as_ref()?;
    let in_use = activity.items_in_use.as_ref()?;
    assert_eq!(activity.waiting_on, TransferWaitReason::InUse);
    Some(in_use.name.clone().unwrap_or_else(|| in_use.count.to_string()))
}

/// The lines `frames` put up, one after the other, `-` standing for a line that went.
pub(crate) fn wait_lines(frames: &[WriteProgressEvent]) -> Vec<String> {
    let mut lines: Vec<Option<String>> = vec![None];
    for line in frames.iter().map(wait_line) {
        if lines.last() != Some(&line) {
            lines.push(line);
        }
    }
    lines.remove(0);
    lines.into_iter().map(|line| line.unwrap_or("-".into())).collect()
}

/// A sink that keeps every frame, and runs `on_line` whenever one puts a line up.
pub(crate) struct WaitWatcher<F> {
    inner: CollectorEventSink,
    on_line: F,
}

impl<F: Fn() + Send + Sync> WaitWatcher<F> {
    pub(crate) fn new(on_line: F) -> Self {
        Self {
            inner: CollectorEventSink::new(),
            on_line,
        }
    }

    pub(crate) fn lines(&self) -> Vec<String> {
        wait_lines(&self.inner.progress.lock_ignore_poison())
    }
}

impl<F: Fn() + Send + Sync> SinkDecorator for WaitWatcher<F> {
    fn inner(&self) -> &dyn OperationEventSink {
        &self.inner
    }

    fn emit_progress(&self, event: WriteProgressEvent) {
        let says_it_waits = wait_line(&event).is_some();
        self.inner.emit_progress(event);
        if says_it_waits {
            (self.on_line)();
        }
    }
}
