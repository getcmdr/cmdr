//! Self-extracting RAR routing for the [`VolumeManager`]: the `.exe` half of
//! [`resolve_archive`](VolumeManager::resolve_archive).
//!
//! An `.exe` is a plain file until a bounded probe says an archive follows its stub
//! (`crates/cmdr-archive/DETAILS.md` § "Self-extracting RAR"). The probe's verdicts live in
//! the manager's `SfxVerdicts`; a route reads them without I/O, and only Enter's probe
//! (and a path genuinely inside an `.exe`) scans.

use super::VolumeManager;
use super::route_sources::sources;
use crate::ignore_poison::IgnorePoison;
use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic, RelativeAppPathBuf};
use cmdr_fs::archive_format::{sfx_boundary_candidate_at_in, sniffed_format_for_name};
use cmdr_fs::volume::Volume;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

/// How long one `.exe` probe may take before the file counts as a plain program: 2 s, the
/// read tier of `commands/CLAUDE.md`. The probe is one read of up to 1 MiB
/// (`cmdr_archive::SFX_SCAN_LIMIT`) plus the archive's parse. Past it the `.exe` launches as
/// it always did, so the worst case is an SFX that runs as a program, today's behavior. A
/// timeout is never remembered as a verdict (the probe may still finish and remember its
/// real answer, which is true).
const SFX_PROBE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(2);

/// What the probe learned about one file, valid for the `(size, mtime)` it was read at.
#[derive(Clone, Copy)]
struct Remembered {
    size: u64,
    mtime_nanos: Option<i128>,
    /// Where the archive starts, or `None` for "scanned, holds none".
    offset: Option<u64>,
}

// DEFAULT-OK: an empty map remembers no verdict, which is true: nothing was scanned yet.
#[derive(Default)]
struct VerdictMap {
    by_path: HashMap<String, Remembered>,
    order: VecDeque<String>,
}

/// How many verdicts the store holds before it drops the oldest.
const VERDICTS_CAPACITY: usize = 256;

/// The probe's memory, one per `VolumeManager` (the archive crate keeps no state): a verdict per file
/// by path, valid for the `(size, mtime)` it was read at, so a replaced file is scanned again. A plain
/// file's verdict is kept too, so Enter on it scans once. A timeout, a cancel, or an unreadable file is
/// never stored.
// DEFAULT-OK: an empty store remembers no verdict, which is true: nothing was scanned yet.
#[derive(Default)]
pub(super) struct SfxVerdicts {
    map: Mutex<VerdictMap>,
}

impl SfxVerdicts {
    /// The verdict for `path` as of `(size, mtime)`: `Some(Some(offset))` for an archive, `Some(None)`
    /// for a scanned plain file, `None` when never scanned at these facts.
    fn get(&self, path: &str, size: u64, mtime_nanos: Option<i128>) -> Option<Option<u64>> {
        let map = self.map.lock_ignore_poison();
        let seen = map.by_path.get(path)?;
        (seen.size == size && seen.mtime_nanos == mtime_nanos).then_some(seen.offset)
    }

    /// The archive offset remembered for `path` WITHOUT a stat: what a route asks when it may do no
    /// I/O. A hit can be a little stale (the file changed since); Enter's probe re-checks with the
    /// file's facts, and a stale hit that no longer parses fails like any damaged archive.
    pub(super) fn remembered_offset(&self, path: &str) -> Option<u64> {
        self.map.lock_ignore_poison().by_path.get(path)?.offset
    }

    fn put(&self, path: &str, remembered: Remembered) {
        let mut map = self.map.lock_ignore_poison();
        if map.by_path.insert(path.to_owned(), remembered).is_none() {
            map.order.push_back(path.to_owned());
            if map.order.len() > VERDICTS_CAPACITY
                && let Some(oldest) = map.order.pop_front()
            {
                map.by_path.remove(&oldest);
            }
        }
    }
}

