//! The compare session: two opened sides and, for a text compare, their lines, diff, and
//! layout. Its `Viewer` methods are the compare window's whole API; the window's close
//! goes through the viewer's one choke point, `close_session`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::rt::{self, Instant};

use crate::content_kind::looks_binary;
use crate::encoding::{DETECT_HEAD_BYTES, detect_from_head};
use crate::pending_open::PendingOpen;
use crate::session_store::generate_session_id;
use crate::source::{OpenedFile, read_head};
use crate::{Viewer, ViewerError};

use super::bytes::{byte_verdict, differs_mask};
use super::diff::LineKeyOptions;
use super::layout::{Diff, Layout};
use super::line_diff::diff_lines_until;
use super::open::{OpenedSide, open_side};
use super::serve::{MarksCache, Serve};
use super::text::{ReadSide, TextSide, check_size, decode_pair, read_bytes};
use super::{
    COMPARE_BYTES_MAX, CompareAxis, CompareBytePair, CompareChangeTarget, CompareError, CompareFileInfo, CompareKind,
    CompareLayout, CompareLinesChunk, CompareMode, CompareOpenResult, CompareProgress, CompareRowOfLine,
    CompareSegmentsChunk, CompareSide, CompareView, MARKS_BUDGET,
};

/// What the compare window asked to open.
#[derive(Debug, Clone)]
pub struct CompareRequest {
    pub window_label: String,
    pub left_path: AppPathBuf,
    pub left_volume_id: String,
    pub right_path: AppPathBuf,
    pub right_volume_id: String,
    pub mode: CompareMode,
    pub view: CompareView,
}

/// How far an open has got, for a host that reports it while the open runs on another
/// thread. Pulls record on the open's [`PendingOpen`]; the reads, the diff, and the scan
/// record here, and each record counts as activity for a host's stall rule.
pub struct CompareOpenWatch {
    stage: Mutex<Option<CompareProgress>>,
    last_activity: Mutex<Instant>,
}

impl Default for CompareOpenWatch {
    fn default() -> Self {
        Self::new()
    }
}

impl CompareOpenWatch {
    pub fn new() -> Self {
        Self {
            stage: Mutex::new(None),
            last_activity: Mutex::new(rt::now()),
        }
    }

    /// The open's progress now: while a side opens, with the bytes its pull has got.
    pub fn progress(&self, open: &PendingOpen) -> Option<CompareProgress> {
        let stage = (*self.stage.lock_ignore_poison())?;
        Some(match (stage, open.pull_progress()) {
            (CompareProgress::Opening { side, .. }, Some(pull)) => CompareProgress::Opening {
                side,
                bytes_done: pull.bytes_done,
                bytes_total: pull.bytes_total,
            },
            (stage, _) => stage,
        })
    }

    /// How long since the open last showed life: a stage, a read, or a pull's bytes.
    pub fn idle_for(&self, open: &PendingOpen) -> Duration {
        rt::since(*self.last_activity.lock_ignore_poison()).min(open.idle_for())
    }

    pub(crate) fn record(&self, progress: CompareProgress) {
        *self.stage.lock_ignore_poison() = Some(progress);
        *self.last_activity.lock_ignore_poison() = rt::now();
    }
}

/// The open compares, by session id. Lives in the viewer's state beside its sessions.
#[derive(Default)]
pub(crate) struct CompareSessions(Mutex<HashMap<String, Arc<CompareSession>>>);

/// One compare: both sides held open (and their temps alive) until it closes.
pub(crate) struct CompareSession {
    left: OpenedSide,
    right: OpenedSide,
    /// Set on close, so a re-layout still running stops.
    closed: AtomicBool,
    text: Option<TextCompare>,
}

impl CompareSession {
    fn side(&self, side: CompareSide) -> &OpenedFile {
        match side {
            CompareSide::Left => &self.left.opened,
            CompareSide::Right => &self.right.opened,
        }
    }
}

struct TextCompare {
    left: TextSide,
    right: TextSide,
    /// Swapped whole by a view change, so a rows read never waits on a re-layout.
    state: Mutex<Arc<TextState>>,
    /// The ticket of the newest view change to START. Only that change may install its
    /// layout: an older one still computing stops, so a slow re-diff finishing last never
    /// overwrites the newer view the window is showing.
    newest_view: AtomicU64,
}

