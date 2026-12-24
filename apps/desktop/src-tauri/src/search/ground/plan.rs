//! Where the answer for each uncovered folder comes from.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, LazyLock, Mutex};

use cmdr_index::GroundRoot;
use cmdr_search::arena::reconstruct_path_from_index;

use super::folders::{Folders, is_under, outermost};
use super::{Following, Ground, GroundNews, grounds_of, start};
use crate::file_system::volume::drive_release::{self, Gated, StartKind};
use crate::ignore_poison::IgnorePoison;
use crate::search::index::SearchIndex;
use crate::search::live::UnreadableGround;

/// How much news may queue for a run. Small: each piece carries a whole batch.
const NEWS_QUEUE_DEPTH: usize = 4;

/// One folder a read answers for, or part of what's in it.
pub(super) struct Piece {
    pub(super) ground: Arc<Ground>,
    /// What the read held when this was planned.
    pub(super) arena: Arc<SearchIndex>,
    /// The folder's row there.
    pub(super) row: usize,
    /// Its absolute path.
    pub(super) path: String,
    /// Whether everything in it is here, in this piece and the ones inside it.
    pub(super) complete: bool,
    /// What an earlier read was stopped short of and a later one has, by the row it has here.
    pub(super) inside: Vec<(usize, Piece)>,
}

impl Piece {
    /// This piece and every one inside it.
    pub(super) fn all(&self) -> Vec<&Piece> {
        let mut all = vec![self];
        let mut at = 0;
        while at < all.len() {
            all.extend(all[at].inside.iter().map(|(_, piece)| piece));
            at += 1;
        }
        all
    }
}

/// A read a run takes entries from while it goes on.
pub(in crate::search) struct Followed {
    pub(in crate::search) ground: Arc<Ground>,
    /// The folders the run wants from it.
    pub(in crate::search) roots: Vec<String>,
    /// What it held when the run joined, all of it before the first news.
    as_of: Arc<SearchIndex>,
    _place: Following,
}

/// Where a search's uncovered folders are answered from.
#[derive(Default)]
pub(in crate::search) struct Plan {
    /// What's in memory, by the folder it answers for.
    pub(super) pieces: Vec<Piece>,
    /// Reads going on, by their number in the news.
    pub(in crate::search) followed: Vec<Followed>,
    /// Folders nobody answers for, or only partly.
    pub(in crate::search) unanswered: Vec<String>,
    /// Folders inside the ones being read that memory has already answered for.
    pub(in crate::search) passed_over: Vec<String>,
    /// Whether the volume wouldn't be read. Those folders are in [`unanswered`](Self::unanswered).
    pub(in crate::search) refused: bool,
    news: Option<Receiver<GroundNews>>,
}

impl Plan {
    /// The news of every followed read.
    pub(in crate::search) fn take_news(&mut self) -> Option<Receiver<GroundNews>> {
        self.news.take()
    }

    /// Whether memory has all of the folder at `path`. ❌ Some of it isn't enough to call it searched.
    pub(in crate::search) fn holds(&self, path: &str) -> bool {
        self.pieces
            .iter()
            .any(|piece| piece.complete && is_under(path, &piece.path))
    }

    /// Whether memory answers for anything.
    pub(in crate::search) fn has_pieces(&self) -> bool {
        !self.pieces.is_empty()
    }

    /// The folders in what memory answers for that nobody could or would read.
    pub(in crate::search) fn unread(&self) -> UnreadableGround {
        let mut unread = UnreadableGround::default();
        // By read, since a stopped one and the one after it can have thousands of pieces between them.
        let mut by_read: Vec<(&Arc<Ground>, Vec<String>)> = Vec::new();
        for piece in self.pieces.iter().flat_map(Piece::all) {
            match by_read
                .iter_mut()
                .find(|(ground, _)| Arc::ptr_eq(ground, &piece.ground))
            {
                Some((_, folders)) => folders.push(piece.path.clone()),
                None => by_read.push((&piece.ground, vec![piece.path.clone()])),
            }
        }
        for (ground, folders) in by_read {
            add_unread(&mut unread, ground.unread_under(&Folders::of(&folders)));
        }
        unread
    }
}

/// Put `more` into `ground`, cause by cause.
pub(in crate::search) fn add_unread(ground: &mut UnreadableGround, more: UnreadableGround) {
    ground.permission_denied.extend(more.permission_denied);
    ground.off_limits.extend(more.off_limits);
    ground.declined.extend(more.declined);
    ground.abandoned.extend(more.abandoned);
}

