//! What a landing or an unstaged write the transport cut off did, settled
//! once the destination is back (`volume_outage.rs`).
//!
//! **The ambiguity.** A rename or a delete over a network share whose reply
//! never arrives may or may not have happened: the drop can land before the
//! server saw the request, or after it performed it. Asked again blind, a rename
//! that happened meets our OWN file at the name, and a landing onto a name the
//! caller believed free refuses that as a clash nobody resolved
//! (`staged_write.rs::land`): a copy that waited out the outage then failed with
//! `DestinationExists` over the file it had just written. The live-SMB cell
//! `crates/cmdr-operations/tests/backend_suites/smb_outage_test.rs::smb_integration_a_copy_waits_out_a_dropped_network_and_finishes`
//! hit it whenever the cut fell inside a landing. So the landing stops at the
//! step the transport cut off (`staged_write::LandingError::CutOff`), and
//! `CutOffLanding::resume` settles it from what the destination shows.
//!
//! **A temp still whole is landed again, ❌ never streamed again.** The settle
//! picks up where the cut left off: after a claimed name's clearing delete went
//! through (the temp is then the only copy at the destination), the rename
//! alone once the name is empty (a file someone put there meanwhile makes it
//! refuse, and is never deleted), the clearing delete again only while the name
//! still holds the very entry the landing noted before its delete
//! ([`NameHeld`]; anything else there is a save that came after our delete, so
//! the rename alone); after a swap's move aside went through, the rename alone,
//! and the move again when the aside isn't there.
//!
//! **The proof a gone temp was ours.** The temp is a `.cmdr-tmp-<uuid>` name
//! this operation minted, and only two things ever take it away: our landing
//! rename, and our own discard. So once the destination is back, a landing
//! whose temp is gone counts as done exactly when all three hold:
//!
//! - nothing of ours discarded it (the landing notes every discard it asks
//!   for, which is why `land` never discards after a transport fault: on a
//!   stale error the delete would reach a fresh session and find the landed
//!   temp gone);
//! - the temp is gone from the destination, so something moved it, and the only
//!   move ever asked for it was ours, onto `final_path`;
//! - `final_path` holds what we wrote, so nothing replaced it while the share
//!   was away: a file of exactly our size for a rename-first landing, which
//!   cleared nothing; ❗ exactly the source's bytes, compared in full
//!   ([`holds_the_source`]), once the way may have been cleared or the
//!   original moved, since a swap whose temp someone removed can leave the
//!   user's OLD file at the name, maybe at the same size. With no source to
//!   compare against (a one-pass extract), a gone temp after a cleared way or
//!   a move aside never counts as landed.
//!
//! Anything short of that (a stat that fails, a size that differs, a folder at
//! the name) is NOT proof, and the file runs again the way it did before: a
//! name someone else took meets the landing's ordinary clash refusal. ❌ Never
//! loosen the checks into "something is at the name": a file claimed by mistake
//! goes into the rollback ledger as ours, and an undo would delete it.
//!
//! **A compare races the work's stop.** Re-reading a multi-GB file on both
//! sides takes minutes, so every byte compare here ends the moment
//! `stop_work` fires (#577), answering [`CompareEnded::Stopped`]: ❌ never "the
//! bytes match", and ❌ never "they differ" either, which would run the file
//! again or put a swap's original back. The caller ends as the stop it is, and
//! what the landing left stays recorded for the volume's next arrival.
//!
//! **A proof the transport cuts off is no answer either.** A server that just
//! dropped one call often drops the next, so a stat or a compare that meets the
//! transport says so ([`CompareEnded::CutOff`]), and the caller waits and settles
//! again.
//!
//! **A write with no temp.** A create at the FINAL name (`WriteMode::CreateNew`: an
//! object store's PUT, or a small file on a share that lets nobody rename or
//! delete, `volume::UnstagedWrite`) has the same ambiguity and no temp to read it from. Run
//! again blind, its `CreateNew` meets our own file and refuses it. So the next
//! attempt first asks [`settle_unanswered_create`], which counts the file done
//! only when the name holds a file of exactly our size whose bytes are the
//! source's, compared in full. The name was free when the conflict check
//! looked, our create to it went unanswered, and what's there now is
//! byte-for-byte what we sent. ❌ Never on size alone, and never on the mtime:
//! a share's write stamps the source's dates in a separate request after it,
//! which an unanswered write never reached. A 0-byte file our CREATE left
//! without its WRITE, or a file someone else saved, isn't the source's bytes,
//! so it stays the ordinary clash. For the same reason a settled create hands
//! back the source's [`WriteStamp`]: the caller puts it on by path (idempotent),
//! so the file never keeps the server's date silently.

