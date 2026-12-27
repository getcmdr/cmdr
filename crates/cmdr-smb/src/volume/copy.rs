//! Copying a file on the server without the bytes leaving it
//! (`FSCTL_SRV_COPYCHUNK`, the mechanism Windows Explorer uses), within one
//! share or between two shares of one server.
//!
//! Duplicating a 4 GB video on a NAS otherwise pulls every byte down to the Mac
//! and pushes it straight back up: minutes over Wi-Fi, against a handful of
//! small control messages here. A move between two shares is a copy plus a
//! delete (SMB can't rename across shares), so it rides this too.
//!
//! - ❗ **The caller stages it exactly as it stages a streamed write.** The
//!   destination holds a byte-incomplete file while this runs, so the bytes land
//!   on a `.cmdr-tmp-*` sibling and take the user's filename only at the end.
//! - ❗ **It runs in slices, ❌ never smb2's whole-file `server_side_copy_file`.**
//!   One call for 4 GB has nothing to report and no place to stop. A slice is
//!   one copychunk request, and every slice boundary is a place to report, to
//!   park a pause, and to stop.
//! - **A server without it** (older Samba, some NAS firmware) refuses the
//!   resume-key request before anything is written at `to`, and that refusal
//!   answers `NotSupported`: the caller's signal to stream the file instead.
//! - **Copychunk moves the file's own bytes, never its named streams**, so a
//!   tagged file's xattrs go across beside it: listed alongside the source's
//!   open (no round trip of its own), and only a file that has some pays one
//!   for their values and one to write them (`copy_xattrs.rs`).
//! - ❗ **It ends in a FLUSH**, as a streamed write does: a move deletes the original on
//!   this copy's word.
//! - ❗ **Both ends ride the DESTINATION's session.** The resume key is valid
//!   only in the session that requested it (MS-SMB2 §3.3.5.15.6), so a source on
//!   a sibling share opens on a tree this session connects to that share
//!   (`sibling_trees.rs`), ❌ never on the source volume's own session. Which
//!   sources qualify: [`SmbVolume::server_copy_peer`].
//! - **A server that refuses copychunk across shares** (`NOT_SUPPORTED`,
//!   `INVALID_DEVICE_REQUEST`, `ACCESS_DENIED` on the key or the chunk) or the
//!   sibling TREE_CONNECT answers `NotSupported` too, and the engine streams.

use cmdr_fs::app_path::AppPath;
use std::ops::ControlFlow;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{CarriedMetadata, ClassOutcome, MetadataReport};
use cmdr_fs::volume::{MutationEvent, ServerCopyProgress, StreamWritten, Volume, VolumeError};
use log::debug;
use smb2::client::Connection;
use smb2::client::tree::Tree;
use smb2::msg::flush::FlushRequest;
use smb2::types::status::NtStatus;
use smb2::types::{Command, FileId};
use smb2::{FileInfo, ResumeKey, StreamInfo};

use super::copy_xattrs::{XattrAsk, source_xattrs};
use super::dfs_links::is_behind_dfs_link;
use super::mapping::user_flags_of;
use super::session::{LeaseOn, TransferLease};
use super::stamping::source_times;
use super::state::{RanOn, ends_the_session};
use super::{SmbConnectionParams, SmbVolume};

/// How much of a file one slice asks the server to copy: exactly one copychunk
/// request at smb2's opening limits (16 chunks of 1 MiB, which Windows and
/// Samba both take), so a slice never costs a renegotiation round trip of its
/// own. A fraction of a second on a NAS's disks, which is a fair granularity
/// for a progress bar and for a Cancel click.
pub(super) const COPY_SLICE_BYTES: u64 = smb2::ServerSideCopyLimits::CONSERVATIVE.max_data_size as u64;