struct TextState {
    view: CompareView,
    /// The diff with its pairs, kept across a view change that doesn't re-diff.
    diff: Arc<Diff>,
    layout: Layout,
    /// The character marks served so far for this layout's modified blocks.
    marks: Mutex<MarksCache>,
}

impl TextState {
    fn new(view: CompareView, diff: Arc<Diff>, layout: Layout) -> Self {
        Self {
            view,
            diff,
            layout,
            marks: Mutex::new(MarksCache::default()),
        }
    }
}

/// A view change's place in line, taken when it starts (`Viewer::compare_view_ticket`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ViewTicket(u64);

impl TextCompare {
    fn state(&self) -> Arc<TextState> {
        Arc::clone(&self.state.lock_ignore_poison())
    }

    fn take_ticket(&self) -> ViewTicket {
        ViewTicket(self.newest_view.fetch_add(1, Ordering::SeqCst) + 1)
    }

    fn overtaken(&self, ticket: ViewTicket) -> bool {
        self.newest_view.load(Ordering::SeqCst) != ticket.0
    }
}

fn keys_of(view: &CompareView) -> LineKeyOptions {
    LineKeyOptions {
        ignore_whitespace: view.ignore_whitespace,
        ignore_line_endings: view.ignore_line_endings,
    }
}

fn not_found(session_id: &str) -> CompareError {
    CompareError::SessionNotFound {
        session_id: session_id.to_string(),
    }
}

impl Viewer {
    /// Opens a compare for the window `request.window_label`, watched by `open` (a pull
    /// records there and stops once it's abandoned) and reported on `watch`, then links
    /// the window to it, so the window's close frees it like a viewer session. The sides
    /// open one after the other.
    pub fn open_compare_for_window(
        &self,
        request: &CompareRequest,
        open: &PendingOpen,
        watch: &CompareOpenWatch,
    ) -> Result<CompareOpenResult, CompareError> {
        let result = self.open_compare(request, open, watch).map_err(|e| settled(open, e))?;
        let label = &request.window_label;
        match open.deliver(|| self.register_window_session(label, &result.session_id)) {
            Ok(()) => Ok(result),
            Err(abandoned) => {
                let _ = self.close_session(&result.session_id);
                Err(why_abandoned(&abandoned))
            }
        }
    }

    fn open_compare(
        &self,
        request: &CompareRequest,
        open: &PendingOpen,
        watch: &CompareOpenWatch,
    ) -> Result<CompareOpenResult, CompareError> {
        let left = self.open_compare_side(
            CompareSide::Left,
            &request.left_path,
            &request.left_volume_id,
            open,
            watch,
        )?;
        let right = self.open_compare_side(
            CompareSide::Right,
            &request.right_path,
            &request.right_volume_id,
            open,
            watch,
        )?;
        let kind = match request.mode {
            CompareMode::Bytes => CompareKind::Bytes,
            CompareMode::Auto if is_binary(CompareSide::Left, &left.opened)? => CompareKind::Bytes,
            CompareMode::Auto if is_binary(CompareSide::Right, &right.opened)? => CompareKind::Bytes,
            CompareMode::Auto => CompareKind::Text,
        };
        let id = generate_session_id();
        let (session, result) = match kind {
            CompareKind::Text => text_compare(id, left, right, &request.view, open, watch)?,
            CompareKind::Bytes => byte_compare(id, left, right, open, watch)?,
        };
        self.0.compares.insert(&result.session_id, session);
        Ok(result)
    }

    fn open_compare_side(
        &self,
        side: CompareSide,
        path: &AppPath,
        volume_id: &str,
        open: &PendingOpen,
        watch: &CompareOpenWatch,
    ) -> Result<OpenedSide, CompareError> {
        open.clear_pull_progress();
        watch.record(CompareProgress::Opening {
            side,
            bytes_done: 0,
            bytes_total: None,
        });
        open_side(self, path, volume_id, open).map_err(|error| CompareError::Side { side, error })
    }

