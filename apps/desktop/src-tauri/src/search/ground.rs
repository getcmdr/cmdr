//! What searches found by reading folders the index doesn't cover, kept in memory.
//!
//! A search of ground nothing has listed reads the disk (`Index::read_ground`), and nothing of that goes
//! into the drive index. It goes here: a [`Ground`] is one such read, running or done, with every entry it
//! found as an arena like the index's own. So the same search again, the next letter typed, the next page,
//! "Show all", and going back to a result all answer from it, and a second search that needs ground a read
//! is in the middle of joins that read instead of starting its own.
//!
//! - `rows.rs`: one read's entries as an arena, which folders it has listed, and what each holds.
//! - `plan.rs`: which of a search's uncovered folders are here, which a read is on, and which nobody has.
//! - `answer.rs`: the index and the ground as one answer.
//!
//! ## What it promises
//!
//! - **It's a cache of the disk, per volume**, ❌ never of a query's results: every query filters it for
//!   itself, so two searches at once can share a read without seeing each other's matches.
//! - **Only ground the index doesn't cover is answered from here.** The coverage question comes first,
//!   each time, so the index takes over the moment it has listed a folder.
//! - **Nothing here is written to disk** or outlives the process. It goes with the arenas, 30 seconds after
//!   the dialog closes or an agent has its answer (or its read ends, if that's later), and before that when
//!   its volume goes.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError, Weak};
use std::time::Duration;

use cmdr_fs::volume::Volume;
use cmdr_index::store::UnreadableCause;
use cmdr_index::{GroundBatch, GroundOutcome, GroundRead, GroundRoot, IndexError};
use tokio_util::sync::CancellationToken;

use crate::ignore_poison::IgnorePoison;
use crate::index_host::index;

use super::index::SearchIndex;
use super::live::UnreadableGround;

mod answer;
mod plan;
mod rows;

pub(super) use answer::answer;
pub(super) use plan::{Plan, add_unread, from_memory, with_reads};

pub(super) use rows::has_row;
use rows::{FolderSizes, GroundRows};

/// How many entries all of it may hold: about what one arena of a big boot disk does, ~300 MB. A read
/// that finds more by itself isn't kept, and the next search reads that ground again.
const MAX_KEPT_ROWS: usize = 5_000_000;

/// What a run hears from the reads it follows, with the number it gave the read.
pub(super) type GroundNews = (usize, News);

/// One piece of news.
pub(super) enum News {
    /// More entries.
    Batch(Arc<GroundBatch>),
    /// The read is over, and how.
    Ended(GroundOutcome),
}

/// One read of uncovered folders, and what it found.
pub(super) struct Ground {
    volume_id: String,
    /// The volume as it was registered when the read began. A drive that left and came back is another
    /// one, whatever its id, and so may be what's on it.
    volume: Option<Weak<dyn Volume>>,
    /// Where the arena's paths hang off ([`super::volumes::mount_root_of`]).
    mount_root: Option<String>,
    /// The folders it was asked to read.
    roots: Vec<String>,
    /// Stops the read. ❌ Not a run's own token: several runs can be on one read.
    cancel: CancellationToken,
    state: Mutex<State>,
    ended: Condvar,
    /// How many entries it holds, readable without its lock.
    kept: AtomicUsize,
    dirs_scanned: Arc<AtomicU64>,
    current_dir: Arc<Mutex<Option<String>>>,
}

#[derive(Default)]
struct State {
    /// What it found, or `None` once it isn't kept.
    rows: Option<GroundRows>,
    /// Folders it got nothing from, and why.
    unread: Vec<(String, UnreadableCause)>,
    followers: Vec<Follower>,
    next_follower: u64,
    outcome: Option<GroundOutcome>,
}

#[derive(Clone)]
struct Follower {
    id: u64,
    tag: usize,
    news: SyncSender<GroundNews>,
}

/// A run's place among a read's followers. The read stops when the last one leaves.
pub(super) struct Following {
    ground: Arc<Ground>,
    id: u64,
}

impl Drop for Following {
    fn drop(&mut self) {
        self.ground.leave(self.id);
    }
}

/// What a search finds when it looks at a read.
struct Look {
    arena: Arc<SearchIndex>,
    /// How it ended, or `None` while it runs.
    outcome: Option<GroundOutcome>,
}

/// Every read worth asking, oldest first.
static GROUNDS: LazyLock<Mutex<Vec<Arc<Ground>>>> = LazyLock::new(|| Mutex::new(Vec::new()));

