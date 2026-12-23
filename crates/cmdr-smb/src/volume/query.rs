//! Reading what's on the share without changing it: listings, metadata,
//! existence, and free space.
//!
//! Each one is a round trip on the browsing session, so they all share the same
//! shape: translate the path, clone the session, classify the result through
//! [`SmbVolume::handle_smb_result`]. The `Volume` methods in `volume_impl.rs`
//! are thin wrappers over these.

use super::apple_double::Sidecars;
use super::dfs_links::{link_bare_stat, link_stat};
use super::link_sense::{LinkSense, is_the_folder_itself};
use super::links::stat_through_link;
use super::mapping::{directory_entry_to_file_entry, file_info_to_file_entry, fs_info_to_space_info, stat_presence};
use super::paths::smb_file_name;
use super::session::SessionLease;
use super::{SmbVolume, slow_calls};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::{FileEntry, ListedNode};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{EntryKind, ListingProgress, Presence, SpaceInfo, VolumeError};
use log::{debug, trace};
use smb2::{DirectoryReader, ListOptions};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

/// The waits between `get_metadata` attempts that answered `STATUS_DELETE_PENDING`:
/// three tries across 0.8 s. Long enough for the common case (another client's
/// handle closing right after the delete), short enough that a move's destination
/// probe never stalls noticeably when the handle stays.
const DELETE_PENDING_BACKOFF: [Duration; 2] = [Duration::from_millis(200), Duration::from_millis(600)];

/// Rate limit for the per-poll `get_space_info` debug line, keyed by share so a
/// busy share can't swallow another's first line. The POLLS are untouched; only
/// the logging is.
static SPACE_INFO_LOG: cmdr_fs::log_rollup::LogRollup = cmdr_fs::log_rollup::LogRollup::new(Duration::from_secs(60));

/// Why [`read_listing`] stopped before the end of the folder.
pub(super) enum ListingStop {
    /// The server refused, or the connection went: classify it like any other
    /// smb2 failure.
    Smb(smb2::Error),
    /// The caller's token fired between two batches.
    Cancelled,
}

/// A folder's rows, each carrying the index number the server gave it
/// (`FileEntry::node_id`), and the folder's own number from its `.` row. Every
/// listing asks for them ([`listing_options`]); they're `None` where the server
/// won't send them. A walk's loop guard reads them (`cmdr_fs::volume::descent`).
#[derive(Default)]
pub(super) struct NodeListing {
    pub(super) own_node: Option<u64>,
    pub(super) rows: Vec<FileEntry>,
}

/// How every listing on this backend asks: with each row's index number, which
/// costs no round trip (10 bytes more per row), so a walk's loop guard reads the
/// node off the row (`FileEntry::node_id`). A server that doesn't know the class
/// is listed the default way, smb2 remembering per connection.
pub(super) fn listing_options() -> ListOptions {
    ListOptions::new().index_numbers(true)
}

/// Reads an open listing one server batch at a time (smb2's `DirectoryReader`),
/// so a big folder reports `on_progress` as each batch lands and a `cancel`
/// stops it between batches. Entries are mapped as they arrive, so the raw smb2
/// entries of a 100,000-entry folder are never held at once. The open is the
/// caller's, so one behind a DFS link can go through the link
/// (`dfs_links.rs`); the reader owns its connection either way.
///
/// A cancelled reader is closed on `runtime`, so the caller gets its answer
/// without waiting out the batch in flight and the CLOSE behind it.
pub(super) async fn read_listing(
    mut reader: DirectoryReader,
    display_path: &str,
    sidecars: &Sidecars,
    on_progress: Option<&(dyn Fn(ListingProgress) + Sync)>,
    cancel: Option<&CancellationToken>,
    runtime: &Handle,
) -> Result<NodeListing, ListingStop> {
    let mut listing = NodeListing::default();
    let mut tally = ListingProgress::default();
    loop {
        let batch = match cancel {
            Some(token) => tokio::select! {
                biased;
                () = token.cancelled() => {
                    runtime.spawn(async move {
                        if let Err(e) = reader.close().await {
                            debug!("SmbVolume::list_directory: closing a cancelled listing: {e}");
                        }
                    });
                    return Err(ListingStop::Cancelled);
                }
                batch = reader.next_batch() => batch,
            },
            None => reader.next_batch().await,
        };
        let Some(batch) = batch.map_err(ListingStop::Smb)? else {
            return Ok(listing);
        };
        for raw in batch.iter() {
            if raw.name == "." {
                listing.own_node = raw.index_number;
                continue;
            }
            if raw.name == ".." {
                continue;
            }
            sidecars.note_name(&raw.name);
            let Some(mut entry) = directory_entry_to_file_entry(raw, display_path) else {
                continue;
            };
            entry.node_id = raw.index_number.map(ListedNode::InFolder);
            if entry.is_directory {
                tally.dirs += 1;
            } else {
                tally.files += 1;
                tally.bytes += entry.size.unwrap_or(0);
            }
            listing.rows.push(entry);
        }
        if let Some(on_progress) = on_progress {
            on_progress(tally);
        }
    }
}