use cmdr_fs::app_path::AppPath;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::metadata::{CarriedMetadata, MetadataClasses};
use cmdr_fs::volume::{Volume, VolumeError, VolumeReadStream, WriteMode};
use tokio_util::sync::CancellationToken;

/// Whether this attempt's write, made in `write_mode` (`StagedWrite::write_mode`),
/// was a create at the FINAL name (an unstaged `CreateNew`) that failed on the
/// transport, so the server may have completed it anyway: the next attempt must
/// [`settle_unanswered_create`] first.
///
/// Takes the mode, ❌ not the `StagedWrite`: the landing in
/// `staged_write_landing.rs` calls into this module, so naming the type here
/// would weld the two into a module cycle.
pub(super) fn create_went_unanswered(write_mode: WriteMode, failed_with: &VolumeError) -> bool {
    matches!(write_mode, WriteMode::CreateNew | WriteMode::CreateNewInFreshFolder)
        && failed_with.transport_fault().is_some()
}

/// What a write puts on its file beyond the bytes, as the destination's own
/// write would have: the source's date and the classes the destination keeps on
/// a write, flags narrowed to the ones it stages (the rest wait for the landing,
/// `landed_flags.rs`).
pub(crate) struct WriteStamp {
    pub(super) carried: CarriedMetadata,
    pub(super) modified: Option<std::time::SystemTime>,
}

impl WriteStamp {
    /// What `dest`'s write of `stream` would have stamped.
    pub(super) fn of(stream: &dyn VolumeReadStream, dest: &dyn Volume) -> Self {
        let caps = dest.metadata_caps();
        let mut carried = stream.metadata(caps.stores);
        carried.flags = carried.flags.intersection(caps.staged_flags);
        Self {
            carried,
            modified: stream.modified_at(),
        }
    }

    /// Puts it on the file at `path`, which has its final name. Idempotent. Answers
    /// what the destination refused, for the caller to count, ❌ never dropped
    /// silently.
    pub(super) async fn put_on(&self, dest: &dyn Volume, path: &AppPath) -> MetadataClasses {
        dest.apply_metadata(path, &self.carried, self.modified)
            .await
            .refused_classes()
    }
}

/// What stood at a claimed name as the landing set out to clear it, so the
/// settle of a clearing delete whose reply was lost can tell "it never reached
/// the server" (the same entry is still there) from "it went through, and
/// someone saved at the name during the outage" (anything else, which the
/// settle ❌ never clears).
///
/// Both stats ask the SAME backend about the SAME name the same way
/// (`get_metadata`), so they report the same fields, and a coarse clock
/// truncates both alike: whole-struct equality is exact, and a field a backend
/// never reports is `None` on both sides. What it can miss is a same-size save
/// inside one tick of the destination's clock (whole seconds) on a backend with
/// no node id, which needs our delete AND their save inside that one second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NameHeld {
    is_directory: bool,
    is_symlink: bool,
    size: Option<u64>,
    modified_at: Option<u64>,
    inode: Option<u64>,
}

impl NameHeld {
    pub(super) fn of(entry: &FileEntry) -> Self {
        Self {
            is_directory: entry.is_directory,
            is_symlink: entry.is_symlink,
            size: entry.size,
            modified_at: entry.modified_at,
            inode: entry.inode,
        }
    }
}