/// The reads of a volume, dropping those of a volume that has left since.
fn grounds_of(volume_id: &str) -> Vec<Arc<Ground>> {
    let mut grounds = GROUNDS.lock_ignore_poison();
    if grounds.iter().any(|ground| ground.volume_id == volume_id) {
        let now = registered(volume_id);
        grounds.retain(|ground| ground.volume_id != volume_id || ground.is_of(now.as_ref()));
    }
    grounds
        .iter()
        .filter(|ground| ground.volume_id == volume_id)
        .cloned()
        .collect()
}

/// Whether anything of a volume is kept, asked before a search pays for the coverage question.
pub(super) fn has_any(volume_id: &str) -> bool {
    !grounds_of(volume_id).is_empty()
}

/// Forget what was read on a volume, a read going on there included. Whoever follows that one still gets
/// the rest of it.
pub(super) fn forget_volume(volume_id: &str) {
    forget(|ground| ground.volume_id == volume_id);
}

/// Forget every read that's over, as the arenas are dropped. One that's going on has a pane or an agent
/// waiting for it, and the next search picks up from it; it goes at the drop its own end arms.
pub(super) fn forget_the_finished() {
    forget(Ground::is_over);
}

fn forget(which: impl Fn(&Ground) -> bool) {
    let gone: Vec<Arc<Ground>> = GROUNDS
        .lock_ignore_poison()
        .extract_if(.., |ground| which(ground))
        .collect();
    for ground in gone {
        ground.let_go();
    }
}

fn registered(volume_id: &str) -> Option<Arc<dyn Volume>> {
    crate::file_system::volume::manager::get_volume_manager().get(volume_id)
}

/// Start reading `roots` for a run that follows from the first entry on.
fn start(
    volume_id: &str,
    mount_root: Option<String>,
    roots: Vec<GroundRoot>,
    tag: usize,
    news: SyncSender<GroundNews>,
) -> Result<Following, IndexError> {
    let cancel = CancellationToken::new();
    let paths: Vec<String> = roots.iter().map(|root| root.path.clone()).collect();
    let read = index().read_ground(volume_id, roots, &cancel)?;
    let first = Follower { id: 0, tag, news };
    let ground = Arc::new(Ground {
        volume_id: volume_id.to_string(),
        volume: registered(volume_id).as_ref().map(Arc::downgrade),
        state: Mutex::new(State {
            rows: Some(GroundRows::under(&paths, mount_root.as_deref())),
            followers: vec![first],
            next_follower: 1,
            ..State::default()
        }),
        mount_root,
        roots: paths,
        cancel,
        ended: Condvar::new(),
        kept: AtomicUsize::new(0),
        dirs_scanned: read.dirs_scanned_counter(),
        current_dir: read.current_dir_slot(),
    });
    let following = Following {
        ground: Arc::clone(&ground),
        id: 0,
    };
    GROUNDS.lock_ignore_poison().push(Arc::clone(&ground));
    let keeper = Arc::clone(&ground);
    let spawned = std::thread::Builder::new()
        .name("search-ground".into())
        .spawn(move || keeper.keep(read));
    if let Err(e) = spawned {
        // The closure went, and the read with it. A run told nothing would wait for good.
        log::warn!("Search: no thread to take what a read finds: {e}");
        ground.end(GroundOutcome::default());
    }
    Ok(following)
}

impl Ground {
    fn is_of(&self, now: Option<&Arc<dyn Volume>>) -> bool {
        match (&self.volume, now) {
            (None, None) => true,
            (Some(then), Some(now)) => then.upgrade().is_some_and(|then| Arc::ptr_eq(&then, now)),
            _ => false,
        }
    }

    /// Take a read to its end: keep what it finds, and pass it on to whoever follows.
    fn keep(&self, read: GroundRead) {
        while let Some(batch) = read.next_batch() {
            let followers = self.record(&batch);
            keep_within_bounds(self);
            let batch = Arc::new(batch);
            for follower in followers {
                // Blocks on a run that's behind, which is what slows a read down to its readers' pace.
                // ❌ Never under the lock: a run that's joining needs it.
                if follower
                    .news
                    .send((follower.tag, News::Batch(Arc::clone(&batch))))
                    .is_err()
                {
                    self.leave(follower.id);
                }
            }
        }
        self.end(read.finish());
    }