impl SmbVolume {
    /// `source` as a share this one can copy from on the server: this share
    /// (through any mount root of it), or another share of the same server
    /// signed in as the same account. The one test both `copy_on_server` and
    /// `may_copy_on_server_from` ask.
    ///
    /// ❗ Same server, because the copy names the source's share on THIS
    /// session; same account, because a copy reads with this session's rights.
    /// No I/O: a credential refresh holding either lock answers "ask", and the
    /// copy asks again under the lock ([`signs_in_like`](Self::signs_in_like)).
    pub(super) fn server_copy_peer<'s>(&self, source: &'s dyn Volume) -> Option<&'s SmbVolume> {
        let peer = source.as_any().downcast_ref::<SmbVolume>()?;
        if Arc::ptr_eq(&self.inner, &peer.inner) {
            return Some(peer);
        }
        match (self.inner.params.try_read(), peer.inner.params.try_read()) {
            (Ok(ours), Ok(theirs)) => same_sign_in(&ours, &theirs).then_some(peer),
            _ => Some(peer),
        }
    }

    /// [`server_copy_peer`](Self::server_copy_peer)'s account test, waiting for
    /// the params rather than guessing.
    pub(super) async fn signs_in_like(&self, peer: &SmbVolume) -> bool {
        if Arc::ptr_eq(&self.inner, &peer.inner) {
            return true;
        }
        let ours = self.inner.params.read().await.clone();
        let theirs = peer.inner.params.read().await.clone();
        same_sign_in(&ours, &theirs)
    }

    /// Whether `peer` is this very share, so the copy needs no tree of its own.
    fn same_share_as(&self, peer: &SmbVolume) -> bool {
        // SMB share names are case-insensitive. ASCII-only folding is the safe
        // side: a miss only costs a second tree on the same share.
        Arc::ptr_eq(&self.inner, &peer.inner) || self.inner.share_name.eq_ignore_ascii_case(&peer.inner.share_name)
    }

    /// Copies one file from `from` on `source` (this share or a sibling one,
    /// [`server_copy_peer`](Self::server_copy_peer)) to `to` here, if the server
    /// can do it.
    ///
    /// ❗ Answers `NotSupported` rather than streaming the file itself: the
    /// caller owns retry, staging, and progress for a streamed copy, and a
    /// backend quietly doing its own would take the file outside all three.
    pub(super) async fn copy_on_server_impl(
        &self,
        source: &SmbVolume,
        from: &AppPath,
        to: &AppPath,
        progress: &dyn ServerCopyProgress,
    ) -> Result<StreamWritten, VolumeError> {
        let smb_from = source.to_smb_path(from)?;
        let smb_to = self.to_smb_path(to)?;
        debug!(
            "SmbVolume::copy_on_server: from_share={:?}, share={:?}, from={:?}, to={:?}",
            LogPrivate::volume(&source.inner.share_name),
            LogPrivate::volume(&self.inner.share_name),
            LogPrivate::file_path(&smb_from),
            LogPrivate::file_path(&smb_to)
        );
        // Both ends on ONE lease, the transfer session's (`transfer_session.rs`):
        // a copychunk keeps the server busy for a slice at a time, and ksmbd
        // serializes per connection, so on the main session a slice held up
        // every listing behind it. One session for both handles also keeps the
        // resume key on the session that issued it.
        let TransferLease {
            tree,
            mut conn,
            ran_on: generation,
            on: lease,
        } = self.transfer_lease().await?;
        let source_tree = self.source_tree(source, &lease, &mut conn, generation).await?;

        let copied = self
            .copy_on_trees(
                source,
                source_tree.or(&tree),
                &tree,
                &mut conn,
                &smb_from,
                &smb_to,
                generation,
                progress,
            )
            .await;
        match source_tree {
            SourceTree::ForThisCopy(sibling) => {
                let _ = sibling.disconnect(&mut conn).await;
            }
            // The server may have disconnected the kept tree under us; the next
            // copy connects a fresh one rather than meeting the same refusal.
            SourceTree::Kept(_) if copied.is_err() => {
                if let LeaseOn::Transfer { member, .. } = &lease {
                    member.sibling_trees.forget(&source.inner.share_name).await;
                }
            }
            SourceTree::Kept(_) | SourceTree::Same => {}
        }
        let copied = copied?;
        self.changed_on_share(&smb_to);

        // Patch the listing cache from local knowledge, as a streamed write does.
        if let Some((parent, name)) = super::paths::parent_and_row_name(to)
            && let Some(parent_display) = self.display_path_for(parent)
        {
            self.notify_mutation(&self.inner.volume_id, &parent_display, MutationEvent::Created(name))
                .await;
        }
        Ok(copied)
    }

    /// The tree the source opens on: this share's own, or a sibling share's on
    /// the SAME session as `conn` (kept on the transfer session, or connected
    /// for this one copy when the lease fell back to the main session).
    async fn source_tree(
        &self,
        source: &SmbVolume,
        lease: &LeaseOn,
        conn: &mut Connection,
        ran_on: RanOn,
    ) -> Result<SourceTree, VolumeError> {
        if self.same_share_as(source) {
            return Ok(SourceTree::Same);
        }
        let share = &source.inner.share_name;
        let connected = match lease {
            LeaseOn::Transfer { member, .. } => member.sibling_trees.tree(conn, share).await.map(SourceTree::Kept),
            LeaseOn::Main => Tree::connect(conn, share).await.map(SourceTree::ForThisCopy),
        };
        match connected {
            Ok(tree) => Ok(tree),
            Err(e) if ends_the_session(&e) => {
                self.handle_smb_result("copy_on_server(connect source share)", "", ran_on, Err(e))
            }
            Err(e) => {
                debug!(
                    "SmbVolume::copy_on_server(share={:?}): this session can't reach from_share={:?} ({:?}, {:?}); the caller streams instead",
                    LogPrivate::volume(&self.inner.share_name),
                    LogPrivate::volume(share),
                    e.kind(),
                    e.status()
                );
                Err(VolumeError::NotSupported)
            }
        }
    }

    /// The copy once both trees are in hand: the source's `stat`, open, and
    /// stream listing, then [`copy_from_open_source`](Self::copy_from_open_source).
    #[allow(
        clippy::too_many_arguments,
        reason = "The copy's two trees, its session, and its two paths; `SliceCopy` is built from them here"
    )]
    async fn copy_on_trees(
        &self,
        source: &SmbVolume,
        source_tree: &Tree,
        dest_tree: &Tree,
        conn: &mut Connection,
        smb_from: &str,
        smb_to: &str,
        generation: RanOn,
        progress: &dyn ServerCopyProgress,
    ) -> Result<StreamWritten, VolumeError> {
        // The dates come from a `stat`, the handle from an open, and on a share
        // with named streams the xattrs' names from a listing; all ride one
        // round trip on the multiplexed connection.
        let (stat, open, listed) = {
            let mut stat_conn = conn.clone();
            let mut list_conn = conn.clone();
            let listing = async {
                match source.stores_xattrs() {
                    true => source_tree.list_streams(&mut list_conn, smb_from).await.ok(),
                    false => None,
                }
            };
            tokio::join!(
                source_tree.stat(&mut stat_conn, smb_from),
                source_tree.open_file(conn, smb_from),
                listing
            )
        };
        let (handle, total) =
            self.handle_copy_result_about(source, "copy_on_server(open source)", smb_from, generation, open)?;
        let copied = match stat {
            Ok(info) if info.is_directory => Err(VolumeError::IsADirectory(source.to_display_path(smb_from))),
            Ok(info) => {
                let copy = SliceCopy {
                    source,
                    source_tree,
                    dest_tree,
                    across_shares: !self.same_share_as(source),
                    handle,
                    total,
                    info: &info,
                    smb_from,
                    smb_to,
                    generation,
                    listed: listed.as_deref(),
                };
                self.copy_from_open_source(conn, &copy, progress).await
            }
            Err(e) => {
                self.handle_copy_result_about(source, "copy_on_server(stat source)", smb_from, generation, Err(e))
            }
        };
        let _ = source_tree.close_handle(conn, handle).await;
        copied
    }

    /// Everything after the source is open: the resume key, the destination, the
    /// slices, the xattrs, and the dates. The source handle is the caller's to
    /// close.
    async fn copy_from_open_source(
        &self,
        conn: &mut Connection,
        copy: &SliceCopy<'_>,
        progress: &dyn ServerCopyProgress,
    ) -> Result<StreamWritten, VolumeError> {
        // ❗ Before the destination is touched: this is where a server without
        // copychunk says so, and a refusal here leaves `to` exactly as it was.
        let key = self.handle_copychunk_result(
            copy.source,
            copy.across_shares,
            "copy_on_server(resume key)",
            copy.smb_from,
            copy.generation,
            copy.source_tree.request_resume_key(conn, copy.handle).await,
        )?;
        let dest = self
            .open_copy_destination(copy.dest_tree, conn, copy.smb_to, copy.generation)
            .await?;

        let mut outcome = self.copy_slices(conn, copy, dest, &key, progress).await;
        // The streams copychunk left behind, onto the copy while its handle is
        // open (a stream opens beside it) and before its dates, which a stream
        // write moves on `streams_xattr`.
        let carried = CarriedMetadata {
            xattrs: match outcome.is_ok() {
                true => source_xattrs(copy.source_tree, conn, copy.smb_from, copy.listed, XattrAsk::Values)
                    .await
                    .values(),
                false => Vec::new(),
            },
            ..CarriedMetadata::default()
        };
        let mut xattrs_kept = ClassOutcome::Absent;
        if outcome.is_ok() {
            match self
                .put_copied_xattrs(
                    copy.dest_tree,
                    conn,
                    copy.smb_to,
                    copy.generation,
                    &carried.xattrs,
                    false,
                )
                .await
            {
                Ok(kept) => xattrs_kept = kept,
                Err(e) => outcome = Err(e),
            }
        }
        if outcome.is_ok() {
            // Copychunk moves bytes only, so the date and Hidden are ours to
            // carry. On the copy's OWN handle, before it closes: a path stamp
            // while it's open would lose to the close. Best effort, as on a
            // streamed write.
            let name = copy.smb_from.rsplit('/').next().unwrap_or(copy.smb_from);
            let times = source_times(
                copy.info.modified.to_system_time(),
                copy.info.created.to_system_time(),
                user_flags_of(copy.info.attributes, name),
            );
            if let Some(times) = times
                && let Err(e) = copy.dest_tree.set_handle_times(conn, dest, times).await
            {
                log::warn!(
                    "SmbVolume::copy_on_server: path={:?} keeps the server's date, not the source's: {e}",
                    LogPrivate::file_path(&copy.smb_to)
                );
            }
        }
        if outcome.is_ok() {
            // Last, so the dates are in it too, as `FileWriter::finish` has it.
            let flushed = flush(copy.dest_tree, conn, dest).await;
            outcome = self.handle_smb_result("copy_on_server(flush)", copy.smb_to, copy.generation, flushed);
        }
        let closed = copy.dest_tree.close_handle(conn, dest).await;
        if outcome.is_ok() {
            outcome = self.handle_smb_result("copy_on_server(close)", copy.smb_to, copy.generation, closed);
        }
        if outcome.is_err() {
            // ❗ The partial goes with the failure, cancellation included. The
            // staging layer above removes its temp too; this is the backend being
            // tidy rather than the safety net, and a failed delete never replaces
            // the error that caused it.
            let _ = copy.dest_tree.delete_file(conn, copy.smb_to).await;
        }
        let report = MetadataReport {
            xattrs: xattrs_kept,
            ..MetadataReport::ABSENT
        };
        outcome.map(|()| StreamWritten::with_report(copy.total, &report, &carried, None))
    }

    /// Opens `smb_to` as a copy destination, created or TRUNCATED as the trait
    /// promises. Copychunk needs read and write on it, and smb2's only such open
    /// keeps what's there, so a non-empty file is emptied in place first (an
    /// empty write that replaces it, keeping its identity) and opened again.
    async fn open_copy_destination(
        &self,
        tree: &Tree,
        conn: &mut Connection,
        smb_to: &str,
        generation: RanOn,
    ) -> Result<FileId, VolumeError> {
        let op = "copy_on_server(open destination)";
        let (dest, existing) =
            self.handle_smb_result(op, smb_to, generation, tree.open_file_readwrite(conn, smb_to).await)?;
        if existing == 0 {
            return Ok(dest);
        }
        let _ = tree.close_handle(conn, dest).await;
        self.handle_smb_result(
            op,
            smb_to,
            generation,
            tree.write_file_compound(conn, smb_to, &[]).await,
        )?;
        let (dest, _) = self.handle_smb_result(op, smb_to, generation, tree.open_file_readwrite(conn, smb_to).await)?;
        Ok(dest)
    }

    /// The slice loop: a checkpoint before each slice (where a pause parks and a
    /// Cancel arrives on the engine's path), and a report after it.
    async fn copy_slices(
        &self,
        conn: &mut Connection,
        copy: &SliceCopy<'_>,
        dest: FileId,
        key: &ResumeKey,
        progress: &dyn ServerCopyProgress,
    ) -> Result<(), VolumeError> {
        let cancelled = || VolumeError::Cancelled("Operation cancelled by user".into());
        // An empty source still reports once, so a caller's bar reaches 100%
        // rather than never being told about a zero-byte file.
        if copy.total == 0 {
            let _ = progress.advanced(0, 0);
            return Ok(());
        }
        let mut copied = 0u64;
        while copied < copy.total {
            if progress.checkpoint().await.is_break() {
                return Err(cancelled());
            }
            let take = COPY_SLICE_BYTES.min(copy.total - copied);
            // Same offset on both sides: the slice lands where it came from.
            // This share's own switch ends the whole call (`volume_impl.rs`). The source's
            // stops the copy here, so the destination, whose session goes on, is closed
            // and cleaned up below.
            let result = tokio::select! {
                biased;
                () = copy.source.inner.switched_off.cancelled() => return Err(copy.source.inner.switched_off_error()),
                result = copy.dest_tree.server_side_copy_range(conn, dest, key, copied, copied, take) => result,
            };
            self.handle_copychunk_result(
                self,
                copy.across_shares,
                "copy_on_server(copychunk)",
                copy.smb_to,
                copy.generation,
                result,
            )?;
            copied += take;
            // ❗ The only cancel `copy_within` has: there is no token here.
            if progress.advanced(copied, copy.total).is_break() {
                return Err(cancelled());
            }
        }
        Ok(())
    }

    /// [`handle_copy_result_about`](Self::handle_copy_result_about) for the copychunk
    /// requests themselves (the resume key and each chunk). Across shares, an
    /// `ACCESS_DENIED` there is the server refusing the cross-share copy (it
    /// let both opens through), so it answers `NotSupported` and the file
    /// streams; inside one share it stays the permission refusal it is.
    fn handle_copychunk_result<T>(
        &self,
        owner: &SmbVolume,
        across_shares: bool,
        op_name: &str,
        smb_path: &str,
        ran_on: RanOn,
        result: Result<T, smb2::Error>,
    ) -> Result<T, VolumeError> {
        match result {
            Err(e) if across_shares && e.kind() == smb2::ErrorKind::AccessDenied => {
                debug!(
                    // allowed-log-private: `op_name` is the volume method's name, not a user value
                    "SmbVolume::{op_name}(share={:?}): the server refuses copychunk across shares ({:?}); the caller streams instead",
                    LogPrivate::volume(&self.inner.share_name),
                    e.status()
                );
                Err(VolumeError::NotSupported)
            }
            other => self.handle_copy_result_about(owner, op_name, smb_path, ran_on, other),
        }
    }

    /// [`handle_smb_result_about`](Self::handle_smb_result_about) (a path in
    /// `owner`'s share, on THIS share's session), except that a server without
    /// server-side copy (`ErrorKind::Unsupported`) answers `NotSupported`, the
    /// caller's "stream it instead", ❌ never an I/O failure.
    pub(super) fn handle_copy_result_about<T>(
        &self,
        owner: &SmbVolume,
        op_name: &str,
        smb_path: &str,
        ran_on: impl Into<RanOn>,
        result: Result<T, smb2::Error>,
    ) -> Result<T, VolumeError> {
        match result {
            // Behind a DFS link the copy's handles would live on the link's
            // target, which this lock-free path can't reach; the CREATE was
            // refused, so nothing was touched, and the engine streams the file
            // through the link instead (`dfs_links.rs`).
            Err(e) if is_behind_dfs_link(&e) => {
                debug!(
                    // allowed-log-private: `op_name` is the volume method's name, not a user value
                    "SmbVolume::{op_name}(share={:?}): the path sits behind a DFS link; the caller streams instead",
                    LogPrivate::volume(&owner.inner.share_name),
                );
                Err(VolumeError::NotSupported)
            }
            Err(e) if e.kind() == smb2::ErrorKind::Unsupported => {
                debug!(
                    // allowed-log-private: `op_name` is the volume method's name, not a user value
                    "SmbVolume::{op_name}(share={:?}): the server has no server-side copy ({:?}); the caller streams instead",
                    LogPrivate::volume(&owner.inner.share_name),
                    e.status()
                );
                Err(VolumeError::NotSupported)
            }
            other => self.handle_smb_result_about(owner, log::Level::Warn, op_name, smb_path, ran_on, other),
        }
    }
}