/// One search at a time may decide what to read of a volume, or two that ask together would each start
/// the same read. The table's own lock is too short for it: starting a read can ask a slow mount first.
fn one_at_a_time(volume_id: &str) -> Arc<Mutex<()>> {
    static GATES: LazyLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = LazyLock::new(Default::default);
    GATES
        .lock_ignore_poison()
        .entry(volume_id.to_string())
        .or_default()
        .clone()
}

/// What memory has for `frontier`, the folders a volume's index doesn't cover. Nothing is read, and a
/// read that's going on is taken as far as it has come.
pub(in crate::search) fn from_memory(volume_id: &str, frontier: &[String]) -> Plan {
    let grounds = grounds_of(volume_id);
    let mut plan = Plan::default();
    if grounds.is_empty() {
        plan.unanswered = frontier.to_vec();
        return plan;
    }
    let mut placing = Placing {
        grounds,
        joining: None,
        to_read: Vec::new(),
        followed: Vec::new(),
    };
    for root in outermost(frontier) {
        match placing.place(&root) {
            Placed::Here(piece) => {
                if !piece.complete {
                    plan.unanswered.push(root);
                }
                plan.pieces.push(piece);
            }
            Placed::Coming | Placed::Nowhere => {
                plan.pieces.extend(placing.within(&root));
                plan.unanswered.push(root);
            }
        }
    }
    plan
}

/// The same, with a read for whatever memory hasn't got: joined where one is on it already, and started
/// for the rest. `is_known` says which folders the index has a row for.
pub(in crate::search) fn with_reads(
    volume_id: &str,
    mount_root: Option<String>,
    frontier: &[String],
    is_known: impl Fn(&str) -> bool,
) -> Plan {
    let gate = one_at_a_time(volume_id);
    let _deciding = gate.lock_ignore_poison();
    let (sender, news) = sync_channel(NEWS_QUEUE_DEPTH);
    let mut placing = Placing {
        grounds: grounds_of(volume_id),
        joining: Some(sender.clone()),
        to_read: Vec::new(),
        followed: Vec::new(),
    };
    let mut plan = Plan::default();
    for root in outermost(frontier) {
        match placing.place(&root) {
            Placed::Here(piece) => {
                if !piece.complete {
                    plan.unanswered.push(root);
                }
                plan.pieces.push(piece);
            }
            Placed::Coming => plan.unanswered.push(root),
            Placed::Nowhere => {
                // What a search of a folder in here found is shown at once, and passed over when this read
                // comes by. Only where it has everything: a folder half read is better read again.
                let whole = placing.within(&root).into_iter().filter(|piece| piece.complete);
                for piece in whole {
                    plan.passed_over.push(piece.path.clone());
                    plan.pieces.push(piece);
                }
                plan.unanswered.push(root.clone());
                placing.to_read.push(GroundRoot {
                    known: is_known(&root),
                    path: root,
                });
            }
        }
    }

    let roots = std::mem::take(&mut placing.to_read);
    if !roots.is_empty() {
        let paths = roots.iter().map(|root| root.path.clone()).collect();
        let tag = placing.followed.len();
        // Through the drive-release gate: a drive an unmount is taking down is owed no read.
        let started = drive_release::gate().start_blocking(volume_id, StartKind::SearchCover, || {
            start(volume_id, mount_root, roots, tag, sender)
        });
        match started {
            Gated::Ran(Ok(place)) => placing.followed.push(Followed {
                ground: Arc::clone(&place.ground),
                roots: paths,
                as_of: Arc::new(SearchIndex::empty()),
                _place: place,
            }),
            Gated::Ran(Err(e)) => {
                // Not mounted, or in the middle of a scan that lists the same folders.
                log::warn!("Live search: can't read '{volume_id}': {e}");
                plan.refused = true;
            }
            Gated::Skipped(reason) => {
                log::info!("Live search: not reading '{volume_id}': {reason:?}");
                plan.refused = true;
            }
        }
    }
    plan.followed = placing.followed;
    plan.news = Some(news);
    plan
}

/// Where one folder's answer is.
enum Placed {
    /// In memory, all of it or some.
    Here(Piece),
    /// In a followed read that hasn't got to it.
    Coming,
    /// In no read.
    Nowhere,
}

/// Finding each folder's read, in one look at what there is.
struct Placing {
    /// Oldest first.
    grounds: Vec<Arc<Ground>>,
    /// Where joined reads send their news, or `None` for a search that only takes what's there.
    joining: Option<SyncSender<GroundNews>>,
    /// Folders to read. The ones inside a piece are what a stopped read didn't get to.
    to_read: Vec<GroundRoot>,
    followed: Vec<Followed>,
}