/// Why a byte compare ended without an answer. Neither proves anything, so
/// neither is ❌ ever folded into "the bytes match" or "they differ".
#[derive(Clone, Debug)]
pub(super) enum CompareEnded {
    /// The work stopped (`WriteOperationState::stop_work`: a Cancel, or a
    /// sibling's failure): the caller ends without acting on the compare.
    Stopped,
    /// The transport cut the compare off: the caller waits and asks again. Read
    /// as "they differ", the file would run again and meet its own bytes at the
    /// name as somebody else's file.
    CutOff(VolumeError),
}

/// Settles an unstaged create of `size` bytes at `final_path` whose reply never
/// came: `Some` only when the file there is exactly the source's bytes, with the
/// [`WriteStamp`] the write may not have put on (its stamp is a later request,
/// and the drop may have cut it off). `None` leaves the name alone, so a file
/// that isn't provably ours meets the next attempt's `CreateNew` refusal.
/// `Err` when it ended without an answer.
pub(super) async fn settle_unanswered_create(
    source_volume: &Arc<dyn Volume>,
    source_path: &AppPath,
    size: u64,
    dest_volume: &Arc<dyn Volume>,
    final_path: &AppPath,
    stop: &CancellationToken,
) -> Result<Option<WriteStamp>, CompareEnded> {
    unless_stopped(stop, async {
        let streams = same_size_streams(source_volume, source_path, size, dest_volume, final_path).await?;
        let Some((ours, at_the_name)) = streams else {
            return Ok(None);
        };
        // Read before the compare consumes the stream: the open already holds it.
        let stamp = WriteStamp::of(&*ours, &**dest_volume);
        Ok(same_bytes(ours, at_the_name).await?.then_some(stamp))
    })
    .await
}

/// Whether `final_path` holds exactly the `size` bytes of `source_path`,
/// compared in full by re-reading both: the proof a landing whose temp is gone
/// after the way was cleared put our file there. A read either side refuses is
/// "can't prove it"; one the transport cut off is no answer at all.
///
/// ❗ Races `stop`: re-reading a multi-GB file twice takes minutes, and a Cancel
/// must not wait for it (#577).
pub(super) async fn holds_the_source(
    source_volume: &Arc<dyn Volume>,
    source_path: &AppPath,
    size: u64,
    dest_volume: &Arc<dyn Volume>,
    final_path: &AppPath,
    stop: &CancellationToken,
) -> Result<bool, CompareEnded> {
    unless_stopped(stop, async {
        match same_size_streams(source_volume, source_path, size, dest_volume, final_path).await? {
            Some((ours, at_the_name)) => same_bytes(ours, at_the_name).await,
            None => Ok(false),
        }
    })
    .await
}

/// `compare`, ended where it is the moment `stop` fires (its streams drop).
async fn unless_stopped<T>(
    stop: &CancellationToken,
    compare: impl Future<Output = Result<T, VolumeError>>,
) -> Result<T, CompareEnded> {
    tokio::select! {
        biased;
        () = stop.cancelled() => Err(CompareEnded::Stopped),
        answer = compare => answer.map_err(CompareEnded::CutOff),
    }
}

/// `answer`, with a refusal read as `None` ("can't prove it") and only a
/// transport fault, which is no answer, kept as the error.
pub(super) fn unless_cut_off<T>(answer: Result<T, VolumeError>) -> Result<Option<T>, VolumeError> {
    match answer {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.transport_fault().is_some() => Err(error),
        Err(_) => Ok(None),
    }
}

/// The source's stream, then the one at the name.
type BothStreams = (Box<dyn VolumeReadStream>, Box<dyn VolumeReadStream>);