    /// Up to `count` of `side`'s display rows from `from_row` (fewer past the row or text
    /// budget, none past the end). A byte compare has none.
    pub fn compare_lines(
        &self,
        session_id: &str,
        side: CompareSide,
        from_row: u32,
        count: u32,
    ) -> Result<CompareLinesChunk, CompareError> {
        let session = self.0.compares.get(session_id)?;
        let rows = match &session.text {
            Some(text) => {
                let state = text.state();
                Serve {
                    sides: [&text.left, &text.right],
                    layout: &state.layout,
                    marks: &state.marks,
                    keys: keys_of(&state.view),
                    marks_budget: MARKS_BUDGET,
                }
                .lines(side, from_row, count)
            }
            None => Vec::new(),
        };
        Ok(CompareLinesChunk {
            side,
            first_row: from_row,
            rows,
        })
    }

    /// The segments overlapping rows `[from_row, to_row)` on `axis`, with one either side
    /// (`Layout::segments`). A byte compare has none.
    pub fn compare_segments(
        &self,
        session_id: &str,
        axis: CompareAxis,
        from_row: u32,
        to_row: u32,
    ) -> Result<CompareSegmentsChunk, CompareError> {
        let session = self.0.compares.get(session_id)?;
        let segments = session
            .text
            .as_ref()
            .map(|text| text.state().layout.segments(axis, from_row, to_row))
            .unwrap_or_default();
        Ok(CompareSegmentsChunk { axis, segments })
    }

    /// Lays a text compare out again for `view`, diffing again only when an `ignore_*`
    /// option changed. Stops with `Cancelled` once `cancel` is set, the compare closes, or a
    /// newer view change starts: only the newest change installs its layout, so the window
    /// (which applies only its newest answer) and the session can't disagree.
    /// A byte compare has no layout, so it answers `SessionNotFound`.
    pub fn set_compare_view(
        &self,
        session_id: &str,
        view: CompareView,
        cancel: &AtomicBool,
    ) -> Result<CompareLayout, CompareError> {
        let ticket = self.compare_view_ticket(session_id)?;
        self.set_compare_view_as(session_id, ticket, view, cancel)
    }

    /// Takes the next view change's ticket, making every change already running stale.
    pub(super) fn compare_view_ticket(&self, session_id: &str) -> Result<ViewTicket, CompareError> {
        let session = self.0.compares.get(session_id)?;
        let text = session.text.as_ref().ok_or_else(|| not_found(session_id))?;
        Ok(text.take_ticket())
    }

    /// The view change holding `ticket` (`set_compare_view`, split so a test can interleave two).
    pub(super) fn set_compare_view_as(
        &self,
        session_id: &str,
        ticket: ViewTicket,
        view: CompareView,
        cancel: &AtomicBool,
    ) -> Result<CompareLayout, CompareError> {
        let session = self.0.compares.get(session_id)?;
        let text = session.text.as_ref().ok_or_else(|| not_found(session_id))?;
        let stopped =
            || cancel.load(Ordering::Relaxed) || session.closed.load(Ordering::Relaxed) || text.overtaken(ticket);
        let current = text.state();
        let diff = if keys_of(&current.view) == keys_of(&view) {
            Arc::clone(&current.diff)
        } else {
            let line_diff = diff_lines_until(&text.left, &text.right, keys_of(&view), &stopped)
                .map_err(|_| CompareError::Cancelled)?;
            if stopped() {
                return Err(CompareError::Cancelled);
            }
            Arc::new(Diff::new(&text.left, &text.right, line_diff))
        };
        if stopped() {
            return Err(CompareError::Cancelled);
        }
        let layout = Layout::build(&text.left, &text.right, &diff, &view);
        let summary = layout.summary().clone();
        // Checked again under the lock, so a change overtaken (or past its deadline) while it
        // laid out can't install after the newer one did.
        let mut state = text.state.lock_ignore_poison();
        if stopped() {
            return Err(CompareError::Cancelled);
        }
        *state = Arc::new(TextState::new(view, diff, layout));
        Ok(summary)
    }