/// How one `.exe` probe ended, and the word the log line says for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SfxProbeVerdict {
    /// An archive starts at this offset.
    SfxRar(u64),
    /// Scanned (now or earlier) and holds no archive: a plain program.
    NotAnArchive,
    /// [`SFX_PROBE_DEADLINE`] passed first: treated as a plain program, nothing remembered.
    TimedOut,
    /// The person pressed Esc: nothing launches, nothing is remembered.
    Cancelled,
    /// The file couldn't be stat'ed or opened just now: treated as plain, nothing remembered.
    Unreadable,
}

impl SfxProbeVerdict {
    /// The archive's offset, for a hit.
    pub(crate) fn offset(self) -> Option<u64> {
        match self {
            Self::SfxRar(offset) => Some(offset),
            _ => None,
        }
    }

    fn log_word(self) -> &'static str {
        match self {
            Self::SfxRar(_) => "sfx-rar",
            Self::NotAnArchive => "not-an-archive",
            Self::TimedOut => "timeout",
            Self::Cancelled => "cancelled",
            Self::Unreadable => "unreadable",
        }
    }
}

impl VolumeManager {
    /// The self-extracting RAR `path` crosses into on `parent`, as `(exe, inner, offset)`,
    /// or `None` (no `.exe` is the leftmost archive-named component, or it isn't one).
    ///
    /// ❗ **Where the probe runs, and where it doesn't.** The 1 MiB scan runs ONLY for a path
    /// genuinely INSIDE an `.exe` (a non-empty inner path, which no plain file has), and
    /// from the Enter probe ([`probe_sfx_archive`](Self::probe_sfx_archive)). The `.exe`
    /// itself (an empty inner path: a copy, a viewer, a stat, a watcher's refresh) only ever
    /// consults the verdict cache, with no I/O, so a path that merely ends in `.exe`
    /// never pays a scan. `crates/cmdr-archive/DETAILS.md` § "Self-extracting RAR".
    pub(super) async fn confirm_sfx_on_parent(
        &self,
        parent: &Arc<dyn Volume>,
        path: &AppPath,
    ) -> Option<(AppPathBuf, RelativeAppPathBuf, u64)> {
        let (exe, inner) = sfx_boundary_candidate_at_in(&self.archive_extensions_now(), path)?;
        let name = exe.file_name().and_then(AppName::native_text)?;
        // A direct archive name (`x.zip`) is the other route's; only the sniffed tier is here.
        sniffed_format_for_name(&name)?;
        let key = exe.wire().into_owned();
        let offset = if inner.is_empty() {
            self.sfx_verdicts.remembered_offset(&key)?
        } else if let Some(offset) = self.sfx_verdicts.remembered_offset(&key) {
            offset
        } else {
            self.probe_sfx_offset(parent, &exe, None).await.offset()?
        };
        Some((exe, inner, offset))
    }