/// Has the server put what it copied into `file` on its disk. ❗ A server answers a
/// copychunk once the bytes are in its cache, and `flush_writes` promises more than that
/// to a move, which then deletes the original.
async fn flush(tree: &Tree, conn: &Connection, file: FileId) -> Result<(), smb2::Error> {
    let answer = conn
        .execute(Command::Flush, &FlushRequest { file_id: file }, Some(tree.tree_id))
        .await?;
    match answer.header.status {
        NtStatus::SUCCESS => Ok(()),
        status => Err(smb2::Error::Protocol {
            status,
            command: Command::Flush,
        }),
    }
}

/// Whether two shares' params sign in to the same server as the same account.
/// Hosts and accounts compare case-insensitively, as SMB does.
fn same_sign_in(ours: &SmbConnectionParams, theirs: &SmbConnectionParams) -> bool {
    ours.server.eq_ignore_ascii_case(&theirs.server)
        && ours.port == theirs.port
        && ours.username.eq_ignore_ascii_case(&theirs.username)
}

/// Where a copy opens its source.
enum SourceTree {
    /// The destination's own tree: the same share.
    Same,
    /// A sibling share's tree, kept on the transfer session for the next file.
    Kept(Arc<Tree>),
    /// A sibling share's tree on the main session, disconnected after this copy.
    ForThisCopy(Tree),
}

