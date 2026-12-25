//! The index and the ground beside it, answering a query as one.
//!
//! Two sources that share a volume must not share a row, or a file is found and counted twice. Which one
//! answers for what the index has under an uncovered folder depends on how much of the folder is here:
//!
//! - **All of it**: the folder was read since, so what was found is the truth, and the index's rows in it
//!   are left out. A row for a file that's gone goes with them.
//! - **Some of it**: the index keeps its rows, and the ones found again are left out here instead.
//!
//! The folder's own row is the index's either way, when it has one.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::entry::TagRef;
use cmdr_fs::path_hash::hash_path;
use cmdr_search::arena::reconstruct_path_from_index;
use cmdr_search::matcher::{AskedTags, Candidate, CompiledQuery, Evaluator};
use cmdr_search::{ARENA_ROOT_ID, RowSet};

use super::Ground;
use super::folders::is_under;
use super::plan::{Piece, Plan};
use super::rows::{FolderSizes, index_path, row_at, with_ancestors};
use crate::search::NameRules;
use crate::search::context::SearchContext;
use crate::search::disk_tags;
use crate::search::index::SearchIndex;
use crate::search::index_source::IndexSource;
use crate::search::seam::{CoveredHalf, DirSizeSource, SearchError, SearchRows, SourceError, search_covered};
use crate::search::types::SearchQuery;
use crate::search::volumes::LoadedVolume;
use cmdr_index::ROOT_VOLUME_ID;

/// Everything that can be said for a query without reading a folder.
pub(in crate::search) struct Answer {
    /// The rows, or `None` when neither the index nor memory has any of the scope.
    pub(in crate::search) half: Option<CoveredHalf>,
    /// The hashes of the paths the index answered for in folders that are still being read, so what the
    /// read finds again isn't reported again.
    pub(in crate::search) answered: HashSet<u64>,
}

/// Answer `query` from the index and from what `plan` found in memory.
///
/// `scope` is the query's scope as the index source takes it.
pub(in crate::search) fn answer(
    query: &SearchQuery,
    scope: &[(String, String)],
    loaded: Option<&LoadedVolume>,
    plan: &Plan,
    ctx: &SearchContext<'_>,
) -> Result<Answer, SearchError> {
    let mut parts = Parts::default();
    let mut answered = HashSet::new();
    let mut in_index = RowSet::default();
    let mut resized = Vec::new();

    for piece in &plan.pieces {
        let all = piece.all();
        for part in &all {
            parts.add(part);
        }
        // What's inside another piece is the outer one's row.
        for part in &all[1..] {
            parts.leave_out(part, part.row);
        }
        let Some(loaded) = loaded else { continue };
        let arena = &loaded.index;
        let Some(row) = index_row(loaded, &piece.path) else {
            continue;
        };
        parts.leave_out(piece, piece.row);
        if piece.complete {
            for below in arena.subtree_rows(&HashSet::from([arena.id(row)])) {
                if below != row {
                    in_index.insert(below);
                }
            }
            resized.push((row, piece));
        } else {
            for part in all {
                if let Some(row) = index_row(loaded, &part.path) {
                    parts.leave_out_what_is_in(part, arena, row);
                }
            }
        }
    }
    for folder in plan.followed.iter().flat_map(|followed| &followed.roots) {
        // A folder a stopped read named and didn't list: its own row is in that read's piece.
        let is_inside = |piece: &Piece| *folder != piece.path && is_under(folder, &piece.path);
        if plan.pieces.iter().any(is_inside) {
            answered.insert(hash_path(folder));
        }
    }
    if let Some(loaded) = loaded {
        let root = loaded.mount_root.as_deref();
        for folder in plan.followed.iter().flat_map(|followed| &followed.roots) {
            let Some(row) = index_row(loaded, folder) else {
                continue;
            };
            for row in loaded.index.subtree_rows(&HashSet::from([loaded.index.id(row)])) {
                let path = reconstruct_path_from_index(&loaded.index, loaded.index.id(row));
                answered.insert(match root {
                    None => hash_path(&path),
                    Some(root) if path == "/" => hash_path(root),
                    Some(root) => hash_path(&format!("{}{path}", root.strip_suffix('/').unwrap_or(root))),
                });
            }
        }
    }

    let mut half: Option<CoveredHalf> = None;
    if let Some(loaded) = loaded {
        let source = BesideGround {
            index: IndexSource(loaded),
            left_out: in_index,
            resized,
            sizes: OnceCell::new(),
        };
        let mut answer = search_covered(&source, &source, query, scope, ctx)?;
        // A folder the index has never heard of isn't unknown once memory has it.
        answer.unresolved_scopes.retain(|unresolved| {
            let canonical = scope.iter().find(|(written, _)| written == unresolved);
            !canonical.is_some_and(|(_, canonical)| plan.holds(canonical))
        });
        half = Some(answer);
    }
    let prefix = loaded.and_then(|loaded| loaded.mount_root.as_deref());
    for part in &parts.0 {
        let prefix = prefix.or(part.ground.mount_root.as_deref()).unwrap_or("");
        let found = part.answer(query, ctx)?;
        half = Some(match half {
            Some(half) => half.merge(found, query, prefix, ctx),
            None => found,
        });
    }
    Ok(Answer { half, answered })
}

