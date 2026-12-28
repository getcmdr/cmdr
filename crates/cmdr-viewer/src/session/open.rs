//! Opening a session: which kind of file it is, which backend serves it, and the line index built behind it.

use super::super::byte_seek::ByteSeekBackend;
use super::super::content_kind::ViewerContentKind;
use super::super::encoding::{DETECT_HEAD_BYTES, FileEncoding, detect_from_head};
use super::super::full_load::FullLoadBackend;
use super::super::host::pulls::PreviewTemp;
use super::super::line_index::LineIndexBackend;
use super::super::origin::{SourceOrigin, open_for_viewer, open_local_for_viewer, open_ranged_for_media};
use super::super::pending_open::PendingOpen;
use super::super::row_text::RowText;
use super::super::session_store::{
    BackendType, ViewerOpenResult, ViewerSession, ViewerSessionInit, generate_session_id,
};
use super::super::source::read_head;
use super::super::{
    FULL_LOAD_THRESHOLD, FileViewerBackend, SeekTarget, Viewer, ViewerError, markdown_session, media_session, worker,
};
use super::BACKGROUND_SCANS;
use super::watcher_thread::grown_to_pending;
#[cfg(test)]
use super::{UpgradeExitGuard, test_gate};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::volume::VolumeId;
use log::debug;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Number of initial lines to return on open.
const INITIAL_LINE_COUNT: usize = 200;

/// Maximum time to spend building the line index before giving up.
/// If indexing takes longer, the session stays in ByteSeek (streaming) mode.
/// This prevents hammering slow disks or network drives.
const INDEXING_TIMEOUT_SECS: u64 = 5;

/// The biggest file read through its volume (a share, over smb2) that still gets the
/// background line index. Past it the scan can't finish inside
/// [`INDEXING_TIMEOUT_SECS`] on an ordinary link (32 MiB is about 0.3 s at 1 Gbit/s and
/// 2.7 s at 100 Mbit/s), so it would only compete with the viewport's own reads for
/// the link and the block cache before being cancelled.
const VOLUME_INDEX_MAX_BYTES: u64 = 32 * 1024 * 1024;

impl Viewer {
    /// Opens a viewer session for the given file path.
    ///
    /// Classifies the file by magic bytes first: an `Image` / `Pdf` on a local volume
    /// opens as a media session (no text backend; the bytes are served via the
    /// `cmdr-media://` scheme), everything else as a text session that picks a backend by
    /// file size:
    /// - Under 1 MB: FullLoad (instant, full random access)
    /// - Over 1 MB: ByteSeek first (instant open), then upgrades to LineIndex in background
    pub fn open_session(&self, path: &AppPath, volume_id: &VolumeId) -> Result<ViewerOpenResult, ViewerError> {
        self.open_session_inner(
            path,
            volume_id,
            /*force_text=*/ false,
            RowText::Raw,
            &PendingOpen::new(),
            None,
        )
    }

    /// Opens a fresh, full text session regardless of content kind. Backs the "View as
    /// text" override: a media session isn't upgraded in place; the FE swaps to the
    /// session this returns. Reuses the text path verbatim.
    pub fn open_session_as_text(&self, path: &AppPath, volume_id: &VolumeId) -> Result<ViewerOpenResult, ViewerError> {
        self.open_session_inner(
            path,
            volume_id,
            /*force_text=*/ true,
            RowText::Raw,
            &PendingOpen::new(),
            None,
        )
    }

    /// Opens a session for the viewer window `window_label`, watched by `open`, and
    /// links the window to it (so the window-destroyed handler frees it). `force_text`
    /// is the "View as text" override; `rows` is how the session shows its rows (the debug
    /// log's view hides log markers, `log_view.rs`).
    ///
    /// A pull the open needs records its progress on `open` and stops once `open` is
    /// abandoned (the window closed, or it stopped responding). An open abandoned after
    /// its session was built closes that session and answers the abandon's error, so a
    /// closed window never leaves a session behind. See `file_viewer::pending_open`.
    ///
    /// A view switch reopens the same file for the same window, so when the window's
    /// current session already holds a temp copy of it, the new session shares that copy
    /// and pulls nothing. See `reusable_temp`.
    pub fn open_for_window(
        &self,
        path: &AppPath,
        volume_id: &VolumeId,
        window_label: &str,
        force_text: bool,
        rows: RowText,
        open: &PendingOpen,
    ) -> Result<ViewerOpenResult, ViewerError> {
        let reuse = self.reusable_temp(window_label, path, volume_id);
        let result = self.open_session_inner(path, volume_id, force_text, rows, open, reuse)?;
        match open.deliver(|| self.register_window_session(window_label, &result.session_id)) {
            Ok(()) => Ok(result),
            Err(abandoned) => {
                let _ = self.close_session(&result.session_id);
                Err(abandoned)
            }
        }
    }

