//! What an agent's move by COPY leaves in its old place, told before it starts (#2276).
//!
//! A move that renames takes a folder whole, so its question asks about the private data in it
//! (`crate::carried_protected`). A move that copies and then deletes (between two volumes or
//! disks, or inside one whose renames copy) never takes that data along, whatever anyone agrees
//! to: the rest moves, and the folder ends up in two places. So the question says what stays.
//!
//! ❗ This is information, ❌ never permission: nothing here reaches the engine, which judges each
//! entry again as it walks (`transfer/volume/merge.rs`, `scan.rs`). The judgment is the same one
//! (`AgreedGround::keeps_out`, [`ProtectedEntries`]), with the answers the move would start
//! with, so the question names exactly what stays.
//!
//! Finding it means listing the folder, on S3 in billed requests and on a slow server in time a
//! person waits for. So the walk has [`WalkLimits`] and looks near the top first, and one that
//! hits them says so ([`LeftBehind::complete`]).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::deadline::timeout_detached_typed;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{EntryKind, RenameWork, Volume, VolumeError, VolumeId};
use tokio_util::sync::CancellationToken;

use crate::host::ProtectedEntries;
use crate::protected_check::{self, Verdict};
use crate::reversibility::TransferShape;
use crate::transfer::volume::{ListedName, listed_path};
use crate::types::{ClashAnswer, SKIP_LIST_CAP, SkipCause, SkippedItem, SkippedItems, StartAnswers};

/// What an agent's move would leave where it is, as far as a bounded look could tell. ❌ No
/// `Default`: "nothing stays" is a claim, made by name ([`LeftBehind::nothing`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftBehind {
    /// The entries that stay, by path (the first of them named, all of them counted): a private
    /// one, one that would land in protected ground nobody agreed to, or a link. A folder that
    /// stays whole is one entry. ❌ Not what a taken name keeps: that's the clash answer's.
    pub left: SkippedItems,
    /// Whether the look covered everything. `false`: more may stay than `left` says, since there
    /// was too much to list, or something couldn't be read.
    pub complete: bool,
}

impl LeftBehind {
    /// Everything moves.
    #[must_use]
    pub fn nothing() -> Self {
        Self {
            left: SkippedItems::default(),
            complete: true,
        }
    }

    /// Whether there's nothing to tell: it looked everywhere, and everything moves.
    #[must_use]
    pub fn is_nothing(&self) -> bool {
        self.complete && self.left.total == 0
    }
}

/// How far the look goes before it says "may": a person waits for it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WalkLimits {
    /// Listed entries, past which no further folder is opened. Ten S3 listing requests.
    pub(crate) entries: usize,
    /// How long the whole look may take.
    pub(crate) time: Duration,
}

impl Default for WalkLimits {
    fn default() -> Self {
        Self {
            entries: 10_000,
            time: Duration::from_secs(3),
        }
    }
}

/// A folder still to list, and where its entries would land.
struct Folder {
    at: AppPathBuf,
    lands: AppPathBuf,
    /// The move makes the landing folder, so nothing in it merges into what was there.
    made_here: bool,
}

/// What's at a landing now.
enum Landing {
    Free,
    Folder,
    Taken,
    Unknown,
}

/// The look in progress, shared with the caller so a timeout keeps what it found.
struct Look {
    source: Arc<dyn Volume>,
    dest: Arc<dyn Volume>,
    protected: Arc<dyn ProtectedEntries>,
    answers: StartAnswers,
    /// Folders merge into same-named ones on this move.
    merges: bool,
    /// Links inside a folder stay, and a picked one is followed (the volume engine; the native one
    /// lands them all as links).
    links_stay: bool,
    entries: usize,
    cancel: CancellationToken,
    found: Mutex<Vec<SkippedItem>>,
}

impl Look {
    /// Walks every source, nearest entries first. `true` when it covered them all.
    async fn walk(&self, sources: &[AppPathBuf], dest_path: &AppPath) -> bool {
        let mut covered = true;
        let mut listed = 0;
        let mut waiting = VecDeque::new();
        for source in sources {
            match self.top_level(source, dest_path).await {
                Ok(Some(folder)) => waiting.push_back(folder),
                Ok(None) => {}
                Err(_) => covered = false,
            }
        }
        while let Some(folder) = waiting.pop_front() {
            if listed >= self.entries || self.cancel.is_cancelled() {
                return false;
            }
            let Ok(entries) = self.list(&folder.at).await else {
                // What it holds is anyone's guess, and the rest is still worth a look.
                covered = false;
                continue;
            };
            listed += entries.len();
            for entry in &entries {
                match self.judge(entry, &folder).await {
                    Ok(Some(inside)) => waiting.push_back(inside),
                    Ok(None) => {}
                    Err(_) => covered = false,
                }
            }
        }
        covered
    }

