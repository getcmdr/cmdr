//! The stall rule for a pull into the viewer's temp (`materialize.rs`): how long it may
//! go without a byte, and the watch that gives up on it. Shared by the viewer's open
//! (`commands/file_viewer.rs`) and Quick Look's copy-out
//! (`quick_look/platform/macos/mod.rs`), so both stop a quiet pull the same way.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::deadline::StallWatch;

use super::{AbandonReason, PendingOpen, ViewerError, ViewerPullProgress};

/// How long a pull into the preview temp may go without a byte before it answers
/// `StoppedResponding`. A pull has no total limit: the viewer window shows its progress,
/// closing the window stops it, and Quick Look's next cursor move stops its pull.
///
/// Above every backend's own read timeout, so a backend that notices a dead connection
/// answers first with its own error: MTP gives one USB transfer 30 s
/// (`USB_TRANSFER_TIMEOUT_SECS`), WebDAV allows 10 s between body chunks
/// (`REQUEST_BUDGET`). ADB's sync stream and SFTP's read window carry no read timeout of
/// their own (verified in code, 2026-09-10), so for them this is the only guard. The
/// 15 s over MTP's limit leaves room for a phone that answers a window slowly but does
/// answer.
pub(crate) const PULL_STALL_LIMIT: Duration = Duration::from_secs(45);

/// Watches one pulling open for `blocking_typed_result_until_stalled`: hands each change
/// in progress to `emit`, and abandons the open as `StoppedResponding` once it's idle for
/// the stall limit, which stops the pull at its next chunk boundary.
pub(crate) struct PullWatch<F> {
    open: Arc<PendingOpen>,
    emit: F,
    /// What `emit` last heard, so a poll with no new bytes sends nothing.
    last_emitted: Option<ViewerPullProgress>,
}

impl<F: FnMut(ViewerPullProgress)> PullWatch<F> {
    /// A watch over `open`, reporting progress to `emit`.
    pub(crate) fn new(open: Arc<PendingOpen>, emit: F) -> Self {
        Self {
            open,
            emit,
            last_emitted: None,
        }
    }
}

impl<F: FnMut(ViewerPullProgress)> StallWatch<ViewerError> for PullWatch<F> {
    fn idle_for(&self) -> Duration {
        self.open.idle_for()
    }

    fn on_poll(&mut self) {
        if let Some(progress) = self.open.pull_progress().map(ViewerPullProgress::from)
            && self.last_emitted != Some(progress)
        {
            (self.emit)(progress);
            self.last_emitted = Some(progress);
        }
    }

    fn give_up(&mut self) -> Option<ViewerError> {
        // An open already abandoned (its window closed) keeps that first reason.
        if self.open.abandon(AbandonReason::StoppedResponding) {
            self.open.abandoned_error()
        } else {
            None
        }
    }
}
