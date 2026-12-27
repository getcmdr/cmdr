//! A file small enough for one frame (`write_stream::fits_one_compound_write`).
//!
//! - **On its way to a free name** ([`SmbVolume::write_and_land_impl`], the
//!   transfer engine's): CREATE+WRITE+FLUSH on a `.cmdr-tmp-*`, then the rename
//!   and the CLOSE on that same handle in the next frame
//!   (`smb2::Tree::write_file_then_rename`). Two round trips, as many as writing
//!   it at its final name takes, and that name never holds part of it.
//! - **Straight at the name it's given** ([`SmbVolume::send_one_frame`]): the
//!   same first frame, then the CLOSE. For a temp the caller lands itself, a
//!   caller that doesn't stage, and a share that lets nobody rename or delete.
//!
//! ❗ **One frame isn't all or nothing.** A server that dies, is cut off, or runs
//! out of space inside it leaves an empty or short file. So what a failure leaves
//! is asked, ❌ never assumed: a file of ours is deleted by NAME only when smb2
//! says it's still there (`smb2::Leftover::Kept`). `DETAILS.md` § "Small writes".

use super::SmbVolume;
use super::dfs_links::is_behind_dfs_link;
use super::session::{LeaseOn, TransferLease};
use super::state::RanOn;
use super::write_carries::{CarriedForWrite, ClosedWriter};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::pluralize::pluralize_grouped;
use cmdr_fs::volume::{
    LandedWrite, StreamLength, StreamWriteProgress, UnstagedWrite, VolumeError, VolumeReadStream, WriteMode,
};
use log::{info, warn};
use smb2::client::{Connection, Tree};
use smb2::{Error, ErrorKind, Leftover, WriteThenRenameOutcome};
use std::collections::HashSet;
use std::ops::ControlFlow;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

/// How a write hears about its progress, and answers with a cancel.
pub(super) type OnProgress<'a> = &'a (dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync);

/// The folders that refused a staged small file and then took it unstaged: they let
/// people add files, not rename or delete them. By share path (`""` for the share's
/// top), a DFS link's like any other.
///
/// ❗ Per folder, ❌ never per share: rights are a folder's own, and one drop folder
/// would end the staging that protects every other folder's files.
#[derive(Default)]
pub(super) struct StagingRefused(Mutex<HashSet<String>>);

/// The folder `smb_path` is in, as [`StagingRefused`] names it.
fn folder_of(smb_path: &str) -> &str {
    smb_path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

impl StagingRefused {
    fn beside(&self, smb_path: &str) -> bool {
        self.0.lock_ignore_poison().contains(folder_of(smb_path))
    }

    /// Remembers `smb_path`'s folder. `true` the first time.
    fn note_beside(&self, smb_path: &str) -> bool {
        self.0.lock_ignore_poison().insert(folder_of(smb_path).to_owned())
    }
}

/// The session a small write rides.
#[derive(Clone, Copy)]
pub(super) struct Ride<'a> {
    pub(super) tree: &'a Arc<Tree>,
    pub(super) ran_on: RanOn,
    pub(super) on: &'a LeaseOn,
}

/// What the server answered to one frame at one name.
pub(super) struct FrameAnswer {
    pub(super) result: Result<u64, Error>,
    /// It went to the target of the DFS link the name sits behind.
    pub(super) through_link: bool,
}

/// A source that yielded `got` bytes after declaring `StreamLength::Known(declared)`,
/// refused the way the other backends' uploads refuse it. The copy engine holds
/// its streams to the same promise before this sees them
/// (`crates/cmdr-operations/src/transfer/volume/source_reads.rs`); this is the
/// backend's own guard for every other caller.
fn source_broke_its_length(smb_path: &str, got: u64, declared: u64) -> VolumeError {
    VolumeError::IoError {
        message: ErrorDetail::path_then(
            smb_path,
            format!(
                ": the source declared {} and yielded {}",
                pluralize_grouped(declared, "byte"),
                pluralize_grouped(got, "byte")
            ),
        ),
        raw_os_error: None,
    }
}