    /// A picked item to look inside: a folder that moves, or a link to one where the engine takes a
    /// picked link as what it points to (the volume engine, `links_stay`; the native one lands the
    /// link). `None` for anything else, and for a folder its taken name keeps whole.
    async fn top_level(&self, source: &AppPath, dest_path: &AppPath) -> Result<Option<Folder>, VolumeError> {
        let holds_more = match self.source.entry_kind(source).await? {
            EntryKind::Directory => true,
            // What the pane shows it as, ❌ never `is_directory`, which calls a local link no folder.
            EntryKind::Symlink => self.links_stay && self.source.get_metadata(source).await?.is_directory,
            EntryKind::File => false,
        };
        if !holds_more {
            return Ok(None);
        }
        let Some(name) = source.file_name() else {
            return Ok(None);
        };
        self.descend(source.to_owned(), &name.wire(), dest_path, false).await
    }

    /// The folder at `at`, called `name`, that would land in `into`; `None` when its taken name
    /// keeps all of it, which the clash answer says.
    async fn descend(
        &self,
        at: AppPathBuf,
        name: &str,
        into: &AppPath,
        made_here: bool,
    ) -> Result<Option<Folder>, VolumeError> {
        let lands = ListedName::new(name)?.under(into)?;
        let folder = |lands, made_here| Some(Folder { at, lands, made_here });
        if made_here {
            return Ok(folder(lands, true));
        }
        Ok(match self.landing(&lands).await {
            Landing::Free => folder(lands, true),
            Landing::Folder if self.merges => folder(lands, false),
            Landing::Folder => None,
            Landing::Taken => match self.answers.on_clash {
                ClashAnswer::Skip => None,
                // Beside the taken one: the number doesn't matter to any rule.
                ClashAnswer::KeepBoth => folder(ListedName::new(&format!("{name} (1)"))?.under(into)?, true),
            },
            Landing::Unknown => return Err(VolumeError::NotFound(lands.wire().into_owned())),
        })
    }

    async fn landing(&self, lands: &AppPath) -> Landing {
        match self.dest.entry_kind(lands).await {
            Ok(EntryKind::Directory) => Landing::Folder,
            Ok(EntryKind::File | EntryKind::Symlink) => Landing::Taken,
            Err(VolumeError::NotFound(_)) => Landing::Free,
            Err(_) => Landing::Unknown,
        }
    }

    /// Lists `dir` the way the move's own walk will.
    async fn list(&self, dir: &AppPath) -> Result<Vec<FileEntry>, VolumeError> {
        let mut entries = match self.source.local_path() {
            // A local disk's `._` sidecars travel with their owners.
            Some(_) => self.source.list_directory_as_source(dir).await?,
            // Everywhere else the same listing, but one a timeout can stop.
            None => {
                self.source
                    .list_directory_with_cancel(dir, None, Some(&self.cancel))
                    .await?
            }
        };
        if self.links_stay {
            crate::hidden_links::mark_every_hidden_link(self.source.as_ref(), &mut entries).await?;
        }
        Ok(entries)
    }

    /// Notes `entry` when it stays, else answers it as a folder to look inside.
    async fn judge(&self, entry: &FileEntry, folder: &Folder) -> Result<Option<Folder>, VolumeError> {
        let is_folder = entry.is_directory && !entry.is_symlink;
        let at = listed_path(entry)?.into_owned();
        let name = entry.name.wire();
        // A name the landing folder can't hold stays out, as the walk's own check has it.
        let landing = ListedName::new(&name)
            .map_err(VolumeError::from)
            .and_then(|name| name.under(&folder.lands))
            .ok();
        let verdict = protected_check::judge(
            &*self.protected,
            &at,
            is_folder,
            landing.as_deref(),
            |landing, grounds| self.answers.agreed.keeps_out(landing, grounds, || !folder.made_here),
        );
        match verdict {
            Verdict::Goes => {}
            Verdict::StaysOut => {
                self.note(&at, SkipCause::Protected);
                return Ok(None);
            }
            // The move will wait for an answer; this look can't.
            Verdict::CantTell { at, why, .. } => return Err(protected_check::no_answer(&at, why)),
        }
        if entry.is_symlink && self.links_stay {
            self.note(&at, SkipCause::Link);
            return Ok(None);
        }
        if !is_folder {
            return Ok(None);
        }
        self.descend(at, &name, &folder.lands, folder.made_here).await
    }