    /// The temp copy of `path` on `volume_id` that `window_label`'s current session holds,
    /// if it holds one. Scoped to the window on purpose: any other open asks the host's
    /// `pulls`, which may hand back a copy it kept (the app's kept copies) or pull afresh.
    fn reusable_temp(&self, window_label: &str, path: &AppPath, volume_id: &VolumeId) -> Option<Arc<PreviewTemp>> {
        if window_label.is_empty() {
            return None;
        }
        let session_id = self.windows().get(window_label).cloned()?;
        self.sessions()
            .get(&session_id)?
            .temp
            .as_ref()
            .filter(|temp| temp.is_copy_of(path, volume_id))
            .cloned()
    }

    fn open_session_inner(
        &self,
        path: &AppPath,
        volume_id: &VolumeId,
        force_text: bool,
        rows: RowText,
        open: &PendingOpen,
        reuse: Option<Arc<PreviewTemp>>,
    ) -> Result<ViewerOpenResult, ViewerError> {
        // Wrapped rather than emitted inline: the body has a media early return and a
        // dozen `?`s, so an in-body emit would count a biased subset of opens. The
        // archive question is answered here from the pure path split (the same one
        // `rename_managed` uses) — the core's own answer needs the extraction to have
        // happened, which is exactly what the failure cases skip. It stays ARCHIVE-only
        // rather than "routed": `from_archive` is a shipped analytics dimension about
        // previewing inside a zip, and a portal open is honestly `false` for it.
        let from_archive =
            cmdr_fs::archive_format::archive_boundary_candidate_at(path).is_some_and(|(_, inner)| !inner.is_empty());
        let result = self.open_session_core(path, volume_id, force_text, rows, open, reuse);
        if !open.is_uncounted() {
            self.host().analytics.viewer_opened(&result, from_archive, force_text);
        }
        result
    }

