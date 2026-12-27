//! The tag-sweep session pool: a pane's whole-folder Finder tag read (sorting or
//! filtering a huge share by tags) spreads its xattr chunks over extra smb2
//! sessions, because the ceiling is the server serving ONE connection from one
//! process (about 0.8 ms a file on a QNAP), not round trips. Numbers:
//! `docs/notes/smb-finder-tags-2026-12-20.md`. The design: `DETAILS.md` § "Tag
//! sweep pool".
//!
//! - A read of more than [`TAG_CHUNK`] paths is a SWEEP; anything shorter (a visible
//!   range, a tag toggle's re-read) is one chunk and stays on the main session, so
//!   browsing never pays logins.
//! - The sessions are a [`ScanPool`], so selection, member-death retry, and
//!   reconnect are the scan pool's. When an index scan's pool is already open the
//!   sweep draws from IT (one budget of [`SCAN_POOL_SIZE`] logins, never eight); a
//!   scan that starts while a sweep's own pool is open closes it first
//!   (`open_scan_pool`), and a read caught mid-chunk falls back to the main session.
//! - Opened lazily by the first sweep, closed after [`TAG_POOL_IDLE`] without one
//!   (or at unmount / retirement). Credentials are the main session's own
//!   (`params`), so a pool never prompts: a rejected login leaves a smaller pool.

use super::SmbVolume;
use super::scan_pool::{SCAN_POOL_SIZE, ScanPool, is_pool_member_dead, open_slots};
use cmdr_fs::volume::host::runtime::run_on;
use smb2::BatchOptions;
use smb2::client::Connection;
use smb2::client::tree::Tree;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Paths in one chunk. A sweep chunk from the app is 500 paths, so it fans out over
/// four sessions; a visible range (a screenful) is one chunk and never opens a pool.
pub(super) const TAG_CHUNK: usize = 125;

/// Sessions a sweep opens: [`SCAN_POOL_SIZE`], or what `CMDR_TAG_POOL_SIZE` says (the
/// benchmark's knob, `examples/tag_sweep_bench.rs`; 1 or 0 means no pool, the main session
/// alone). Read once.
fn tag_pool_size() -> usize {
    static SIZE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| {
        std::env::var("CMDR_TAG_POOL_SIZE")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(SCAN_POOL_SIZE)
    })
}

/// How long an unused sweep pool keeps its logins.
const TAG_POOL_IDLE: Duration = Duration::from_secs(30);

/// How often the idle reaper looks.
const REAPER_TICK: Duration = Duration::from_secs(5);

/// The sessions a sweep spreads over, plus when a sweep last used them.
pub(super) struct TagPool {
    pool: Arc<ScanPool>,
    last_used: std::sync::Mutex<Instant>,
}

impl TagPool {
    fn touch(&self) {
        *self.last_used.lock().unwrap_or_else(|p| p.into_inner()) = Instant::now();
    }

    fn idle_for(&self) -> Duration {
        self.last_used.lock().unwrap_or_else(|p| p.into_inner()).elapsed()
    }

    #[cfg(test)]
    pub(super) async fn kill_member_for_test(&self, idx: usize) {
        self.pool.kill_member_for_test(idx).await;
    }

    #[cfg(test)]
    pub(super) fn member_count_for_test(&self) -> usize {
        self.pool.member_count()
    }

    /// [`ScanPool::hang_up`].
    pub(super) async fn hang_up(&self) {
        self.pool.hang_up().await;
    }

    /// Sync teardown for `on_unmount`: no new reconnects, sessions close on drop.
    pub(super) fn mark_closed(&self) {
        self.pool.mark_closed();
    }
}

/// Whether `paths` paths is a sweep worth a pool: more than one chunk.
pub(super) fn is_sweep(paths: usize) -> bool {
    paths > TAG_CHUNK
}

/// What smb2 answers for one batch of xattr reads.
type Raw = Vec<Result<Option<Vec<u8>>, smb2::Error>>;

impl SmbVolume {
    /// The pool a sweep reads over, opening one if needed. `None` when no pool is
    /// possible (disconnected, retired, no login worked): the caller reads on the
    /// main session as before.
    async fn tag_sweep_pool(&self) -> Option<Arc<ScanPool>> {
        if let Some(scan) = self.inner.scan_pool.read().await.clone() {
            return Some(scan);
        }
        if let Some(existing) = self.inner.tag_pool.read().await.clone() {
            existing.touch();
            return Some(Arc::clone(&existing.pool));
        }
        if self.inner.unmounted.load(Ordering::Relaxed)
            || self.inner.is_retired()
            || self.inner.connection_state() != super::state::ConnectionState::Direct
        {
            return None;
        }
        // One opener at a time: the write lock is held across the logins, so
        // concurrent chunks of one sweep wait for the pool instead of each opening four.
        let mut slot = self.inner.tag_pool.write().await;
        if let Some(existing) = slot.as_ref() {
            existing.touch();
            return Some(Arc::clone(&existing.pool));
        }
        let params = self.inner.params.read().await.clone();
        let volume_id = self.inner.volume_id.clone();
        let sessions = run_on(
            self.inner.host().runtime(),
            open_slots(&params, tag_pool_size(), &volume_id),
        )
        .await;
        let live = sessions.iter().filter(|s| s.is_some()).count();
        if live == 0 {
            log::warn!(
                "smb tag pool: no extra connections opened for '{volume_id}'; the sweep reads on the main session"
            );
            return None;
        }
        // A scan's pool, an unmount, or a retirement may have landed during the logins.
        if self.inner.scan_pool.read().await.is_some()
            || self.inner.unmounted.load(Ordering::Relaxed)
            || self.inner.is_retired()
        {
            return None; // drop `sessions`: closes the fresh logins
        }
        let pool = ScanPool::from_slots(sessions, params, volume_id.clone(), self.inner.host().runtime());
        let tag_pool = Arc::new(TagPool {
            pool: Arc::clone(&pool),
            last_used: std::sync::Mutex::new(Instant::now()),
        });
        *slot = Some(Arc::clone(&tag_pool));
        drop(slot);
        log::info!(
            "smb tag pool: opened {live}/{} extra connections for '{volume_id}'",
            tag_pool_size()
        );
        self.spawn_tag_pool_reaper(tag_pool);
        Some(pool)
    }

