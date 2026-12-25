//! The Scanning phase: what the change will reach, listed through the volume before
//! anything is written, so the totals are honest and a Cancel lands before the first write.
//!
//! A link is counted and never followed, a folder where another drive is mounted (or one an
//! SMB DFS link reaches) is counted and never entered, and a folder the scan can't list (a `000` one) waits: the write phase
//! lists it once its own change has granted access. `DETAILS.md` § "The walk".

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::dir_read::hidden_loops::{Entering, Place};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::metadata::AttributeModelAnswer;
use cmdr_fs::volume::{EntryKind, VolumeError, VolumeId};

use super::skips::{Skip, Verdict, verdict_for};
use super::walk::{Listing, Node, Stop, Walker};
use crate::mounted_walk;
use crate::transfer::volume::{PathRole, failed_path_text, listed_path, map_volume_error};

/// Whether the walk takes a folder it found.
enum Entered {
    /// It does, standing here ([`Node::place`]).
    At(Option<Place>),
    /// It's counted as a skip.
    LeftOut,
}

impl Walker<'_> {
    /// Reads each top-level source (a link is skipped, and so is one on a filesystem where
    /// nothing can change, unread) and lists every folder the change reaches inside,
    /// breadth first. Returns the sources' nodes, in the caller's order.
    pub(super) async fn scan(&mut self, sources: &[(AppPathBuf, AttributeModelAnswer)]) -> Result<Vec<usize>, Stop> {
        let mut roots = Vec::with_capacity(sources.len());
        for (source, answer) in sources {
            self.stop_or_park().await?;
            let AttributeModelAnswer::Available(model) = answer else {
                self.count_skip(Skip::Unavailable);
                continue;
            };
            let state = match self.volume.read_attributes(source).await {
                Ok(state) => state,
                Err(error) => {
                    self.skip_or_stop(verdict_for(error, None), source)?;
                    continue;
                }
            };
            if state.kind == EntryKind::Symlink {
                self.count_skip(Skip::Link);
                continue;
            }
            // The mount called it a folder: the change would land on what it leads to (#2224).
            let place = if state.kind == EntryKind::Directory {
                let runtime = self.state.scope().host().runtime();
                let entering = mounted_walk::enter_selected(self.volume.as_ref(), source, &runtime).await;
                match self.entered(source, entering)? {
                    Entered::At(place) => place,
                    Entered::LeftOut => continue,
                }
            } else {
                None
            };
            let enters = state.kind == EntryKind::Directory && self.inside.is_some();
            roots.push(self.push_node(Node {
                path: source.clone(),
                kind: state.kind,
                scanned_node: state.identity.and_then(|id| id.node_u64()),
                target: true,
                model: *model,
                listing: Listing::NotYet,
                enters,
                place,
            }));
        }

        let mut queue: std::collections::VecDeque<usize> =
            roots.iter().copied().filter(|&i| self.nodes[i].enters).collect();
        while let Some(folder) = queue.pop_front() {
            self.stop_or_park().await?;
            self.list(folder).await?;
            if let Listing::Listed(children) = &self.nodes[folder].listing {
                queue.extend(children.iter().copied().filter(|&child| self.nodes[child].enters));
            }
        }
        self.emit_scan_done();
        Ok(roots)
    }

    /// Lists the folder at node `folder` and adds its children: a link is counted and left,
    /// a mount point counted and never entered. A refused listing leaves `Refused` (the
    /// write phase may list it again after the folder's own change); a filesystem where
    /// nothing can change leaves `Unavailable`. Called by the scan and, for a folder that
    /// couldn't be listed then, by the write phase, whose new items raise the totals.
    pub(super) async fn list(&mut self, folder: usize) -> Result<(), Stop> {
        let path = self.nodes[folder].path.clone();
        let model = match self.volume.attribute_model_at(&path).await {
            AttributeModelAnswer::Available(model) => model,
            AttributeModelAnswer::Unavailable(_) => {
                self.nodes[folder].listing = Listing::Unavailable;
                return Ok(());
            }
        };
        let entries = match self.read_folder(&path).await {
            Ok(entries) => entries,
            Err(error) => {
                match verdict_for(error, None) {
                    Verdict::Skip(_) => self.nodes[folder].listing = Listing::Refused,
                    stop => self.skip_or_stop(stop, &path)?,
                }
                return Ok(());
            }
        };
        let inside = self.inside.expect("only a walk reaching inside lists a folder");
        let marks_links = self.volume.backend_kind().listings_mark_links();
        let here = self.nodes[folder].place.clone();
        let runtime = self.state.scope().host().runtime();
        let mut children = Vec::with_capacity(entries.len());
        for entry in &entries {
            // A row holding a `..` name (a hostile `../x`) stops the operation: walked, it
            // would change something outside the selection.
            let child_path = listed_path(entry)
                .map_err(|e| Stop::Failed(map_volume_error(&failed_path_text(&path), PathRole::Source, e)))?
                .into_owned();
            let Some(kind) = self.kind_of(entry, &child_path, marks_links).await? else {
                continue;
            };
            if kind == EntryKind::Symlink {
                self.count_skip(Skip::Link);
                continue;
            }
            if kind == EntryKind::Directory && self.is_another_drive(&child_path).await? {
                self.count_skip(Skip::OtherDrive);
                continue;
            }
            let place = if kind == EntryKind::Directory {
                let entering = mounted_walk::enter(self.volume.as_ref(), &child_path, here.as_ref(), &runtime).await;
                match self.entered(&child_path, entering)? {
                    Entered::At(place) => place,
                    Entered::LeftOut => continue,
                }
            } else {
                None
            };
            let target = inside.takes(kind);
            children.push(self.push_node(Node {
                path: child_path,
                kind,
                scanned_node: entry.inode,
                target,
                model,
                listing: Listing::NotYet,
                enters: kind == EntryKind::Directory,
                place,
            }));
        }
        self.nodes[folder].listing = Listing::Listed(children);
        self.note_listed(&path);
        Ok(())
    }

    /// What `entering` the folder at `path` came to. A link back up its own path that a share
    /// the OS mounted calls a folder (#2224) is counted as the link it is, and so is a folder
    /// that can't be told from one; one that wouldn't answer is counted by its refusal.
    fn entered(
        &mut self,
        path: &cmdr_fs::app_path::AppPath,
        entering: Result<Entering, VolumeError>,
    ) -> Result<Entered, Stop> {
        match entering {
            Ok(Entering::Into(place)) => return Ok(Entered::At(place)),
            Ok(Entering::LoopsBack | Entering::TooDeep) => self.count_skip(Skip::Link),
            Err(error) => self.skip_or_stop(verdict_for(error, None), path)?,
        }
        Ok(Entered::LeftOut)
    }

    /// Whether the folder at `path` is another drive: one mounted there (the mount table), or
    /// one the volume reaches through it (`Volume::leads_to_another_drive`: an SMB DFS link).
    /// A refused ask answers `true` (counted as another drive), since entering on no evidence
    /// could change one; a volume that left stops the walk.
    async fn is_another_drive(&mut self, path: &cmdr_fs::app_path::AppPath) -> Result<bool, Stop> {
        if crate::mount_boundary::is_a_volume_mount_point(&**self.volume, path, self.state)
            .await
            .map_err(Stop::Failed)?
        {
            return Ok(true);
        }
        match self.volume.leads_to_another_drive(path).await {
            Ok(leads) => Ok(leads),
            Err(error) => match verdict_for(error, None) {
                Verdict::Skip(_) => Ok(true),
                stop => {
                    self.skip_or_stop(stop, path)?;
                    Ok(true)
                }
            },
        }
    }

    /// The folder's rows: a pane's watcher-backed listing when one is open, else the volume's.
    async fn read_folder(&self, path: &cmdr_fs::app_path::AppPath) -> Result<Vec<FileEntry>, VolumeError> {
        if let Some(cached) = self
            .state
            .scope()
            .host()
            .listings()
            .authoritative_listing(&VolumeId::from_wire(self.volume_id), path)
        {
            return Ok(cached);
        }
        self.volume
            .list_directory_with_cancel(path, None, Some(&self.state.backend_cancel))
            .await
    }

    /// What a listed row is, link-aware: `EntryKind::of`, ❌ never `is_directory` (true for
    /// a link to a folder). Where a listing can list a link as a folder (Samba, #613), a
    /// folder row is asked `entry_kind`. `None` when that ask was refused (counted).
    async fn kind_of(
        &mut self,
        entry: &FileEntry,
        path: &cmdr_fs::app_path::AppPath,
        marks_links: bool,
    ) -> Result<Option<EntryKind>, Stop> {
        let kind = EntryKind::of(entry);
        if kind != EntryKind::Directory || marks_links {
            return Ok(Some(kind));
        }
        match self.volume.entry_kind(path).await {
            Ok(kind) => Ok(Some(kind)),
            Err(error) => {
                self.skip_or_stop(verdict_for(error, None), path)?;
                Ok(None)
            }
        }
    }
}
