//! One bounded stat of each of several entries on one live volume: what `folder_sizes` falls
//! back to for a path the drive index holds no row for. The same discipline as the folder read
//! beside it: each entry passes the privacy and scanner gate BEFORE it's touched
//! (`gate::gate_entry`), the whole pass runs as ONE bounded task per volume
//! ([`run_bounded`]: a deadline, a cooperative stop, then abandonment),
//! and nothing walks: one `get_metadata` per entry, a link reported as a link and never followed.

use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::Volume;
use tokio_util::sync::CancellationToken;

use super::gate::{GatePolicy, Gated, LiveTarget, gate_entry};
use super::live::{run_bounded, volume_miss};
use super::live_miss::{LiveMiss, LiveReadConfig, Stall};
use super::rows::RowKind;
use crate::place::walk::native_place;
use cmdr_fs::volume::VolumeError;

/// What one stat found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Statted {
    /// The entry is there: what it is, and the size the volume states for it (`None` for a
    /// folder, and for a file whose backend states none).
    Found {
        /// A file, a folder, or a link to either.
        kind: RowKind,
        /// The entry's own size.
        size: Option<u64>,
    },
    /// Nothing to state, and why.
    Missed(LiveMiss),
}

/// What a pass reads: one volume, and the places on it.
pub(crate) struct StatAsk {
    /// The registered volume.
    pub volume: Arc<dyn Volume>,
    /// Its id, which the one-read-per-volume slot is keyed by.
    pub volume_id: String,
    /// The volume's root and its neighbours, for the gate. Its own `path` is replaced per place.
    pub target: LiveTarget,
    /// The places to stat, as app paths on the volume.
    pub paths: Vec<String>,
    /// The Full Disk Access facts.
    pub policy: GatePolicy,
}

/// Stat every path of `ask`, one bounded pass, one answer per path in order. A pass that ran out
/// of time answers the paths it didn't reach as unreachable, and one that couldn't start (a read
/// of this volume still in flight, the call stopped) answers all of them so.
pub(crate) async fn stat_places(
    runtime: &Runtime,
    ask: StatAsk,
    cancel: &CancellationToken,
    cfg: LiveReadConfig,
) -> Vec<Statted> {
    let total = ask.paths.len();
    let read = {
        let runtime = runtime.clone();
        let (volume, target, policy, paths) = (ask.volume, ask.target, ask.policy, ask.paths);
        move |stop: CancellationToken| async move {
            let mut done = Vec::with_capacity(paths.len());
            for path in &paths {
                // Past the deadline the pass answers what it has; the rest is reported unreached.
                if stop.is_cancelled() {
                    break;
                }
                done.push(stat_one(&runtime, volume.as_ref(), &target, path, &policy).await);
            }
            Ok(done)
        }
    };
    match run_bounded(runtime, &ask.volume_id, cfg, cancel, read).await {
        Ok(mut done) => {
            done.resize(total, Statted::Missed(LiveMiss::Unreachable(Stall::Deadline)));
            done
        }
        Err(miss) => vec![Statted::Missed(miss); total],
    }
}