/// All `size` bytes of `stream`, before anything is opened on the server: a source
/// that fails, a cancel, and a source of another length all end here with nothing
/// to clean up.
pub(super) async fn drained(
    stream: &mut dyn VolumeReadStream,
    size: u64,
    smb_path: &str,
    on_progress: OnProgress<'_>,
) -> Result<Vec<u8>, VolumeError> {
    let mut buffer = Vec::with_capacity(size as usize);
    while let Some(chunk) = stream.next_chunk().await {
        buffer.extend_from_slice(&chunk?);
        // A source still growing (a log, a download finishing) is refused the
        // moment it outruns its promise, without buffering the rest.
        if buffer.len() as u64 > size {
            return Err(source_broke_its_length(smb_path, buffer.len() as u64, size));
        }
        let progress = StreamWriteProgress::new(buffer.len() as u64, StreamLength::Known(size));
        if on_progress(progress).is_break() {
            return Err(VolumeError::Cancelled("Operation cancelled by user".into()));
        }
    }
    // One that came up short is refused too: the frame is the file the person
    // gets under that name (#520).
    if buffer.len() as u64 != size {
        return Err(source_broke_its_length(smb_path, buffer.len() as u64, size));
    }
    Ok(buffer)
}

/// Whether the server turned the staged way down for want of rights: it won't open
/// a file with the right to delete it, which a rename takes, or it won't rename.
/// ❗ A folder nobody may write to answers the same, so this alone proves nothing
/// about staging ([`StagingRefused`]).
fn refuses_staging(outcome: WriteThenRenameOutcome, source: &Error) -> bool {
    let at_the_door = matches!(
        source,
        Error::Protocol {
            command: smb2::types::Command::Create,
            ..
        }
    );
    source.kind() == ErrorKind::AccessDenied
        && match outcome {
            WriteThenRenameOutcome::BeforeRename => at_the_door,
            WriteThenRenameOutcome::RenameRefused => true,
            _ => false,
        }
}

impl SmbVolume {
    /// Sends `bytes` to `smb_path` in one frame: CREATE+WRITE+FLUSH, and a CLOSE
    /// of its own after it. Behind a DFS link the CREATE is refused with nothing
    /// written, and the same frame goes to the link's target.
    pub(super) async fn send_one_frame(
        &self,
        ride: Ride<'_>,
        conn: &mut Connection,
        smb_path: &str,
        bytes: &[u8],
        mode: WriteMode,
    ) -> FrameAnswer {
        let Ride { tree, ran_on, on } = ride;
        // `CreateNew` asks for `FileCreate`, so a name someone else took while the
        // source drained is refused whole, and never replaced.
        let result = match mode {
            WriteMode::CreateNew | WriteMode::CreateNewInFreshFolder => {
                tree.write_file_compound_exclusive(conn, smb_path, bytes).await
            }
            WriteMode::CreateOrReplace => tree.write_file_compound(conn, smb_path, bytes).await,
        };
        if !matches!(&result, Err(e) if is_behind_dfs_link(e)) {
            return FrameAnswer {
                result,
                through_link: false,
            };
        }
        let linked = self
            .inner
            .link_write_compound(ran_on, on, tree, smb_path, bytes, mode)
            .await;
        FrameAnswer {
            result: linked.unwrap_or(result),
            through_link: true,
        }
    }

    /// The bytes a frame at `smb_path` wrote, or its failure, once whatever it left
    /// there is dealt with.
    ///
    /// ❗ **Deletes by name only on [`Leftover::Kept`]**: the new file is still
    /// there and it's this write's own. After `Removed`, what's at the name is
    /// someone else's. `Unknown` says nobody can tell, so it stays, and the error
    /// says so. Anything else, a write that may replace included, says nothing
    /// about whose file is there.
    pub(super) async fn settle_frame(
        &self,
        ride: Ride<'_>,
        smb_path: &str,
        answer: FrameAnswer,
    ) -> Result<u64, VolumeError> {
        match &answer.result {
            Err(Error::CompoundWriteFailed {
                leftover: Leftover::Kept,
                ..
            }) => {
                if answer.through_link {
                    // On the client that wrote it: a link can lead to several
                    // servers, each client remembers its own pick, and another
                    // server's file at this name isn't ours.
                    let Ride { tree, ran_on, on } = ride;
                    let _ = self.inner.link_delete_file(ran_on, on, tree, smb_path).await;
                } else {
                    self.partial_deleter(smb_path)().await;
                }
            }
            Err(Error::CompoundWriteFailed { leftover, .. }) if *leftover != Leftover::Removed => {
                warn!(
                    "SmbVolume: a small write to path={:?} failed ({leftover}); leaving whatever is there",
                    LogPrivate::file_path(smb_path)
                );
            }
            _ => {}
        }
        self.handle_smb_result("write_from_stream(compound)", smb_path, ride.ran_on, answer.result)
    }