    /// Keep one batch, and answer who follows as of it: whoever joins later has it in what they're shown.
    fn record(&self, batch: &GroundBatch) -> Vec<Follower> {
        let mut state = self.state.lock_ignore_poison();
        if let Some(rows) = &mut state.rows {
            rows.add(batch, self.mount_root.as_deref());
            self.kept.store(rows.len(), Ordering::Relaxed);
        }
        state
            .unread
            .extend(batch.unread.iter().map(|(_, path, cause)| (path.clone(), *cause)));
        state.followers.clone()
    }

    fn end(&self, outcome: GroundOutcome) {
        let followers = {
            let mut state = self.state.lock_ignore_poison();
            if let Some(rows) = &mut state.rows {
                // The fold into one arena costs a copy of it, so it's done here, once, and no search waits.
                rows.arena();
            }
            state.outcome = Some(outcome.clone());
            std::mem::take(&mut state.followers)
        };
        self.ended.notify_all();
        for follower in followers {
            // A run that left has nothing to be told.
            let _ = follower.news.send((follower.tag, News::Ended(outcome.clone())));
        }
        super::volumes::drop_when_idle();
    }

    /// What it holds right now, or `None` when it isn't kept.
    fn look(&self) -> Option<Look> {
        let mut state = self.state.lock_ignore_poison();
        let arena = state.rows.as_mut()?.arena();
        Some(Look {
            arena,
            outcome: state.outcome.clone(),
        })
    }

    /// Follow a running read: what it holds so far, and a place among its followers for the rest, with
    /// nothing in both and nothing in neither. `None` when it's over, stopping, or not kept.
    fn join(self: &Arc<Self>, tag: usize, news: SyncSender<GroundNews>) -> Option<(Arc<SearchIndex>, Following)> {
        let mut state = self.state.lock_ignore_poison();
        if state.outcome.is_some() || self.cancel.is_cancelled() {
            return None;
        }
        let arena = state.rows.as_mut()?.arena();
        let id = state.next_follower;
        state.next_follower += 1;
        state.followers.push(Follower { id, tag, news });
        Some((
            arena,
            Following {
                ground: Arc::clone(self),
                id,
            },
        ))
    }

    /// The last one to leave stops the read: it writes nothing down, so nobody is left to read for.
    fn leave(&self, id: u64) {
        let mut state = self.state.lock_ignore_poison();
        state.followers.retain(|follower| follower.id != id);
        if state.followers.is_empty() && state.outcome.is_none() {
            self.cancel.cancel();
        }
    }

    /// Wait for a read that was told to stop, so what it did find can be built on.
    fn wait_until_stopped(&self) {
        /// A local read stops within a folder. A share can sit in a listing, and then the next search is
        /// better off starting over than waiting.
        const STOPS_WITHIN: Duration = Duration::from_secs(1);
        if !self.cancel.is_cancelled() {
            return;
        }
        let state = self.state.lock_ignore_poison();
        let _ = self
            .ended
            .wait_timeout_while(state, STOPS_WITHIN, |state| state.outcome.is_none())
            .unwrap_or_else(PoisonError::into_inner);
    }

    fn let_go(&self) {
        self.state.lock_ignore_poison().rows = None;
        self.kept.store(0, Ordering::Relaxed);
    }

    /// Folders under any of `roots` it got nothing from, by cause.
    pub(super) fn unread_under(&self, roots: &[String]) -> UnreadableGround {
        let mut ground = UnreadableGround::default();
        for (path, cause) in &self.state.lock_ignore_poison().unread {
            if !roots.iter().any(|root| is_under(path, root)) {
                continue;
            }
            let list = match cause {
                UnreadableCause::Denied => &mut ground.permission_denied,
                UnreadableCause::OffLimits => &mut ground.off_limits,
                UnreadableCause::Declined => &mut ground.declined,
                UnreadableCause::Abandoned => &mut ground.abandoned,
            };
            list.push(path.clone());
        }
        ground
    }

    /// The folders in `id` it never got a listing for ([`GroundRows::missing_under`]).
    fn missing_under(&self, arena: &SearchIndex, id: i64) -> Vec<i64> {
        self.state
            .lock_ignore_poison()
            .rows
            .as_ref()
            .map(|rows| rows.missing_under(arena, id))
            .unwrap_or_default()
    }