/// The index's row for the folder at an absolute path.
fn index_row(loaded: &LoadedVolume, path: &str) -> Option<usize> {
    row_at(&loaded.index, &index_path(path, loaded.mount_root.as_deref())?)
}

// ── What one read answers ────────────────────────────────────────────

/// The reads a plan answers from, each with every folder it answers for.
#[derive(Default)]
struct Parts(Vec<Part>);

struct Part {
    ground: Arc<Ground>,
    arena: Arc<SearchIndex>,
    /// The rows of the folders it answers for.
    roots: Vec<usize>,
    left_out: RowSet,
    /// What later reads found in folders this one was stopped short of, by their rows here.
    more: Vec<(usize, u64)>,
}

impl Parts {
    fn of(&mut self, piece: &Piece) -> &mut Part {
        let at = self.0.iter().position(|part| Arc::ptr_eq(&part.arena, &piece.arena));
        let at = at.unwrap_or_else(|| {
            self.0.push(Part {
                ground: Arc::clone(&piece.ground),
                arena: Arc::clone(&piece.arena),
                roots: Vec::new(),
                left_out: RowSet::default(),
                more: Vec::new(),
            });
            self.0.len() - 1
        });
        &mut self.0[at]
    }

    fn add(&mut self, piece: &Piece) {
        self.of(piece).roots.push(piece.row);
        for (row, inside) in &piece.inside {
            self.of(piece).more.push((*row, held_by(inside)));
        }
    }

    fn leave_out(&mut self, piece: &Piece, row: usize) {
        self.of(piece).left_out.insert(row);
    }

    /// Leave out what the index has too, name by name from the folder both hold down.
    fn leave_out_what_is_in(&mut self, piece: &Piece, index: &SearchIndex, index_row: usize) {
        let fold = NameRules::host().fold;
        let part = self.of(piece);
        let mut folders = vec![(index_row, piece.row)];
        while let Some((theirs, ours)) = folders.pop() {
            let theirs = index.children_of(index.id(theirs));
            if theirs.is_empty() {
                continue;
            }
            let by_name: HashMap<_, usize> = theirs.iter().map(|&row| (fold.apply(index.name(row)), row)).collect();
            for ours in part.arena.children_of(part.arena.id(ours)) {
                if let Some(&theirs) = by_name.get(&fold.apply(part.arena.name(ours))) {
                    part.left_out.insert(ours);
                    folders.push((theirs, ours));
                }
            }
        }
    }
}

/// Everything found in a piece, bytes.
fn held_by(piece: &Piece) -> u64 {
    let own = piece.ground.folder_sizes(&piece.arena).of(piece.row);
    piece
        .inside
        .iter()
        .map(|(_, inside)| held_by(inside))
        .fold(own, u64::saturating_add)
}

impl Part {
    /// The absolute path of one of its entries.
    fn path_of(&self, id: i64) -> String {
        let prefix = self.ground.mount_root.as_deref().unwrap_or("");
        let below = reconstruct_path_from_index(&self.arena, id);
        match below.as_str() {
            "/" if !prefix.is_empty() => prefix.to_string(),
            _ => format!("{}{below}", prefix.strip_suffix('/').unwrap_or(prefix)),
        }
    }

    fn answer(&self, query: &SearchQuery, ctx: &SearchContext<'_>) -> Result<CoveredHalf, SearchError> {
        let root = self.ground.mount_root.clone();
        let prefix = root.as_deref().unwrap_or("");
        // Everything the read holds is the usual question (the same folder again), and scanning it all is
        // cheaper than collecting the rows below its roots first.
        let mut left_out = self.left_out.clone();
        let above = self.ground.all_but(&self.arena, &self.roots);
        for &row in above.iter().flatten() {
            left_out.insert(row);
        }
        let roots = if above.is_some() { &[][..] } else { &self.roots };
        let folders: Vec<(String, String)> = roots
            .iter()
            .map(|&row| {
                let path = self.path_of(self.arena.id(row));
                (path.clone(), path)
            })
            .collect();
        let source = GroundSource {
            prefix,
            sizes: OnceCell::new(),
            left_out,
            part: self,
        };
        let mut half = search_covered(&source, &source, query, &folders, ctx)?;
        if self.ground.volume_id == ROOT_VOLUME_ID {
            leave_out_what_went(&mut half);
        }
        for entry in &mut half.entries {
            // The ids are this arena's own, and nothing may look one up in the index.
            entry.entry_id = 0;
        }
        half.unresolved_scopes.clear();
        Ok(half)
    }
}