/// Both files open for a compare, when `final_path` is a file of exactly
/// `size` bytes (the cheap check first).
async fn same_size_streams(
    source_volume: &Arc<dyn Volume>,
    source_path: &AppPath,
    size: u64,
    dest_volume: &Arc<dyn Volume>,
    final_path: &AppPath,
) -> Result<Option<BothStreams>, VolumeError> {
    let same_size = matches!(
        unless_cut_off(dest_volume.get_metadata(final_path).await)?,
        Some(entry) if !entry.is_directory && !entry.is_symlink && entry.size == Some(size)
    );
    if !same_size {
        return Ok(None);
    }
    let ours = unless_cut_off(source_volume.open_read_stream_with_hint(source_path, Some(size)).await)?;
    let at_the_name = unless_cut_off(open_once_let_go(dest_volume, final_path).await)?;
    Ok(ours.zip(at_the_name))
}

/// The waits between two tries at a file somebody still holds, eight seconds in all.
const HELD_WAITS: [Duration; 6] = [
    Duration::from_millis(100),
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// Opens the file at `final_path`, asking again while it's in use. ❗ That's no answer yet: a server
/// that fell silent keeps the session that wrote the file for a moment after Cmdr has a new one, with
/// the file still open (Samba, 2026-12-24, `smb_silent_server_test.rs`). Read as "can't prove it", the
/// file ran again and met its own bytes as somebody else's.
async fn open_once_let_go(
    dest_volume: &Arc<dyn Volume>,
    final_path: &AppPath,
) -> Result<Box<dyn VolumeReadStream>, VolumeError> {
    for wait in HELD_WAITS {
        match dest_volume.open_read_stream(final_path).await {
            Err(held) if held.is_in_use() => crate::rt::time::sleep(wait).await,
            opened => return opened,
        }
    }
    dest_volume.open_read_stream(final_path).await
}

/// A landing's first rename: `temp` onto `final_path`, which has to be free. For a landing that was
/// cut off and is run again (`resumed`), it asks again while the temp is in use, for
/// [`open_once_let_go`]'s reason: a small upload's rename goes out on the handle that wrote the temp,
/// so the session that was lost before it ran can still have it open. Read as a refusal, a whole temp
/// went and the copy failed.
pub(super) async fn rename_onto_a_free_name(
    dest_volume: &Arc<dyn Volume>,
    temp: &AppPath,
    final_path: &AppPath,
    resumed: bool,
) -> Result<(), VolumeError> {
    for wait in HELD_WAITS.into_iter().filter(|_| resumed) {
        match dest_volume.rename(temp, final_path, false).await {
            Err(held) if held.is_in_use() => crate::rt::time::sleep(wait).await,
            renamed => return renamed,
        }
    }
    dest_volume.rename(temp, final_path, false).await
}

/// Whether two streams yield the same bytes, whatever their chunking. A read
/// either side refuses is "can't prove it", so `false`.
async fn same_bytes(mut a: Box<dyn VolumeReadStream>, mut b: Box<dyn VolumeReadStream>) -> Result<bool, VolumeError> {
    let (mut a_buf, mut a_at, mut b_buf, mut b_at) = (Vec::new(), 0, Vec::new(), 0);
    loop {
        let Some(a_more) = unless_cut_off(refill(&mut *a, &mut a_buf, &mut a_at).await)? else {
            return Ok(false);
        };
        let Some(b_more) = unless_cut_off(refill(&mut *b, &mut b_buf, &mut b_at).await)? else {
            return Ok(false);
        };
        if !a_more || !b_more {
            return Ok(!a_more && !b_more);
        }
        let n = (a_buf.len() - a_at).min(b_buf.len() - b_at);
        if a_buf[a_at..a_at + n] != b_buf[b_at..b_at + n] {
            return Ok(false);
        }
        a_at += n;
        b_at += n;
    }
}

/// Makes sure `buf[*at..]` holds unread bytes. `false` at the end of the stream.
async fn refill(stream: &mut dyn VolumeReadStream, buf: &mut Vec<u8>, at: &mut usize) -> Result<bool, VolumeError> {
    while *at >= buf.len() {
        match stream.next_chunk().await {
            Some(Ok(chunk)) => {
                *buf = chunk;
                *at = 0;
            }
            Some(Err(error)) => return Err(error),
            None => return Ok(false),
        }
    }
    Ok(true)
}