    /// At most 64 KiB of `side`'s original bytes from `offset`, through its held handle.
    pub(crate) fn compare_bytes(
        &self,
        session_id: &str,
        side: CompareSide,
        offset: u64,
        count: usize,
    ) -> Result<Vec<u8>, CompareError> {
        let session = self.0.compares.get(session_id)?;
        let opened = session.side(side);
        let available = opened.total_bytes.saturating_sub(offset);
        let mut buf = vec![0u8; (count.min(COMPARE_BYTES_MAX) as u64).min(available) as usize];
        let read = opened
            .source
            .read_at(offset, &mut buf)
            .map_err(|error| CompareError::Side { side, error })?;
        buf.truncate(read);
        Ok(buf)
    }

    /// Both sides' bytes from `offset` (at most 64 KiB each) and the mask of those that
    /// differ (`differs_mask`): one call per scroll step of the binary view.
    pub fn compare_byte_pair(
        &self,
        session_id: &str,
        offset: u64,
        count: usize,
    ) -> Result<CompareBytePair, CompareError> {
        let left = self.compare_bytes(session_id, CompareSide::Left, offset, count)?;
        let right = self.compare_bytes(session_id, CompareSide::Right, offset, count)?;
        let differs = differs_mask(&left, &right);
        Ok(CompareBytePair {
            offset,
            left,
            right,
            differs,
        })
    }

    /// The next change block whose start on `axis` is after `from_row` (or the nearest
    /// before it), `inclusive` also taking one starting at `from_row`; `None` at either end.
    /// A byte compare has none.
    pub fn find_compare_change(
        &self,
        session_id: &str,
        axis: CompareAxis,
        from_row: u32,
        forward: bool,
        inclusive: bool,
    ) -> Result<Option<CompareChangeTarget>, CompareError> {
        let session = self.0.compares.get(session_id)?;
        Ok(session
            .text
            .as_ref()
            .and_then(|text| text.state().layout.find_change(axis, from_row, forward, inclusive)))
    }

    /// The row of `side` showing 1-based `line` in the current layout (the row that starts
    /// it, or the fold row hiding it), so the window keeps its reading position across a
    /// re-layout in one call. `None` past the last line, and for a byte compare.
    pub fn compare_row_of_line(
        &self,
        session_id: &str,
        side: CompareSide,
        line: u32,
    ) -> Result<Option<CompareRowOfLine>, CompareError> {
        let session = self.0.compares.get(session_id)?;
        Ok(session
            .text
            .as_ref()
            .and_then(|text| text.state().layout.row_of_line([&text.left, &text.right], side, line)))
    }

    /// Frees the compare `session_id`, if it is one: a re-layout still running stops, and
    /// the sides' temps go once the last read holding the session lets go.
    pub(crate) fn close_compare(&self, session_id: &str) {
        if let Some(session) = self.0.compares.remove(session_id) {
            session.closed.store(true, Ordering::Relaxed);
        }
    }
}

impl CompareSessions {
    fn insert(&self, session_id: &str, session: CompareSession) {
        self.0
            .lock_ignore_poison()
            .insert(session_id.to_string(), Arc::new(session));
    }

    fn get(&self, session_id: &str) -> Result<Arc<CompareSession>, CompareError> {
        self.0
            .lock_ignore_poison()
            .get(session_id)
            .cloned()
            .ok_or_else(|| not_found(session_id))
    }

    fn remove(&self, session_id: &str) -> Option<Arc<CompareSession>> {
        self.0.lock_ignore_poison().remove(session_id)
    }
}

/// An open that failed after its window gave up on it answers why the window gave up.
fn settled(open: &PendingOpen, error: CompareError) -> CompareError {
    open.abandoned_error()
        .map_or(error, |abandoned| why_abandoned(&abandoned))
}

/// An abandoned open's reason (`PendingOpen::abandoned_error`) in the compare's words.
fn why_abandoned(abandoned: &ViewerError) -> CompareError {
    match abandoned {
        ViewerError::StoppedResponding => CompareError::StoppedResponding,
        _ => CompareError::Cancelled,
    }
}

/// Whether `opened`'s head looks binary (`content_kind::looks_binary`).
fn is_binary(side: CompareSide, opened: &OpenedFile) -> Result<bool, CompareError> {
    let head = read_head(opened.source.as_ref(), opened.total_bytes, DETECT_HEAD_BYTES)
        .map_err(|error| CompareError::Side { side, error })?;
    Ok(looks_binary(&head, detect_from_head(&head)))
}