/// A read's rows as a search source.
struct GroundSource<'a> {
    part: &'a Part,
    left_out: RowSet,
    prefix: &'a str,
    sizes: OnceCell<Arc<FolderSizes>>,
}

impl GroundSource<'_> {
    /// What each folder holds, with what other reads found in it. Added up only for a query that asks.
    fn sizes(&self) -> &FolderSizes {
        self.sizes.get_or_init(|| {
            let sizes = self.part.ground.folder_sizes(&self.part.arena);
            if self.part.more.is_empty() {
                return sizes;
            }
            let mut sizes = (*sizes).clone();
            for &(row, more) in &self.part.more {
                sizes.add(&self.part.arena, row, more);
            }
            Arc::new(sizes)
        })
    }
}

impl SearchRows for GroundSource<'_> {
    fn arena(&self) -> &SearchIndex {
        &self.part.arena
    }

    fn path_prefix(&self) -> &str {
        self.prefix
    }

    fn resolve_scope(&self, index_paths: &[&str]) -> Result<Vec<Option<i64>>, SourceError> {
        Ok(index_paths
            .iter()
            .map(|path| row_at(&self.part.arena, path).map(|row| self.part.arena.id(row)))
            .collect())
    }

    fn left_out(&self) -> Option<&RowSet> {
        Some(&self.left_out)
    }

    /// Read off the disk now, for the entries whose name, type, and dates already match: a read
    /// doesn't note tags.
    fn tagged(&self, query: &SearchQuery) -> Result<HashSet<i64>, SourceError> {
        let arena = &self.part.arena;
        let Some(asked) = AskedTags::of(query) else {
            return Ok(HashSet::new());
        };
        // A query that won't compile says why in the search itself, which compiles it again.
        let Ok(compiled) = CompiledQuery::compile(query, Evaluator::LiveWalk, &NameRules::host()) else {
            return Ok(HashSet::new());
        };
        let matching: Vec<i64> = (0..arena.len())
            .filter(|&row| !self.left_out.contains(row))
            .filter(|&row| {
                compiled.matches(&Candidate {
                    name: arena.name(row),
                    is_directory: arena.is_directory(row),
                    size: arena.size(row),
                    modified_at: arena.modified_at(row),
                })
            })
            .map(|row| arena.id(row))
            .collect();
        let tags = self.tags_of(&matching)?;
        let tagged = matching.into_iter().zip(tags).filter(|(_, tags)| asked.pass(tags));
        Ok(tagged.map(|(id, _)| id).collect())
    }

    fn tags_of(&self, ids: &[i64]) -> Result<Vec<Vec<TagRef>>, SourceError> {
        if !disk_tags::has_tags_on_disk(&self.part.ground.volume_id) {
            return Ok(vec![Vec::new(); ids.len()]);
        }
        let paths: Vec<String> = ids.iter().map(|&id| self.part.path_of(id)).collect();
        Ok(disk_tags::read_all(&paths))
    }
}

impl DirSizeSource for GroundSource<'_> {
    fn in_range(&self, min: Option<u64>, max: Option<u64>) -> Result<HashMap<i64, u64>, SourceError> {
        let arena = &self.part.arena;
        let sizes = self.sizes();
        Ok((0..arena.len())
            .filter(|&row| arena.is_directory(row))
            .map(|row| (arena.id(row), sizes.of(row)))
            .filter(|(_, size)| fits(*size, min, max))
            .collect())
    }

    fn of(&self, ids: &[i64]) -> Result<Vec<Option<u64>>, SourceError> {
        let sizes = self.sizes();
        Ok(ids
            .iter()
            .map(|id| self.part.arena.index_of_id(*id).map(|row| sizes.of(row)))
            .collect())
    }
}

fn fits(size: u64, min: Option<u64>, max: Option<u64>) -> bool {
    min.is_none_or(|min| size >= min) && max.is_none_or(|max| size <= max)
}