    /// The rows of `arena` a search for everything in `roots` has to leave out, or `None` when that isn't
    /// all this read holds. The folders above the roots come first, so they're quick to find.
    fn all_but(&self, arena: &SearchIndex, roots: &[usize]) -> Option<Vec<usize>> {
        let row_of = |root| rows::row_at(arena, &rows::index_path(root, self.mount_root.as_deref())?);
        // One the read hasn't got to has nothing here either.
        if !self
            .roots
            .iter()
            .filter_map(|root| row_of(root))
            .all(|row| roots.contains(&row))
        {
            return None;
        }
        let state = self.state.lock_ignore_poison();
        let held = state.rows.as_ref()?;
        let above =
            |row: &usize| arena.id(*row) == cmdr_search::ARENA_ROOT_ID || held.is_above_the_roots(arena.id(*row));
        Some((0..arena.len()).take_while(above).collect())
    }

    /// What each folder of `arena` holds, by row.
    fn folder_sizes(&self, arena: &SearchIndex) -> Arc<FolderSizes> {
        // Off the lock: summing a big drive takes a while, and the read has entries to put in.
        let (repeats, kept) = match &self.state.lock_ignore_poison().rows {
            Some(rows) => (rows.repeats(), rows.sizes_of(arena)),
            None => (Arc::default(), None),
        };
        if let Some(sizes) = kept {
            return sizes;
        }
        let sizes = Arc::new(FolderSizes::sum(arena, &repeats));
        if let Some(rows) = &mut self.state.lock_ignore_poison().rows {
            rows.keep_sizes(arena, Arc::clone(&sizes));
        }
        sizes
    }
}

impl Ground {
    fn is_over(&self) -> bool {
        self.state.lock_ignore_poison().outcome.is_some()
    }

    /// Its progress, for a run to show while it follows.
    pub(super) fn pulse(&self) -> (Arc<AtomicU64>, Arc<Mutex<Option<String>>>) {
        (Arc::clone(&self.dirs_scanned), Arc::clone(&self.current_dir))
    }
}

/// Make room: the oldest reads nobody is waiting on go first, then `current` itself.
fn keep_within_bounds(current: &Ground) {
    let kept = |ground: &Ground| ground.kept.load(Ordering::Relaxed);
    let mut gone = Vec::new();
    {
        let mut grounds = GROUNDS.lock_ignore_poison();
        let mut total: usize = grounds.iter().map(|ground| kept(ground)).sum();
        while total > max_kept_rows() {
            let oldest = grounds
                .iter()
                .position(|ground| !std::ptr::eq(Arc::as_ptr(ground), current) && ground.is_over());
            let Some(at) = oldest else {
                break;
            };
            total -= kept(&grounds[at]);
            gone.push(grounds.remove(at));
        }
        if total > max_kept_rows() && kept(current) > 0 {
            log::info!(
                "Search: a read of '{}' found more than is kept in memory ({} entries), so the next search there reads again",
                current.volume_id,
                kept(current)
            );
            gone.extend(grounds.extract_if(.., |ground| std::ptr::eq(Arc::as_ptr(ground), current)));
        }
    }
    for ground in gone {
        ground.let_go();
    }
}

fn max_kept_rows() -> usize {
    #[cfg(test)]
    {
        let bound = BOUND_FOR_TEST.load(Ordering::Relaxed);
        if bound > 0 {
            return bound;
        }
    }
    MAX_KEPT_ROWS
}

#[cfg(test)]
static BOUND_FOR_TEST: AtomicUsize = AtomicUsize::new(0);

/// Whether `path` is `root` or in it.
pub(super) fn is_under(path: &str, root: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || root.ends_with('/') || rest.starts_with('/'))
}

/// `roots` without the ones inside another: reading the outer one reads them.
fn outermost(roots: &[String]) -> Vec<String> {
    let mut sorted: Vec<&String> = roots.iter().collect();
    // Shortest first, so an outer folder is always met before what's in it.
    sorted.sort_unstable_by_key(|root| root.len());
    let mut kept: HashSet<&str> = HashSet::new();
    let mut outer = Vec::new();
    for root in sorted {
        let above = std::iter::successors(Some(root.as_str()), |path| {
            let (parent, _) = path.trim_end_matches('/').rsplit_once('/')?;
            // A volume's own root can end in a `/`, and `/` is the whole of its name.
            Some(if parent.is_empty() { "/" } else { parent }).filter(|parent| parent.len() < path.len())
        });
        let mut with_slash = String::new();
        let covered = above.into_iter().any(|path| {
            with_slash.clear();
            with_slash.push_str(path);
            with_slash.push('/');
            kept.contains(path) || kept.contains(with_slash.as_str())
        });
        if !covered {
            kept.insert(root);
            outer.push(root.clone());
        }
    }
    outer.sort_unstable();
    outer
}

#[cfg(test)]
mod tests;