fn info(opened: &OpenedFile, text: Option<&TextSide>) -> CompareFileInfo {
    CompareFileInfo {
        file_name: opened.file_name.clone(),
        total_bytes: opened.total_bytes,
        encoding: text.map(|text| text.encoding),
    }
}

fn text_compare(
    session_id: String,
    left: OpenedSide,
    right: OpenedSide,
    view: &CompareView,
    open: &PendingOpen,
    watch: &CompareOpenWatch,
) -> Result<(CompareSession, CompareOpenResult), CompareError> {
    // Both caps before either side is read: a refusal shouldn't cost a 50 MiB read first.
    check_size(CompareSide::Left, left.opened.total_bytes)?;
    check_size(CompareSide::Right, right.opened.total_bytes)?;
    // Read in turn, so the window's bar fills for one side and then the other; decoded at once.
    let left_bytes = read_text(CompareSide::Left, &left.opened, open, watch)?;
    let right_bytes = read_text(CompareSide::Right, &right.opened, open, watch)?;
    let (left_text, right_text) = decode_pair(left_bytes, right_bytes)?;
    watch.record(CompareProgress::Diffing);
    let abandoned = || open.abandoned_flag().load(Ordering::Relaxed);
    let line_diff =
        diff_lines_until(&left_text, &right_text, keys_of(view), &abandoned).map_err(|_| CompareError::Cancelled)?;
    let diff = Arc::new(Diff::new(&left_text, &right_text, line_diff));
    if open.abandoned_error().is_some() {
        return Err(CompareError::Cancelled);
    }
    let layout = Layout::build(&left_text, &right_text, &diff, view);
    let result = CompareOpenResult {
        session_id,
        kind: CompareKind::Text,
        left: info(&left.opened, Some(&left_text)),
        right: info(&right.opened, Some(&right_text)),
        layout: Some(layout.summary().clone()),
        bytes: None,
    };
    let session = CompareSession {
        left,
        right,
        closed: AtomicBool::new(false),
        text: Some(TextCompare {
            left: left_text,
            right: right_text,
            state: Mutex::new(Arc::new(TextState::new(view.clone(), diff, layout))),
            newest_view: AtomicU64::new(0),
        }),
    };
    Ok((session, result))
}

fn read_text(
    side: CompareSide,
    opened: &OpenedFile,
    open: &PendingOpen,
    watch: &CompareOpenWatch,
) -> Result<ReadSide, CompareError> {
    let bytes_total = opened.total_bytes;
    watch.record(CompareProgress::Reading {
        side,
        bytes_done: 0,
        bytes_total,
    });
    let bytes = read_bytes(opened, side, &|| open.abandoned_error().is_some(), &mut |bytes_done| {
        watch.record(CompareProgress::Reading {
            side,
            bytes_done,
            bytes_total,
        });
    })?;
    Ok(ReadSide {
        side,
        size: bytes_total,
        bytes,
    })
}

fn byte_compare(
    session_id: String,
    left: OpenedSide,
    right: OpenedSide,
    open: &PendingOpen,
    watch: &CompareOpenWatch,
) -> Result<(CompareSession, CompareOpenResult), CompareError> {
    let sizes = (left.opened.total_bytes, right.opened.total_bytes);
    let bytes_total = sizes.0.min(sizes.1);
    watch.record(CompareProgress::Scanning {
        bytes_done: 0,
        bytes_total,
    });
    let verdict = byte_verdict(
        left.opened.source.as_ref(),
        right.opened.source.as_ref(),
        sizes,
        open.abandoned_flag(),
        &mut |bytes_done| {
            watch.record(CompareProgress::Scanning {
                bytes_done,
                bytes_total,
            })
        },
    )?;
    let result = CompareOpenResult {
        session_id,
        kind: CompareKind::Bytes,
        left: info(&left.opened, None),
        right: info(&right.opened, None),
        layout: None,
        bytes: Some(verdict),
    };
    let session = CompareSession {
        left,
        right,
        closed: AtomicBool::new(false),
        text: None,
    };
    Ok((session, result))
}