    /// Puts what the source carries beside its bytes on the file at `smb_path`, by
    /// path, after its CLOSE: a write's own CLOSE stamps the server's dates over
    /// any set before it. The xattrs go first, since a stream write moves the
    /// file's date on `streams_xattr`.
    ///
    /// A refusal keeps the server's; `Err` is a lost connection, with the file
    /// whole. ❌ No cleanup on it: the name may be the person's own.
    pub(super) async fn put_metadata_by_path(
        &self,
        ride: Ride<'_>,
        conn: &mut Connection,
        smb_path: &str,
        carried: &CarriedForWrite,
        (confirmed, through_link): (u64, bool),
    ) -> Result<ClosedWriter, VolumeError> {
        let Ride { tree, ran_on, on } = ride;
        let xattrs = &carried.carried.xattrs;
        let xattrs_kept = self
            .put_copied_xattrs(tree, conn, smb_path, ran_on, xattrs, through_link)
            .await?;
        let mut times_refused = false;
        if let Some(times) = carried.times {
            let linked = match through_link {
                true => self.inner.link_set_times(ran_on, on, tree, smb_path, times).await,
                false => None,
            };
            let stamp = match linked {
                Some(stamp) => stamp,
                // Behind a link, that's a session that was replaced: the path's own
                // refusal, which keeps the server's dates.
                None => tree.set_times(conn, smb_path, times).await,
            };
            times_refused = !self.stamp_taken(smb_path, ran_on, stamp)?;
        }
        Ok(ClosedWriter {
            xattrs_kept,
            times_refused,
            confirmed,
        })
    }

    /// Inherent body for the `write_and_land` trait method.
    pub(super) fn write_and_land_impl<'a>(
        &'a self,
        temp: &'a AppPath,
        final_path: &'a AppPath,
        length: StreamLength,
        mut stream: Box<dyn VolumeReadStream>,
        on_progress: OnProgress<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<LandedWrite, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let (temp_path, name) = (self.to_smb_path(temp)?, self.to_smb_path(final_path)?);
            let TransferLease {
                tree,
                mut conn,
                ran_on,
                on,
            } = self.transfer_lease().await?;
            // `max_write`, ❌ not today's `quick_write_limit`: the caller comes with
            // a promise made on an earlier reading of it.
            let max_write = conn
                .params()
                .map_or(super::write_stream::ASSUMED_MAX_WRITE, |p| u64::from(p.max_write_size));
            let fits = |size: &u64| super::write_stream::fits_one_compound_write(max_write, *size);
            let Some(size) = length.known().filter(fits) else {
                return self
                    .write_from_stream_impl(temp, WriteMode::CreateOrReplace, length, stream, on_progress)
                    .await
                    .map(LandedWrite::OnTemp);
            };
            let ride = Ride {
                tree: &tree,
                ran_on,
                on: &on,
            };
            let carried = self.carried_for_write(&*stream);
            self.inner.write_checkpoints.forget(&temp_path);
            let bytes = drained(&mut *stream, size, &name, on_progress).await?;
            let modified_at = stream.modified_at();
            let unstaged = Unstaged {
                name: &name,
                final_path,
                bytes: &bytes,
                carried: &carried,
                modified_at,
            };
            if self.inner.staging_refused.beside(&name) {
                return self.write_unstaged(ride, &mut conn, unstaged, false).await;
            }