impl SourceTree {
    fn or<'a>(&'a self, own: &'a Tree) -> &'a Tree {
        match self {
            Self::Same => own,
            Self::Kept(tree) => tree,
            Self::ForThisCopy(tree) => tree,
        }
    }
}

/// One copy's fixed facts, so the steps after the open don't each take nine
/// arguments.
struct SliceCopy<'a> {
    /// The share the source lives in: this one, or a sibling.
    source: &'a SmbVolume,
    source_tree: &'a Tree,
    dest_tree: &'a Tree,
    /// Whether `source` is another share than this one.
    across_shares: bool,
    handle: FileId,
    total: u64,
    info: &'a FileInfo,
    smb_from: &'a str,
    smb_to: &'a str,
    /// The session the copy runs on, for the error funnel.
    generation: RanOn,
    /// The source's streams, listed beside its open; `None` on a share without
    /// them, or when the listing didn't answer.
    listed: Option<&'a [StreamInfo]>,
}

/// `copy_within`'s bare progress callback as a [`ServerCopyProgress`]: reports
/// pass through, and there is no pause to park at.
pub(super) struct ProgressOnly<'a>(pub(super) &'a (dyn Fn(u64, u64) -> ControlFlow<()> + Sync));

impl ServerCopyProgress for ProgressOnly<'_> {
    fn advanced(&self, done: u64, total: u64) -> ControlFlow<()> {
        (self.0)(done, total)
    }

    fn checkpoint(&self) -> Pin<Box<dyn Future<Output = ControlFlow<()>> + Send + '_>> {
        Box::pin(async { ControlFlow::Continue(()) })
    }
}

#[cfg(test)]
#[path = "copy_test.rs"]
mod copy_test;

#[cfg(test)]
#[path = "copy_across_shares_test.rs"]
mod copy_across_shares_test;