/// Gate one entry, then stat it. A refusal for privacy is asked of the OS's own anchor, which can
/// block, so it runs on the blocking pool.
async fn stat_one(
    runtime: &Runtime,
    volume: &dyn Volume,
    target: &LiveTarget,
    path: &str,
    policy: &GatePolicy,
) -> Statted {
    let local_fs = volume.supports_local_fs_access();
    let entry = match gate_entry(runtime, target, path, local_fs, Arc::clone(policy)).await {
        Ok(Gated::Entry(entry)) => entry,
        // Never statted: a stat would follow it.
        Ok(Gated::Link) => {
            return Statted::Found {
                kind: RowKind::Symlink,
                size: None,
            };
        }
        Err(miss) => return Statted::Missed(miss),
    };
    let Some(place) = cmdr_fs::app_path::app_text::read_on_volume(&entry).ok() else {
        return Statted::Missed(LiveMiss::NotFound);
    };
    let error = match volume.get_metadata(&place).await {
        Ok(found) => {
            return Statted::Found {
                kind: RowKind::of(found.is_directory, found.is_symlink),
                size: found.size,
            };
        }
        Err(error) => error,
    };
    let native = local_fs.then(|| native_place(&entry)).flatten();
    if !(local_fs && matches!(error, VolumeError::PermissionDenied { .. })) {
        return Statted::Missed(volume_miss(&error, native.as_deref(), policy.as_ref(), local_fs, false));
    }
    let policy = Arc::clone(policy);
    let miss = runtime
        .spawn_blocking(move || volume_miss(&error, native.as_deref(), policy.as_ref(), true, false))
        .await
        .unwrap_or(LiveMiss::Unreachable(Stall::Failed));
    Statted::Missed(miss)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use cmdr_fs::entry::FileEntry;
    use cmdr_fs::volume::InMemoryVolume;

    use super::*;
    use crate::host::{DiskAccess, DiskAccessFact};
    use crate::test_support::host_without_engine;

    struct Open;

    impl DiskAccess for Open {
        fn before_touch(&self, _: &std::path::Path) -> DiskAccessFact {
            DiskAccessFact::Open
        }

        fn after_denial(&self, _: &std::path::Path) -> DiskAccessFact {
            DiskAccessFact::Open
        }

        fn holds_full_disk_access(&self) -> bool {
            true
        }
    }

    fn row(path: &str, is_directory: bool, is_symlink: bool, size: Option<u64>) -> FileEntry {
        let name = path.rsplit('/').next().expect("a name");
        FileEntry {
            size,
            ..FileEntry::from_listed_text(name, path, is_directory, is_symlink).expect("a plain row")
        }
    }

    fn ask(volume_id: &str, paths: &[&str]) -> StatAsk {
        let volume = InMemoryVolume::with_entries(
            "mem",
            vec![
                row("/docs", true, false, None),
                row("/docs/a.txt", false, false, Some(2_048)),
                row("/docs/current", true, true, None),
            ],
        );
        StatAsk {
            volume: Arc::new(volume),
            volume_id: volume_id.to_string(),
            target: LiveTarget {
                root: "/".to_string(),
                path: String::new(),
                others: Vec::new(),
                skips: Arc::new(|_| false),
                walked: crate::WalkedPlaces::default(),
            },
            paths: paths.iter().map(|path| path.to_string()).collect(),
            policy: Arc::new(Open),
        }
    }

    const CFG: LiveReadConfig = LiveReadConfig {
        timeout: Duration::from_secs(5),
        cancel_grace: Duration::from_secs(1),
    };

    #[tokio::test(flavor = "multi_thread")]
    async fn each_path_answers_what_it_is_and_one_stat_per_entry() {
        let host = host_without_engine();
        let answers = stat_places(
            host.runtime(),
            ask(
                "stat-kinds",
                &["/docs/a.txt", "/docs", "/docs/current", "/docs/missing"],
            ),
            &CancellationToken::new(),
            CFG,
        )
        .await;
        assert_eq!(
            answers[..3],
            [
                Statted::Found {
                    kind: RowKind::File,
                    size: Some(2_048)
                },
                Statted::Found {
                    kind: RowKind::Folder,
                    size: None
                },
                Statted::Found {
                    kind: RowKind::SymlinkToFolder,
                    size: None
                },
            ]
        );
        assert_eq!(answers[3], Statted::Missed(LiveMiss::NotFound));
    }

    /// A pass that can't start (a stop already asked) answers every path, none left blank.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stopped_call_answers_every_path_as_cancelled() {
        let host = host_without_engine();
        let stop = CancellationToken::new();
        stop.cancel();
        let answers = stat_places(
            host.runtime(),
            ask("stat-stopped", &["/docs", "/docs/a.txt"]),
            &stop,
            CFG,
        )
        .await;
        assert_eq!(answers, vec![Statted::Missed(LiveMiss::Cancelled); 2]);
    }

    /// An earlier read of the volume still in flight makes this one answer busy, not park behind it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_volume_with_a_read_in_flight_answers_busy() {
        let host = host_without_engine();
        let _held = super::super::live::Slot::claim("stat-busy").expect("free");
        let answers = stat_places(
            host.runtime(),
            ask("stat-busy", &["/docs"]),
            &CancellationToken::new(),
            CFG,
        )
        .await;
        assert_eq!(answers, vec![Statted::Missed(LiveMiss::Unreachable(Stall::Busy))]);
    }
}