            let mut result = tree.write_file_then_rename(&mut conn, &temp_path, &name, &bytes).await;
            let through_link = matches!(
                &result,
                Err(Error::WriteThenRenameFailed { source, .. }) if is_behind_dfs_link(source)
            );
            if through_link
                && let Some(linked) = self
                    .inner
                    .link_write_then_rename(ran_on, &on, &tree, (&temp_path, &name), &bytes)
                    .await
            {
                result = linked;
            }
            let (outcome, source) = match result {
                Ok(confirmed) => {
                    self.changed_on_share(&name);
                    let closed = self
                        .put_metadata_by_path(ride, &mut conn, &name, &carried, (confirmed, through_link))
                        .await;
                    return Ok(match closed {
                        Ok(closed) => {
                            LandedWrite::Landed(self.written(final_path, closed, &carried, modified_at).await)
                        }
                        Err(lost) => LandedWrite::CutOff(lost),
                    });
                }
                Err(Error::WriteThenRenameFailed { outcome, source }) => (outcome, *source),
                // smb2 promises the one above; read as a write that got nowhere.
                Err(other) => (WriteThenRenameOutcome::BeforeRename, other),
            };

            if refuses_staging(outcome, &source) {
                info!(
                    "SmbVolume: the server won't let path={:?} be renamed into place; writing it at its name",
                    LogPrivate::file_path(&name)
                );
                let temp_left = outcome == WriteThenRenameOutcome::RenameRefused;
                return self.write_unstaged(ride, &mut conn, unstaged, temp_left).await;
            }
            // smb2 turned the frame down before anything went out: the window shrank
            // since the promise. A temp can take the bytes streamed.
            if matches!(source, Error::CreditStarvation { .. }) {
                let closed = self.stream_drained(ride, conn, &temp_path, &bytes, &carried).await?;
                return Ok(LandedWrite::OnTemp(
                    self.written(temp, closed, &carried, modified_at).await,
                ));
            }
            // About the file at its name once the temp is whole.
            let about = match outcome {
                WriteThenRenameOutcome::BeforeRename => &temp_path,
                _ => &name,
            };
            let failed = self.handle_smb_result("write_and_land", about, ran_on, Err::<(), _>(source));
            let Err(error) = failed else {
                unreachable!("an error maps to an error");
            };
            match outcome {
                WriteThenRenameOutcome::BeforeRename => Err(error),
                WriteThenRenameOutcome::NameTaken | WriteThenRenameOutcome::RenameRefused => {
                    Ok(LandedWrite::RenameRefused(error))
                }
                // Unanswered, and whatever else smb2 may come to say: look at both.
                _ => Ok(LandedWrite::CutOff(error)),
            }
        })
    }

    /// The way a folder that won't rename gets its small files: one frame at the
    /// final name, which has to be free. A cut inside that frame can leave a short
    /// file there, which nothing in such a folder could prevent.
    ///
    /// The folder is remembered only once this worked: one nobody may write to
    /// refuses the same way, and says nothing about staging.
    async fn write_unstaged(
        &self,
        ride: Ride<'_>,
        conn: &mut Connection,
        file: Unstaged<'_>,
        temp_left: bool,
    ) -> Result<LandedWrite, VolumeError> {
        let answer = self
            .send_one_frame(ride, conn, file.name, file.bytes, WriteMode::CreateNew)
            .await;
        let through_link = answer.through_link;
        let confirmed = match self.settle_frame(ride, file.name, answer).await {
            Ok(confirmed) => confirmed,
            Err(lost) if lost.transport_fault().is_some() => {
                return Ok(LandedWrite::Unstaged(UnstagedWrite::Unanswered(lost)));
            }
            Err(refused) => return Err(refused),
        };
        if self.inner.staging_refused.note_beside(file.name) {
            warn!(
                "SmbVolume: folder={:?} takes new files but won't rename or delete them, so small ones go straight to their names there from now on",
                LogPrivate::dir_path(folder_of(file.name))
            );
        }
        self.changed_on_share(file.name);
        let closed = self
            .put_metadata_by_path(ride, conn, file.name, file.carried, (confirmed, through_link))
            .await;
        Ok(LandedWrite::Unstaged(match closed {
            Ok(closed) => UnstagedWrite::Landed {
                written: self
                    .written(file.final_path, closed, file.carried, file.modified_at)
                    .await,
                temp_left,
            },
            Err(lost) => UnstagedWrite::Unanswered(lost),
        }))
    }
}

/// A drained small file, on its way to its final name.
struct Unstaged<'a> {
    name: &'a str,
    final_path: &'a AppPath,
    bytes: &'a [u8],
    carried: &'a CarriedForWrite,
    modified_at: Option<std::time::SystemTime>,
}

#[cfg(test)]
#[path = "small_write_test.rs"]
mod small_write_test;