    /// Closes the pool after [`TAG_POOL_IDLE`] with no sweep, or when the share is
    /// gone or retired. Holds only a weak handle to the share.
    fn spawn_tag_pool_reaper(&self, tag_pool: Arc<TagPool>) {
        let handle = self.inner.self_handle();
        self.inner.host().runtime().spawn(async move {
            loop {
                tokio::time::sleep(REAPER_TICK).await;
                let Some(inner) = handle.live() else {
                    tag_pool.pool.close().await;
                    return;
                };
                if tag_pool.idle_for() < TAG_POOL_IDLE && !inner.unmounted.load(Ordering::Relaxed) {
                    continue;
                }
                {
                    let mut slot = inner.tag_pool.write().await;
                    if slot.as_ref().is_some_and(|current| Arc::ptr_eq(current, &tag_pool)) {
                        *slot = None;
                    }
                }
                tag_pool.pool.close().await;
                log::debug!("smb tag pool: closed for '{}' after idling", inner.volume_id);
                return;
            }
        });
    }

    /// Closes a sweep pool now (a scan took the budget over, or the share is going).
    pub(super) async fn close_tag_pool(&self) {
        let taken = self.inner.tag_pool.write().await.take();
        if let Some(tag_pool) = taken {
            tag_pool.pool.close().await;
        }
    }

    /// Sync teardown for `on_unmount` (the FSEvents thread). ❌ Never `blocking_write`: an
    /// opener holds the write lock across its logins (seconds on a slow share), and the
    /// unmount must not wait them out. A held lock means an opener is mid-login; it re-checks
    /// `unmounted` after the logins and drops them, and the reaper closes a pool that slipped
    /// in just before the flag flipped.
    pub(super) fn close_tag_pool_sync(&self) {
        let Ok(mut slot) = self.inner.tag_pool.try_write() else {
            return;
        };
        if let Some(tag_pool) = slot.take() {
            tag_pool.mark_closed();
        }
    }

    /// Reads `wire` over the pool in [`TAG_CHUNK`] chunks, all at once, answers in
    /// order. A chunk whose member died retries on a sibling; with none left it reads
    /// on the main session (`main`), which is also where its own failure lands.
    /// `None` when no pool could be had: the caller reads on the main session.
    pub(super) async fn read_xattr_sweep(
        &self,
        wire: &[&str],
        name: &str,
        options: &BatchOptions,
        main: (&Tree, &Connection),
    ) -> Option<Raw> {
        if tag_pool_size() < 2 {
            return None;
        }
        let pool = self.tag_sweep_pool().await?;
        let chunks = wire.chunks(TAG_CHUNK).map(|chunk| {
            let pool = Arc::clone(&pool);
            async move { read_chunk(&pool, chunk, name, options, main).await }
        });
        Some(
            futures_util::future::join_all(chunks)
                .await
                .into_iter()
                .flatten()
                .collect(),
        )
    }
}

async fn read_chunk(
    pool: &Arc<ScanPool>,
    chunk: &[&str],
    name: &str,
    options: &BatchOptions,
    (main_tree, main_conn): (&Tree, &Connection),
) -> Raw {
    for _ in 0..pool.member_count() {
        let Some((idx, tree, mut conn)) = pool.acquire().await else {
            break;
        };
        let answers = tree.get_xattr_many(&mut conn, chunk, name, options.clone()).await;
        if !answers.iter().any(|a| matches!(a, Err(e) if is_pool_member_dead(e))) {
            return answers;
        }
        log::debug!("smb tag pool: member {idx} died mid-chunk; retrying on a sibling");
        pool.mark_member_dead(idx);
    }
    main_tree
        .get_xattr_many(&mut main_conn.clone(), chunk, name, options.clone())
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A visible range and a sweep chunk differ: a screenful never opens a pool, a
    /// 500-path sweep chunk does.
    #[test]
    fn only_more_than_one_chunk_is_a_sweep() {
        assert!(!is_sweep(0));
        assert!(!is_sweep(60));
        assert!(!is_sweep(TAG_CHUNK));
        assert!(is_sweep(TAG_CHUNK + 1));
        assert!(is_sweep(500));
    }

    /// An unmount (the FSEvents thread) never waits out an opener's logins, which hold the
    /// slot's write lock: it returns at once and leaves the opener to drop its sessions.
    #[test]
    fn unmount_teardown_never_waits_on_an_opener_mid_login() {
        let volume = Arc::new(super::super::test_support::make_test_volume());
        let held = volume.inner.tag_pool.try_write().expect("free");
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let teardown = std::thread::spawn({
            let volume = Arc::clone(&volume);
            move || {
                volume.close_tag_pool_sync();
                let _ = done_tx.send(());
            }
        });
        let finished = done_rx.recv_timeout(Duration::from_secs(2)).is_ok();
        drop(held);
        teardown.join().expect("joined");
        assert!(finished, "the teardown waited on the opener's lock");
    }

    /// A 500-path sweep chunk fans out over exactly the pool's sessions.
    #[test]
    fn a_sweep_chunk_fills_the_pool() {
        assert_eq!(500usize.div_ceil(TAG_CHUNK), SCAN_POOL_SIZE);
    }
}