/// Drop the rows of files that aren't there any more.
///
/// For the boot disk alone, where the index follows changes and its arena is read again every half
/// minute, so a file that went stops being found; nothing else follows a read's folders. Other drives'
/// arenas stay as they were loaded, and so does what was read there.
fn leave_out_what_went(half: &mut CoveredHalf) {
    /// Plenty for a whole pane of rows on a local disk. A folder that hangs costs this once, and then the
    /// rows stand as they were found.
    const LOOKS_FOR: Duration = Duration::from_millis(300);
    if half.entries.is_empty() {
        return;
    }
    let paths: Vec<_> = half
        .entries
        .iter()
        .map(|entry| crate::app_text::native(&entry.path))
        .collect();
    let (answer, gone) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("search-still-there".into())
        .spawn(move || {
            let gone: Vec<bool> = paths
                .iter()
                .map(|path| {
                    path.as_ref().is_some_and(|path| {
                        std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                    })
                })
                .collect();
            // Nobody listens any more when it took too long.
            let _ = answer.send(gone);
        });
    if spawned.is_err() {
        return;
    }
    let Ok(gone) = gone.recv_timeout(LOOKS_FOR) else {
        return;
    };
    let before = half.entries.len();
    let mut gone = gone.into_iter();
    half.entries.retain(|_| !gone.next().unwrap_or(false));
    half.total = half.total.saturating_sub((before - half.entries.len()) as u32);
}

// ── The index beside it ──────────────────────────────────────────────

/// The index, without the rows a read has since found better, and with folder sizes that count what the
/// index has never listed.
struct BesideGround<'a> {
    index: IndexSource<'a>,
    left_out: RowSet,
    /// The folders read whole since, by their rows in the index.
    resized: Vec<(usize, &'a Piece)>,
    sizes: OnceCell<Result<HashMap<i64, u64>, SourceError>>,
}

impl BesideGround<'_> {
    /// The new size of each folder that was read, and of those above it. Asked only for a query that
    /// needs folder sizes.
    fn sizes(&self) -> Result<&HashMap<i64, u64>, SourceError> {
        let sizes = self.sizes.get_or_init(|| {
            let arena = self.index.arena();
            let ids: Vec<i64> = self.resized.iter().map(|(row, _)| arena.id(*row)).collect();
            // Signed: a folder can hold less than the index remembers.
            let mut more: HashMap<i64, i64> = HashMap::new();
            for (&(row, piece), before) in self.resized.iter().zip(self.index.of(&ids)?) {
                let added = held_by(piece) as i64 - before.unwrap_or(0) as i64;
                for row in with_ancestors(arena, row) {
                    *more.entry(arena.id(row)).or_default() += added;
                }
            }
            let ids: Vec<i64> = more.keys().copied().filter(|id| *id != ARENA_ROOT_ID).collect();
            let before = self.index.of(&ids)?;
            Ok(ids
                .iter()
                .zip(before)
                .map(|(id, before)| (*id, before.unwrap_or(0).saturating_add_signed(more[id])))
                .collect())
        });
        sizes.as_ref().map_err(Clone::clone)
    }
}

impl SearchRows for BesideGround<'_> {
    fn arena(&self) -> &SearchIndex {
        self.index.arena()
    }

    fn path_prefix(&self) -> &str {
        self.index.path_prefix()
    }

    fn resolve_scope(&self, index_paths: &[&str]) -> Result<Vec<Option<i64>>, SourceError> {
        self.index.resolve_scope(index_paths)
    }

    fn left_out(&self) -> Option<&RowSet> {
        (!self.resized.is_empty()).then_some(&self.left_out)
    }

    fn tagged(&self, query: &SearchQuery) -> Result<HashSet<i64>, SourceError> {
        self.index.tagged(query)
    }

    fn tags_of(&self, ids: &[i64]) -> Result<Vec<Vec<TagRef>>, SourceError> {
        self.index.tags_of(ids)
    }
}

impl DirSizeSource for BesideGround<'_> {
    fn in_range(&self, min: Option<u64>, max: Option<u64>) -> Result<HashMap<i64, u64>, SourceError> {
        let mut found = self.index.in_range(min, max)?;
        if !self.resized.is_empty() {
            for (&id, &size) in self.sizes()? {
                if fits(size, min, max) {
                    found.insert(id, size);
                } else {
                    found.remove(&id);
                }
            }
        }
        Ok(found)
    }

    fn of(&self, ids: &[i64]) -> Result<Vec<Option<u64>>, SourceError> {
        let mut found = self.index.of(ids)?;
        if !self.resized.is_empty() {
            let sizes = self.sizes()?;
            for (id, size) in ids.iter().zip(&mut found) {
                if let Some(new) = sizes.get(id) {
                    *size = Some(*new);
                }
            }
        }
        Ok(found)
    }
}