    /// Scans the `.exe` at `exe` on `parent` for an appended RAR archive, remembering a real
    /// verdict. The one place a scan starts, bounded by [`SFX_PROBE_DEADLINE`] and by `cancel`.
    /// Logs one line per probe (`RUST_LOG=sfx_probe=debug`): the backend kind, the
    /// bytes read, the elapsed milliseconds, and the verdict, never a path.
    async fn probe_sfx_offset(
        &self,
        parent: &Arc<dyn Volume>,
        exe: &AppPath,
        cancel: Option<&tokio_util::sync::CancellationToken>,
    ) -> SfxProbeVerdict {
        let started = std::time::Instant::now();
        let backend = parent.backend_kind();
        let probe = ArchiveVolume::new_at(
            Arc::clone(parent),
            exe.to_owned(),
            ArchiveFormat::Rar,
            sources().volume_host(),
        );
        let cancelled = async {
            match cancel {
                Some(token) => token.cancelled().await,
                None => std::future::pending().await,
            }
        };
        let key = exe.wire().into_owned();
        let known = {
            let (verdicts, key) = (Arc::clone(&self.sfx_verdicts), key.clone());
            Arc::new(move |size, mtime| verdicts.get(&key, size, mtime))
        };
        let mut bytes_read = 0;
        let verdict = tokio::select! {
            // In order, so a cancel wins over a scan that finished at the same moment: any
            // other verdict launches the file the person just called off.
            biased;
            () = cancelled => SfxProbeVerdict::Cancelled,
            sniffed = probe.sniff_sfx_offset(known) => match sniffed {
                Some(sniffed) => {
                    bytes_read = sniffed.bytes_read;
                    if !sniffed.cached {
                        self.sfx_verdicts.put(
                            &key,
                            Remembered { size: sniffed.size, mtime_nanos: sniffed.mtime_nanos, offset: sniffed.offset },
                        );
                    }
                    sniffed.offset.map_or(SfxProbeVerdict::NotAnArchive, SfxProbeVerdict::SfxRar)
                }
                None => SfxProbeVerdict::Unreadable,
            },
            () = tokio::time::sleep(SFX_PROBE_DEADLINE) => SfxProbeVerdict::TimedOut,
        };
        log::debug!(
            target: "sfx_probe",
            "SFX probe: backend={backend:?} bytes_read={bytes_read} elapsed_ms={} verdict={}",
            started.elapsed().as_millis(),
            verdict.log_word(),
        );
        verdict
    }