impl Placing {
    /// Where the folder at `path` is. The latest read of it is the one to believe.
    fn place(&mut self, path: &str) -> Placed {
        for at in (0..self.grounds.len()).rev() {
            let ground = Arc::clone(&self.grounds[at]);
            if !ground.roots.hold(path) {
                continue;
            }
            if self.joining.is_some() {
                ground.wait_until_stopped();
                if ground.roots.contain(path)
                    && let Some((arena, at)) = self.join(&ground)
                {
                    self.followed[at].roots.push(path.to_string());
                    return match ground.row_of(&arena, path) {
                        Some(row) => Placed::Here(Piece {
                            ground,
                            arena,
                            row,
                            path: path.to_string(),
                            complete: false,
                            inside: Vec::new(),
                        }),
                        None => Placed::Coming,
                    };
                }
            }
            if let Some(piece) = self.take(ground, path) {
                return Placed::Here(piece);
            }
        }
        Placed::Nowhere
    }

    /// The folders inside `path` that some read has, for a folder none has.
    fn within(&mut self, path: &str) -> Vec<Piece> {
        let inside: Vec<String> = (self.grounds.iter())
            .flat_map(|ground| ground.roots.inside(path))
            .cloned()
            .collect();
        // Looking, not asking: nothing is joined for these, and nothing is left to read for them.
        let joining = self.joining.take();
        let to_read = self.to_read.len();
        let pieces = outermost(&inside)
            .iter()
            .filter_map(|root| match self.place(root) {
                Placed::Here(piece) => Some(piece),
                Placed::Coming | Placed::Nowhere => None,
            })
            .collect();
        self.to_read.truncate(to_read);
        self.joining = joining;
        pieces
    }

    /// Follow `ground` if it still runs: what it holds as of joining, and its number.
    fn join(&mut self, ground: &Arc<Ground>) -> Option<(Arc<SearchIndex>, usize)> {
        let already = |followed: &Followed| Arc::ptr_eq(&followed.ground, ground);
        if let Some(at) = self.followed.iter().position(already) {
            // Later than what this run joined at, so some of it comes as news too. The rows it was shown
            // first are the ones to go by.
            return Some((Arc::clone(&self.followed[at].as_of), at));
        }
        let at = self.followed.len();
        let (as_of, place) = ground.join(at, self.joining.clone()?)?;
        self.followed.push(Followed {
            ground: Arc::clone(ground),
            roots: Vec::new(),
            as_of: Arc::clone(&as_of),
            _place: place,
        });
        Some((as_of, at))
    }

    /// What a read has of a folder without following it, or `None` when it has nothing to go by.
    fn take(&mut self, ground: Arc<Ground>, path: &str) -> Option<Piece> {
        let look = ground.look()?;
        let row = ground.row_of(&look.arena, path)?;
        if !look.arena.is_directory(row) {
            return None;
        }
        let mut piece = Piece {
            ground,
            arena: look.arena,
            row,
            path: path.to_string(),
            complete: true,
            inside: Vec::new(),
        };
        if look.is_whole {
            return Some(piece);
        }
        let missing = piece.ground.missing_under(&piece.arena, piece.arena.id(row));
        if missing.is_empty() {
            return Some(piece);
        }
        // It never listed the folder itself.
        if missing.contains(&piece.arena.id(row)) {
            return None;
        }
        piece.complete = false;
        if !look.is_over {
            // A bigger read, on its way through this folder. A search that waits is better off reading the
            // folder by itself, which is over sooner; one that doesn't takes what there is.
            return self.joining.is_none().then_some(piece);
        }

        // Stopped short, or it gave up on some. What it didn't get to can be in another read, and is
        // otherwise all there is left to read.
        let others: Vec<_> = (self.grounds.iter())
            .filter(|other| !Arc::ptr_eq(other, &piece.ground))
            .cloned()
            .collect();
        let all = std::mem::replace(&mut self.grounds, others);
        piece.complete = true;
        for id in missing {
            let Some(row) = piece.arena.index_of_id(id) else {
                continue;
            };
            let below = path_of(&piece, row);
            match self.place(&below) {
                Placed::Here(inside) => {
                    piece.complete &= inside.complete;
                    piece.inside.push((row, inside));
                }
                Placed::Coming => piece.complete = false,
                Placed::Nowhere => {
                    piece.complete = false;
                    self.to_read.push(GroundRoot {
                        path: below,
                        known: true,
                    });
                }
            }
        }
        self.grounds = all;
        Some(piece)
    }
}

/// A row's absolute path.
pub(super) fn path_of(piece: &Piece, row: usize) -> String {
    let below = reconstruct_path_from_index(&piece.arena, piece.arena.id(row));
    match piece.ground.mount_root.as_deref() {
        None => below,
        Some(root) if below == "/" => root.to_string(),
        Some(root) => format!("{}{below}", root.strip_suffix('/').unwrap_or(root)),
    }
}