impl SmbVolume {
    /// Shared async implementation of list_directory used by both the trait method
    /// and internal helpers (which need to call it without going through the trait).
    pub(super) async fn list_directory_impl(&self, path: &AppPath) -> Result<Vec<FileEntry>, VolumeError> {
        self.list_directory_with_cancel_impl(path, None, None).await
    }

    /// The listing, one server batch at a time ([`read_listing`]): `on_progress`
    /// ticks per batch, and `cancel` stops it between batches with
    /// `VolumeError::Cancelled`.
    pub(super) async fn list_directory_with_cancel_impl(
        &self,
        path: &AppPath,
        on_progress: Option<&(dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Vec<FileEntry>, VolumeError> {
        let smb_path = self.to_smb_path(path)?;
        self.list_smb_directory(&smb_path, on_progress, cancel).await
    }

    /// [`Self::list_directory_with_cancel_impl`] for a share-relative path this
    /// volume already converted (a walk's next level).
    pub(super) async fn list_smb_directory(
        &self,
        smb_path: &str,
        on_progress: Option<&(dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Vec<FileEntry>, VolumeError> {
        self.list_smb_listing(smb_path, on_progress, cancel)
            .await
            .map(|listing| listing.rows)
    }

    /// [`Self::list_smb_directory`] keeping the folder's own node id too (its `.`
    /// row), for a walk's loop guard.
    pub(super) async fn list_smb_directory_with_nodes(&self, smb_path: &str) -> Result<NodeListing, VolumeError> {
        self.list_smb_listing(smb_path, None, None).await
    }

    async fn list_smb_listing(
        &self,
        smb_path: &str,
        on_progress: Option<&(dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&CancellationToken>,
    ) -> Result<NodeListing, VolumeError> {
        let options = listing_options();
        let display_path = self.to_display_path(smb_path);

        // TRACE, not DEBUG: this fires per listing for both the live pane and the index
        // scan, and was ~9% of normal file-log volume. The scan's own progress signal is
        // the throttled `network_scanner: scanning…` DEBUG heartbeat. Bump back with
        // `RUST_LOG=cmdr_smb::volume=trace` when chasing a listing bug.
        trace!(
            "SmbVolume::list_directory: share={:?}, smb_path={:?}",
            LogPrivate::volume(&self.inner.share_name),
            LogPrivate::dir_path(smb_path)
        );

        let start = std::time::Instant::now();

        let SessionLease { tree, conn, generation } = self.clone_session().await?;
        let opened = self
            .or_through_link(
                generation,
                smb_path,
                tree.open_directory_reader_with(conn, smb_path, options),
                move |client, tree, path| Box::pin(client.open_directory_reader_with(tree, path, options)),
            )
            .await;
        let listed = match opened {
            Ok(reader) => {
                let runtime = self.inner.host().runtime();
                read_listing(
                    reader,
                    &display_path,
                    &self.inner.sidecars,
                    on_progress,
                    cancel,
                    &runtime,
                )
                .await
            }
            Err(e) => Err(ListingStop::Smb(e)),
        };
        slow_calls::note(&self.inner.share_name, "list_directory", start.elapsed());
        let listing = match listed {
            Ok(listing) => listing,
            Err(ListingStop::Cancelled) => {
                return Err(VolumeError::Cancelled("Listing cancelled".into()));
            }
            Err(ListingStop::Smb(e)) => return self.handle_smb_result("list_directory", smb_path, generation, Err(e)),
        };

        trace!(
            "SmbVolume::list_directory: completed in {:?}, {} entries",
            start.elapsed(),
            listing.rows.len()
        );

        Ok(listing)
    }

    /// One `stat` round trip, mapped to a `FileEntry`. The share root is
    /// synthesized rather than asked for: it has no parent directory to list it
    /// out of.
    pub(super) async fn get_metadata_impl(&self, path: &AppPath) -> Result<FileEntry, VolumeError> {
        let smb_path = self.to_smb_path(path)?;

        // Trace, not debug: every stat passes here (each watcher event, each
        // copy probe), and at debug one NAS copy wrote 19,665 of these (10 MB) in
        // six minutes (ERR-BGEKC). This line only echoes the call's input; what
        // the call answered logs on its own terms.
        trace!(
            "SmbVolume::get_metadata: share={:?}, input={:?}, smb_path={:?}",
            LogPrivate::volume(&self.inner.share_name),
            LogPrivate::path(path),
            LogPrivate::path(&smb_path)
        );

        // For root, synthesize a directory entry
        if smb_path.is_empty() {
            return FileEntry::labeled_at_text(self.name.as_str(), &self.mount_path.to_string_lossy(), true, false)
                .map_err(cmdr_fs::entry::NotARow::into_volume_error);
        }

        // A `STATUS_DELETE_PENDING` is waited out briefly before it's reported: a
        // delete succeeds while another open keeps the file alive, and the name
        // answers that status until the last handle closes, usually within a
        // moment. As an error it ended a move at its destination probe for a
        // state that clears on its own (cmdr-reports#17). A handle that outlives
        // the retries still surfaces, and the dialog's Retry covers the rest.
        let mut backoff = DELETE_PENDING_BACKOFF.iter();
        let info = loop {
            let start = std::time::Instant::now();
            let SessionLease {
                tree,
                mut conn,
                generation,
            } = self.clone_session().await?;
            let r = self
                .or_through_link(
                    generation,
                    &smb_path,
                    stat_through_link(&tree, &mut conn, &smb_path),
                    link_stat,
                )
                .await;
            slow_calls::note(&self.inner.share_name, "get_metadata", start.elapsed());
            if let Err(e) = &r
                && e.status() == Some(smb2::types::status::NtStatus::DELETE_PENDING)
                && let Some(delay) = backoff.next()
            {
                debug!(
                    "SmbVolume::get_metadata(share={:?}): {e}; asking again in {delay:?}",
                    LogPrivate::volume(&self.inner.share_name)
                );
                tokio::time::sleep(*delay).await;
                continue;
            }
            break self.handle_smb_result("get_metadata", &smb_path, generation, r)?;
        };

        let name = smb_file_name(&smb_path).map_or_else(|| smb_path.clone(), str::to_string);
        let display_path = self.to_display_path(&smb_path);
        self.inner.sidecars.note_name(&name);

        file_info_to_file_entry(&info, &name, &display_path).map_err(cmdr_fs::entry::NotARow::into_volume_error)
    }

    /// Whether `path` is there, from one bare `stat`. A path off this share is
    /// `Absent` (nothing is there ON THIS VOLUME, the question asked); a session
    /// that won't clone, or a refusal, is `Unknown` (`mapping::stat_presence`).
    pub(super) async fn presence_impl(&self, path: &AppPath) -> Presence {
        let Ok(smb_path) = self.to_smb_path(path) else {
            return Presence::Absent;
        };
        if smb_path.is_empty() {
            return Presence::Present; // Root always exists if we're connected
        }

        let start = std::time::Instant::now();
        match self.clone_session().await {
            Ok(SessionLease {
                tree,
                mut conn,
                generation,
            }) => {
                let stat = self
                    .or_through_link(generation, &smb_path, tree.stat(&mut conn, &smb_path), link_bare_stat)
                    .await;
                slow_calls::note(&self.inner.share_name, "exists", start.elapsed());
                stat_presence(stat, &self.to_display_path(&smb_path))
            }
            Err(_) => Presence::Unknown,
        }
    }

    /// One `stat` round trip, reduced to the directory bit.
    pub(super) async fn is_directory_impl(&self, path: &AppPath) -> Result<bool, VolumeError> {
        let smb_path = self.to_smb_path(path)?;
        if smb_path.is_empty() {
            return Ok(true); // Root is always a directory
        }

        let info = {
            let start = std::time::Instant::now();
            let SessionLease {
                tree,
                mut conn,
                generation,
            } = self.clone_session().await?;
            let r = self
                .or_through_link(
                    generation,
                    &smb_path,
                    stat_through_link(&tree, &mut conn, &smb_path),
                    link_stat,
                )
                .await;
            slow_calls::note(&self.inner.share_name, "is_directory", start.elapsed());
            self.handle_smb_result("is_directory", &smb_path, generation, r)?
        };

        Ok(info.is_directory)
    }

    /// One bare `stat` round trip, the link itself when it's a link
    /// (`FileInfo::is_link`). ❌ Not `stat_through_link`: a link is the whole
    /// answer here, and following one costs two more round trips. The delete
    /// walk asks this of every folder before it descends, since Samba's listings
    /// never mark a link (`DETAILS.md` § "Junctions and symlinks").
    pub(super) async fn entry_kind_impl(&self, path: &AppPath) -> Result<EntryKind, VolumeError> {
        self.entry_kind_at(&self.to_smb_path(path)?).await
    }

    /// [`entry_kind_impl`](Self::entry_kind_impl) for a path already share-relative.
    pub(super) async fn entry_kind_at(&self, smb_path: &str) -> Result<EntryKind, VolumeError> {
        if smb_path.is_empty() {
            return Ok(EntryKind::Directory);
        }

        let start = std::time::Instant::now();
        let SessionLease {
            tree,
            mut conn,
            generation,
        } = self.clone_session().await?;
        // Behind a DFS link the names are another share's.
        let asks_the_name =
            self.inner.link_sense.get() == Some(LinkSense::StatAndName) && !self.inner.link_paths.covers(smb_path);
        let mut names_conn = conn.clone();
        let (r, named) = tokio::join!(
            self.or_through_link(generation, smb_path, tree.stat(&mut conn, smb_path), link_bare_stat),
            async {
                match asks_the_name {
                    true => Some(tree.resolve(&mut names_conn, smb_path).await),
                    false => None,
                }
            }
        );
        slow_calls::note(&self.inner.share_name, "entry_kind", start.elapsed());
        let info = self.handle_smb_result("entry_kind", smb_path, generation, r)?;

        Ok(if info.is_link() {
            EntryKind::Symlink
        } else if info.is_directory {
            let Some(named) = named else {
                return Ok(EntryKind::Directory);
            };
            let resolved = self.handle_smb_result("entry_kind", smb_path, generation, named)?.path;
            if is_the_folder_itself(smb_path, &resolved, None) {
                self.inner.link_sense.note_told_by_name(smb_path, false);
                return Ok(EntryKind::Directory);
            }
            let parent = match smb_path.rsplit_once('/') {
                Some((parent, _)) => {
                    let above = tree.resolve(&mut names_conn, parent).await;
                    self.handle_smb_result("entry_kind", parent, generation, above)?.path
                }
                None => String::new(),
            };
            let is_link = !is_the_folder_itself(smb_path, &resolved, Some(&parent));
            self.inner.link_sense.note_told_by_name(smb_path, is_link);
            if is_link {
                EntryKind::Symlink
            } else {
                EntryKind::Directory
            }
        } else {
            EntryKind::File
        })
    }

    /// The node a walk reaches at `path`: the share's volume serial and the
    /// file's index number (`FileInternalInformation`), off one stat compound.
    /// The server resolves a Unix symlink on its side, so a link answers with
    /// the folder it reaches, which is what a copy walk compares against the
    /// folders it's inside (Samba lists such a link as a plain folder). `None`
    /// when the stat fails or the server won't name the node: the walk's
    /// depth backstop covers that.
    pub(super) async fn reached_node_impl(&self, path: &AppPath) -> Option<cmdr_fs::file_identity::FileId> {
        let smb_path = self.to_smb_path(path).ok()?;
        let SessionLease { tree, mut conn, .. } = self.clone_session().await.ok()?;
        let start = std::time::Instant::now();
        let stat = tree.stat_with_identity(&mut conn, &smb_path).await;
        slow_calls::note(&self.inner.share_name, "reached_node", start.elapsed());
        let (_, identity) = stat.ok()?;
        let identity = identity?;
        Some(cmdr_fs::file_identity::FileId::from_stored(
            u64::from(identity.volume_serial),
            u128::from(identity.index_number),
        ))
    }

    /// The share's own free/total, polled by whichever pane is showing it.
    pub(super) async fn get_space_info_impl(&self) -> Result<SpaceInfo, VolumeError> {
        // Polled every 5 s per share for as long as a pane shows it (~480 lines
        // an hour), and each one says only "we asked again". Rolled up per share
        // so the bundle still shows the polls flowing, and at what rate, without
        // one line per round trip. A failure is never rolled up: it goes through
        // `handle_smb_result` below.
        if let Some(batch) = SPACE_INFO_LOG.record(&self.inner.share_name) {
            if batch.is_rolled_up() {
                debug!(
                    "SmbVolume::get_space_info: share={:?} ×{} in {}s",
                    LogPrivate::volume(&self.inner.share_name),
                    batch.count,
                    batch.elapsed.as_secs()
                );
            } else {
                debug!(
                    "SmbVolume::get_space_info: share={:?}",
                    LogPrivate::volume(&self.inner.share_name)
                );
            }
        }

        let info = {
            let SessionLease {
                tree,
                mut conn,
                generation,
            } = self.clone_session().await?;
            let r = tree.fs_info(&mut conn).await;
            // A share that refuses this refuses every 5 s poll: one WARN, then DEBUG.
            let level = self.inner.space_refusals.level_for(&r);
            // The share root: the question is about the share, not any one file.
            self.handle_smb_result_logging_at(level, "get_space_info", "", generation, r)?
        };

        Ok(fs_info_to_space_info(&info))
    }
}