    /// What Enter on an `.exe` asks before it launches the file: whether the file at `path`
    /// on `volume_id` is a self-extracting RAR. A hit means a listing of `path` now browses
    /// the archive; every other verdict (a plain program, a timeout, an unreadable file)
    /// launches as ever, and [`Cancelled`](SfxProbeVerdict::Cancelled) does nothing. A name
    /// that isn't an `.exe` is a plain program with no I/O.
    pub(crate) async fn probe_sfx_archive(
        &self,
        volume_id: &str,
        path: &AppPath,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> SfxProbeVerdict {
        let is_exe = path
            .file_name()
            .and_then(AppName::native_text)
            .is_some_and(|name| sniffed_format_for_name(&name).is_some());
        let Some(parent) = self.get_at(volume_id, path).filter(|_| is_exe) else {
            return SfxProbeVerdict::NotAnArchive;
        };
        self.probe_sfx_offset(&parent, path, Some(cancel)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::app_path;
    use cmdr_fs::app_path::RelativeAppPath;
    use cmdr_fs::volume::InMemoryVolume;

    /// `inner` (`/`-separated names) under `root`, by the app path's own join.
    fn at(root: &AppPath, inner: &str) -> AppPathBuf {
        let relative = RelativeAppPath::new(inner).expect("a relative inner path");
        root.join_relative(relative).expect("joins under the root")
    }

    // ---- Self-extracting RAR: the `.exe` the Enter probe confirms ----

    /// A fake PE stub with a stored RAR appended: obviously fake content, built here.
    fn fake_sfx() -> (Vec<u8>, u64) {
        let mut bytes = b"MZ-FAKE-STUB-NOT-A-REAL-PROGRAM-".repeat(100);
        let offset = bytes.len() as u64;
        bytes.extend(cmdr_archive::test_fixtures::build_stored_rar(&[
            ("notes.txt", b"fake notes"),
            ("docs/readme.txt", b"fake readme"),
        ]));
        (bytes, offset)
    }

    async fn remote_with(path: &AppPath, bytes: &[u8]) -> (Arc<InMemoryVolume>, VolumeManager) {
        let parent = Arc::new(InMemoryVolume::new("Remote"));
        parent.create_file(path, bytes).await.expect("seed the exe");
        let manager = VolumeManager::new();
        manager.register(
            &cmdr_fs::testing::test_volume_id("root"),
            Arc::clone(&parent) as Arc<dyn Volume>,
        );
        (parent, manager)
    }

    async fn probe(manager: &VolumeManager, exe: &AppPath) -> SfxProbeVerdict {
        manager
            .probe_sfx_archive("root", exe, &tokio_util::sync::CancellationToken::new())
            .await
    }

    #[tokio::test]
    async fn a_plain_exe_is_never_scanned_by_a_route_that_only_passes_through_it() {
        let exe = app_path!("/device/setup.exe");
        let (parent, manager) = remote_with(exe, &fake_sfx().0).await;

        // The exe itself (a copy's source, a viewer, a stat), unprobed: no route and no read.
        let resolved = manager.resolve("root", exe).await;
        assert!(!resolved.is_routed());
        assert!(!manager.path_crosses_archive_boundary("root", exe).await);
        assert!(!manager.path_is_inside_archive("root", exe).await);
        assert!(
            parent.read_range_log().is_empty(),
            "a path that ends in .exe reads nothing"
        );
    }

    #[tokio::test]
    async fn the_probe_confirms_an_sfx_and_every_route_then_sees_the_archive_read_only() {
        let exe = app_path!("/device/setup.exe");
        let (bytes, offset) = fake_sfx();
        let (_parent, manager) = remote_with(exe, &bytes).await;

        assert_eq!(probe(&manager, exe).await, SfxProbeVerdict::SfxRar(offset));

        let resolved = manager.resolve("root", exe).await;
        assert!(resolved.is_routed(), "the exe now routes as the archive root");
        let volume = resolved.volume.expect("the archive volume");
        let names: Vec<String> = volume
            .list_directory(&at(exe, ""), None)
            .await
            .expect("list")
            .iter()
            .map(|entry| entry.name.wire().into_owned())
            .collect();
        assert_eq!(names, ["docs", "notes.txt"]);
        // Read-only on every route: the archive volume refuses a write, and a write path
        // inside it counts as inside an archive so it reaches the typed read-only refusal.
        assert!(volume.create_directory_all(&at(exe, "new")).await.is_err());
        assert!(
            manager
                .path_is_inside_archive("root", &at(exe, "docs/readme.txt"))
                .await
        );
        assert!(
            !manager.path_is_inside_archive("root", exe).await,
            "the exe itself is a file"
        );
        assert!(manager.path_crosses_archive_boundary("root", exe).await);
    }

    #[tokio::test]
    async fn a_second_probe_of_the_same_file_reads_nothing() {
        let exe = app_path!("/device/setup.exe");
        let (parent, manager) = remote_with(exe, &fake_sfx().0).await;
        let first = probe(&manager, exe).await;
        let reads = parent.read_range_log().len();
        assert!(reads > 0);
        assert_eq!(probe(&manager, exe).await, first);
        assert_eq!(parent.read_range_log().len(), reads, "the verdict came from the cache");
    }

    #[tokio::test]
    async fn a_plain_exe_and_a_fake_marker_probe_as_not_an_archive() {
        let plain = app_path!("/device/plain.exe");
        let (_parent, manager) = remote_with(plain, &b"MZ-FAKE-PLAIN-PROGRAM-".repeat(500)).await;
        assert_eq!(probe(&manager, plain).await, SfxProbeVerdict::NotAnArchive);
        assert!(!manager.resolve("root", plain).await.is_routed());

        let fake = app_path!("/device/fake.exe");
        let mut bytes = b"MZ-FAKE-STUB-".repeat(50);
        bytes.extend(b"Rar!\x1a\x07\x01\x00 but no archive follows");
        manager
            .get("root")
            .expect("root")
            .create_file(fake, &bytes)
            .await
            .expect("seed");
        assert_eq!(probe(&manager, fake).await, SfxProbeVerdict::NotAnArchive);
        assert!(!manager.resolve("root", fake).await.is_routed());
    }

    #[tokio::test]
    async fn a_path_inside_an_unprobed_sfx_probes_on_demand_but_one_inside_a_plain_exe_does_not_route() {
        let exe = app_path!("/device/setup.exe");
        let (_parent, manager) = remote_with(exe, &fake_sfx().0).await;
        assert!(manager.resolve("root", &at(exe, "docs")).await.is_routed());

        let plain = app_path!("/device/plain.exe");
        manager
            .get("root")
            .expect("root")
            .create_file(plain, &b"MZ-FAKE-PLAIN-PROGRAM-".repeat(500))
            .await
            .expect("seed");
        assert!(!manager.resolve("root", &at(plain, "docs")).await.is_routed());
    }

    /// The cheap gate the viewer, copy, stat, and drag ask before `resolve`: a path INSIDE an
    /// `.exe` has no file of its own (it can only be an SFX entry), so it must pass, or those
    /// sites open it with `std::fs` and fail (`notFound`, `Not a directory`). The `.exe` itself
    /// stays a plain file.
    #[test]
    fn the_cheap_gate_passes_a_path_inside_an_exe_but_not_the_exe_itself() {
        use super::super::app_path_routes_over_its_parent;
        let exe = app_path!("/device/setup.exe");
        assert!(app_path_routes_over_its_parent(&at(exe, "notes.txt")));
        assert!(app_path_routes_over_its_parent(&at(exe, "docs/readme.txt")));
        assert!(!app_path_routes_over_its_parent(exe));
        assert!(!app_path_routes_over_its_parent(app_path!("/device/notes.txt")));
    }

    #[tokio::test]
    async fn a_cancelled_probe_answers_cancelled_and_a_non_exe_is_not_probed_at_all() {
        let exe = app_path!("/device/setup.exe");
        let (parent, manager) = remote_with(exe, &fake_sfx().0).await;
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            manager.probe_sfx_archive("root", exe, &cancel).await,
            SfxProbeVerdict::Cancelled
        );

        let before = parent.read_range_log().len();
        let zip = app_path!("/device/bundle.zip");
        assert_eq!(probe(&manager, zip).await, SfxProbeVerdict::NotAnArchive);
        assert_eq!(
            parent.read_range_log().len(),
            before,
            "a name that is no .exe costs no read"
        );
    }

    #[test]
    fn the_probe_deadline_is_two_seconds_and_the_log_words_are_stable() {
        assert_eq!(SFX_PROBE_DEADLINE, std::time::Duration::from_secs(2));
        assert_eq!(SfxProbeVerdict::SfxRar(7).log_word(), "sfx-rar");
        assert_eq!(SfxProbeVerdict::NotAnArchive.log_word(), "not-an-archive");
        assert_eq!(SfxProbeVerdict::TimedOut.log_word(), "timeout");
        assert_eq!(SfxProbeVerdict::Cancelled.log_word(), "cancelled");
        assert_eq!(SfxProbeVerdict::SfxRar(7).offset(), Some(7));
        assert_eq!(SfxProbeVerdict::TimedOut.offset(), None);
    }

    #[test]
    fn the_verdict_store_is_keyed_by_size_and_mtime_and_bounded() {
        let verdicts = SfxVerdicts::default();
        verdicts.put(
            "/a/x.exe",
            Remembered {
                size: 9,
                mtime_nanos: Some(1),
                offset: Some(5),
            },
        );
        assert_eq!(verdicts.get("/a/x.exe", 9, Some(1)), Some(Some(5)));
        assert_eq!(
            verdicts.get("/a/x.exe", 9, Some(2)),
            None,
            "a replaced file is scanned again"
        );
        assert_eq!(verdicts.get("/a/x.exe", 10, Some(1)), None);
        for n in 0..(VERDICTS_CAPACITY + 10) {
            verdicts.put(
                &format!("/b/{n}.exe"),
                Remembered {
                    size: 1,
                    mtime_nanos: None,
                    offset: None,
                },
            );
        }
        assert_eq!(verdicts.remembered_offset("/a/x.exe"), None, "the oldest went first");
        assert_eq!(
            verdicts.get(&format!("/b/{}.exe", VERDICTS_CAPACITY + 9), 1, None),
            Some(None)
        );
    }
}