    fn open_session_core(
        &self,
        requested: &AppPath,
        volume_id: &VolumeId,
        force_text: bool,
        rows: RowText,
        open: &PendingOpen,
        reuse: Option<Arc<PreviewTemp>>,
    ) -> Result<ViewerOpenResult, ViewerError> {
        let rows = self.row_view(rows);

        // A path a ROUTE serves (`/…/foo.zip/inner`, `/…/.git/branches/main/src/lib.rs`)
        // or a path on a volume the OS can't open (`adb://<serial>/sdcard/…`) has no
        // `std::fs` file, so the viewer can't touch it directly. Stream the file out to a
        // bounded temp and open THAT; any other path returns `None` and flows through
        // unchanged. Both are pulled through `volume_id`'s volume, not a hardcoded
        // `"root"`. A view switch hands in the copy its window already holds (`reuse`), so
        // it pulls nothing. The temp goes when the last session holding it closes, or right
        // here if this open fails. See `materialize`.
        //
        // Before both: a volume that holds a file open for positioned reads (SMB, through
        // smb2) serves it directly, mount or no mount, with no temp and no size cap. See
        // `volume_source`.
        let on_volume = match reuse {
            Some(_) => None,
            None => open_for_viewer(self.host(), self.runtime(), requested, volume_id)?,
        };

        // A volume with no held reader and no OS path may still read by position. Sniff
        // through that before pulling anything: a picture or PDF then renders from the
        // volume with no temp and no pull's size cap. Everything else drops this open and
        // goes on to the temp below.
        if !force_text
            && reuse.is_none()
            && on_volume.is_none()
            && let Some(found) = open_ranged_for_media(self.host(), self.runtime(), requested, volume_id)?
            && let Some(result) = media_session::try_open_media(
                self,
                media_session::MediaOpen {
                    requested,
                    origin: &found.origin,
                    opened: &found.opened,
                    temp: None,
                },
            )
        {
            return result;
        }

        let temp = match (reuse, &on_volume) {
            (Some(temp), _) => Some(temp),
            (None, Some(_)) => None,
            (None, None) => self
                .host()
                .pulls
                .pull_for_viewer(requested, volume_id, open)?
                .map(Arc::new),
        };
        // Stat and open ONCE: every backend this session builds reads through this handle.
        // A temp is a snapshot of a file the OS can't watch, and a volume-read file is
        // watchable only while its mount is there, so those decide the watcher too.
        let (origin, opened, watchable) = match on_volume {
            Some(found) => (found.origin, found.opened, found.os_visible),
            None => {
                let (origin, opened) = open_local_for_viewer(
                    self.host(),
                    requested,
                    temp.as_deref().map(|temp| temp.temp_file.as_path()),
                )?;
                (origin, opened, temp.is_none())
            }
        };
        let file_size = opened.total_bytes;
        let on_a_volume = !matches!(origin, SourceOrigin::Local(_));
        // The native file a watcher follows: the local file this session opened, or, for a
        // file read through its volume, its own path while a mount shows it to the OS.
        let watch_path = if watchable {
            match &origin {
                SourceOrigin::Local(path) => Some(path.clone()),
                SourceOrigin::Volume { .. } => requested.native_if_any(),
            }
        } else {
            None
        };

        // A Markdown file renders. Unlike media it needs no local path to serve, so it renders
        // from a share or a pulled temp too: the render reads through this session's handle.
        // See `markdown_session.rs`.
        if !force_text && markdown_session::is_markdown(requested, &opened) {
            return Ok(markdown_session::open_markdown_session(
                self,
                markdown_session::MarkdownOpen {
                    requested: requested.to_owned(),
                    volume_id: volume_id.clone(),
                    origin,
                    opened,
                    temp,
                },
            ));
        }

        // Classify by magic bytes (unless the caller forced text, e.g. "View as text"),
        // through the handle just opened, wherever it reads from. A media kind (Image/Pdf)
        // opens a no-op session that serves bytes via `cmdr-media://`; the whole media-open
        // path lives in `media_session.rs`. An extracted image/PDF holds the same shared
        // `temp`, so its temp lives as long as the session. `try_open_media` returns `None`
        // (falls through to text) for non-media kinds.
        if !force_text
            && let Some(result) = media_session::try_open_media(
                self,
                media_session::MediaOpen {
                    requested,
                    origin: &origin,
                    opened: &opened,
                    temp: temp.clone(),
                },
            )
        {
            return result;
        }

        // Auto-detect encoding at open time. Used as the initial encoding for every backend.
        let detected_encoding = read_head(opened.source.as_ref(), opened.total_bytes, DETECT_HEAD_BYTES)
            .map(|head| detect_from_head(&head))
            .unwrap_or(FileEncoding::Utf8);

        let (backend_box, backend_type, upgrading): (Box<dyn FileViewerBackend>, BackendType, Option<Arc<AtomicBool>>) =
            if file_size <= FULL_LOAD_THRESHOLD {
                let b = FullLoadBackend::open_source(&opened, detected_encoding)?;
                (Box::new(b), BackendType::FullLoad, None)
            } else {
                // Start with ByteSeek (instant), then upgrade to LineIndex in background,
                // unless the file is on a volume and too big for the scan to finish.
                let b = ByteSeekBackend::open_source(&opened, detected_encoding)?;
                let index = BACKGROUND_SCANS && (!on_a_volume || file_size <= VOLUME_INDEX_MAX_BYTES);
                let upgrading = index.then(|| Arc::new(AtomicBool::new(false)));
                (Box::new(b), BackendType::ByteSeek, upgrading)
            };

        // Get initial lines
        // Never cancelled: the open's own deadline handling closes a late session whole.
        let mut initial_lines =
            backend_box.get_lines(&SeekTarget::Row(0), INITIAL_LINE_COUNT, &AtomicBool::new(false))?;
        rows.apply(&mut initial_lines);
        let capabilities = backend_box.capabilities();
        let total_bytes = backend_box.total_bytes();
        let total_lines = backend_box.total_lines();
        // The backend counts rows itself now, exactly or by its own bytes-per-row sample,
        // so there is nothing left to estimate here from the first chunk's string lengths.
        let estimated_total_rows = backend_box.total_rows().rows();
        let file_name = backend_box.file_name().to_string();

        let session_id = generate_session_id();
        // A file read through its volume that changes under the reader reloads, like
        // one the watcher sees replaced.
        origin.on_replaced(self.reload_on_replacement(&session_id));
        let upgrade_cancel = upgrading.clone();
        let is_indexing = upgrade_cancel.is_some();

        let watcher_stop = Arc::new(AtomicBool::new(false));
        let watcher_stop_for_thread = watcher_stop.clone();

        let session = ViewerSession::new(ViewerSessionInit {
            backend: backend_box,
            backend_type: backend_type.clone(),
            upgrading: upgrade_cancel.clone(),
            encoding: detected_encoding,
            detected_encoding,
            watcher_stop,
            origin,
            file: Some(opened.clone()),
            media_token: None,
            temp,
            markdown: None,
            rows,
        });

        let result = ViewerOpenResult {
            session_id: session_id.clone(),
            file_name,
            total_bytes,
            total_lines,
            estimated_total_rows,
            backend_type,
            capabilities,
            initial_lines,
            is_indexing,
            encoding: detected_encoding,
            kind: ViewerContentKind::Text,
            media_token: None,
            media_dimensions: None,
            media_from_volume: false,
        };

        self.sessions().insert(session_id.clone(), session);

        // Attach the filesystem watcher off the critical path. The FSEvents
        // subscribe is a blocking, `fseventsd`-bound call (~100ms idle, seconds
        // under load), so doing it inline would make every viewer open pay that
        // latency and risk the 2s `viewer_open` timeout on a busy system. The
        // manager thread does the subscribe itself, then a catch-up re-stat closes
        // the open→subscribe window for any append that landed before the watcher
        // went live. See `spawn_watcher_manager`.
        //
        // Tests can opt out via `CMDR_VIEWER_DISABLE_WATCHER=1`. A materialized temp is a
        // snapshot of a file the OS can't watch, so it gets no watcher (nothing to tail).
        if let Some(watch_path) = watch_path
            && std::env::var("CMDR_VIEWER_DISABLE_WATCHER").is_err()
        {
            self.spawn_watcher_manager(session_id.clone(), watch_path, watcher_stop_for_thread);
        }

        // If we're using ByteSeek, start background upgrade to LineIndex with timeout
        if let Some(cancel_flag) = upgrade_cancel {
            let session_id_clone = session_id.clone();
            let opened_for_indexer = opened;
            let cancel_for_indexer = cancel_flag;

            // Spawn timeout thread that cancels indexing after INDEXING_TIMEOUT_SECS
            let session_id_for_timeout = session_id.clone();
            let viewer = self.clone();
            worker::after(Duration::from_secs(INDEXING_TIMEOUT_SECS), move || {
                viewer.give_up_on_index(&session_id_for_timeout);
            });

            // Spawn indexing thread.
            // The upgrade follows the drain-and-swap-under-lock protocol from
            // `file_viewer/CLAUDE.md` § "Drain-and-swap protocol": after scanning, we
            // acquire `pending_grew` lock and (a) optionally extend the new LineIndex to
            // the latest tail-mode EOF, (b) `ArcSwap::store` the new backend, (c) clear
            // `upgrading`, all inside one critical section. This makes the swap atomic
            // from the watcher's point of view; any append that arrives during the
            // window is queued in `pending_grew` and consumed by the swap.
            let encoding_for_upgrade = detected_encoding;
            let viewer = self.clone();
            worker::spawn(move || {
                #[cfg(test)]
                let _exit_guard = UpgradeExitGuard;
                match LineIndexBackend::open_source(&opened_for_indexer, encoding_for_upgrade, &cancel_for_indexer) {
                    Ok(new_backend) => {
                        // Test-only gate: park with the scan finished but the swap
                        // not yet done, the exact window a watcher `Grew` has to
                        // survive. Holds no lock. No-op unless a test armed it.
                        #[cfg(test)]
                        test_gate::UPGRADE_PRE_DRAIN.wait_if_armed();
                        let sessions = viewer.sessions();
                        // Checked under the lock: whatever calls this scan off (a reload,
                        // an encoding switch) installs its own backend under it.
                        if let Some(session) = sessions.get(&session_id_clone)
                            && !cancel_for_indexer.load(Ordering::Relaxed)
                        {
                            debug!(
                                target: "cmdr_viewer::session",
                                "Indexing completed for session {}, upgrading to LineIndex",
                                session_id_clone
                            );
                            // Drain-and-swap critical section.
                            let mut pending_lock = session.pending_grew.lock_ignore_poison();
                            let pending = pending_lock.take();
                            let final_backend = grown_to_pending(new_backend, pending, &cancel_for_indexer);
                            session.backend.store(Arc::new(final_backend));
                            *session.backend_type.lock_ignore_poison() = BackendType::LineIndex;
                            *session.upgrading.lock_ignore_poison() = None;
                            drop(pending_lock);
                        }
                    }
                    Err(e) => {
                        debug!(target: "cmdr_viewer::session", "Indexing failed for session {}: {}", session_id_clone, LogError(&e));
                        if let Some(sessions) = viewer.sessions_if_healthy()
                            && let Some(session) = sessions.get(&session_id_clone)
                        {
                            *session.upgrading.lock_ignore_poison() = None;
                        }
                    }
                }
            });
        }

        Ok(result)
    }

    /// Calls off the open's index build if it's still running, leaving the session on
    /// ByteSeek. Does nothing once the build finished or something else called it off: a
    /// rebuild that runs by then owns the queued growth.
    pub(crate) fn give_up_on_index(&self, session_id: &str) {
        let Some(sessions) = self.sessions_if_healthy() else {
            return;
        };
        let Some(session) = sessions.get(session_id) else {
            return;
        };
        let Some(cancel) = session.upgrading.lock_ignore_poison().take() else {
            return;
        };
        debug!(target: "cmdr_viewer::session", "Indexing timeout reached for session {}, cancelling", session_id);
        cancel.store(true, Ordering::Relaxed);
        // Drop any pending tail-append: ByteSeek has no line index to extend, so a queued
        // EOF is no-op until next FS event.
        *session.pending_grew.lock_ignore_poison() = None;
    }
}