    fn note(&self, at: &AppPath, reason: SkipCause) {
        self.found.lock_ignore_poison().push(SkippedItem {
            path: at.wire().into_owned(),
            reason,
            whole_folder: false,
            files_inside: None,
        });
    }

    fn told(&self, complete: bool) -> LeftBehind {
        let mut items = std::mem::take(&mut *self.found.lock_ignore_poison());
        items.sort_by(|a, b| a.path.cmp(&b.path));
        let total = items.len() as u64;
        items.truncate(SKIP_LIST_CAP);
        LeftBehind {
            left: SkippedItems {
                items,
                total,
                ..SkippedItems::default()
            },
            complete,
        }
    }
}

impl crate::Operations {
    /// What an agent's move of `sources` into `destination` (volume id and path), started with
    /// `answers`, would leave where it is ([`LeftBehind`]). `None` where a move leaves nothing by
    /// rule: one that renames takes a folder whole ([`Self::protected_a_move_carries`] is that
    /// one's question), and a host that protects nothing.
    ///
    /// Never fails: what it can't find out in time, or at all, it says so. ❗ For a question or an
    /// answer to show, ❌ never a permission: a yes to it lets nothing through.
    pub async fn a_move_leaves_behind(
        &self,
        source_volume_id: &VolumeId,
        sources: &[AppPathBuf],
        destination: (&VolumeId, &str),
        answers: &StartAnswers,
        cancel: &CancellationToken,
    ) -> Option<LeftBehind> {
        self.left_behind_within(
            source_volume_id,
            sources,
            destination,
            answers,
            &WalkLimits::default(),
            cancel,
        )
        .await
    }

    /// [`Self::a_move_leaves_behind`] within `limits`.
    pub(crate) async fn left_behind_within(
        &self,
        source_volume_id: &VolumeId,
        sources: &[AppPathBuf],
        (dest_volume_id, dest_path): (&VolumeId, &str),
        answers: &StartAnswers,
        limits: &WalkLimits,
        cancel: &CancellationToken,
    ) -> Option<LeftBehind> {
        let unknown = LeftBehind {
            complete: false,
            ..LeftBehind::nothing()
        };
        let protected = self.host().protected_entries().cloned()?;
        let (Ok((source, _)), Ok(destination)) = (
            self.one_source_volume(source_volume_id, sources).await,
            self.resolve_destination(dest_volume_id, dest_path.to_string()).await,
        ) else {
            return Some(unknown);
        };
        let shape = self
            .move_shape(&source, &destination.volume, sources, &destination.path)
            .await;
        let sources: Vec<AppPathBuf> = sources.iter().map(|path| crate::wire_paths::start_key(path)).collect();
        if shape == TransferShape::MoveRenaming {
            match copies(source.as_ref(), &sources).await {
                Ok(true) => {}
                Ok(false) => return None,
                Err(_) => return Some(unknown),
            }
        }
        let cancel = cancel.child_token();
        let look = Arc::new(Look {
            merges: shape == TransferShape::MoveCrossVolume || !answers.skips_folder_merges,
            links_stay: shape != TransferShape::MoveStaged,
            source,
            dest: destination.volume,
            protected,
            answers: answers.clone(),
            entries: limits.entries,
            cancel: cancel.clone(),
            found: Mutex::default(),
        });
        let dest_path = crate::wire_paths::start_key(&destination.path);
        let walking = Arc::clone(&look);
        // Detached on a timeout, ❌ never dropped mid-request (a phone's transfer would wedge); the
        // token below ends it at its next one.
        let covered = timeout_detached_typed(limits.time, || (), |_| (), async move {
            Ok::<bool, ()>(walking.walk(&sources, &dest_path).await)
        })
        .await;
        cancel.cancel();
        Some(look.told(covered.unwrap_or(false)))
    }
}

/// Whether a move inside `volume` copies: one source whose rename does sends them all that way
/// (`transfer/volume/move_same.rs::moves_by_copy`).
async fn copies(volume: &dyn Volume, sources: &[AppPathBuf]) -> Result<bool, VolumeError> {
    let mut unread = None;
    for source in sources {
        match volume.rename_work(source).await {
            Ok(RenameWork::CopyThenDelete) => return Ok(true),
            Ok(RenameWork::OneCall) => {}
            Err(e) => unread = Some(e),
        }
    }
    unread.map_or(Ok(false), Err)
}

#[cfg(test)]
#[path = "left_behind_tests.rs"]
mod tests;
