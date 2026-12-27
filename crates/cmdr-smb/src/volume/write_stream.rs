//! Writing a stream into an SMB file: the inherent `write_from_stream_impl` body
//! the `write_from_stream` trait method in `volume_impl` delegates to. A write
//! that fits one frame goes to `small_write.rs`; an owned `FileWriter` streams
//! anything bigger. The size limit between the two is here, with the answer the
//! transfer layer asks about it (`write_is_single_shot_impl`). Reading a file as a
//! stream is `read_stream`.

use super::SmbVolume;
use super::checkpointed_write::{Kept, Streamed};
use super::dfs_links::is_behind_dfs_link;
use super::session::{LeaseOn, SessionLease, TransferLease};
use super::small_write::{OnProgress, Ride, drained};
use super::stamping::{source_times, stamped};
use super::state::RanOn;
use super::write_carries::{CarriedForWrite, ClosedWriter, WriteCarries};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::app_path::PathArithmetic;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{MetadataClasses, Xattr};
use cmdr_fs::volume::{MutationEvent, StreamLength, StreamWritten, Volume, VolumeError, VolumeReadStream, WriteMode};
use log::debug;
use std::pin::Pin;
use std::sync::Arc;

/// The `max_write_size` to assume when the session hasn't reported its
/// negotiated params. Every SMB2 dialect negotiates at least 64 KiB, so this is
/// the conservative floor rather than a guess.
pub(super) const ASSUMED_MAX_WRITE: u64 = 65536;

/// THE condition for the one-frame write (CREATE+WRITE+FLUSH in one compound, then
/// a standalone CLOSE): the write fits `limit`, and an empty file has no WRITE to
/// compound with, so it goes to the streaming writer.
///
/// One definition on purpose: `write_is_single_shot` answers with it on smb2's
/// `quick_write_limit`, and the writes branch on it.
///
/// The limit is what the uplink moves in 250 ms, a fixed budget for how long a
/// listing may wait behind one frame (apart from the headroom smb2's adaptive
/// write-behind window learns): one upload chunk (`smb2::UPLOAD_CHUNK_SIZE`,
/// 512 KiB) on a connection that hasn't measured its uplink, then `rate × 250 ms`
/// at the uplink's measured capacity, capped at `compound_write_limit`
/// (`max_write`, lowered to what half the credit window funds). A bigger frame
/// carries the whole file with no progress, queued ahead of every listing on
/// the connection: at 375 KB/s a `stat` waited 23 s
/// behind an 8 MiB upload, 1.5 s behind a streamed one (smb2's
/// `benchmarks/read-ahead/results/adaptive-uploads.md`, smb2 0.25.0, 2026-09-23).
/// smb2 owns that arithmetic.
pub(super) fn fits_one_compound_write(limit: u64, size: u64) -> bool {
    size > 0 && size <= limit
}

/// The limit `write_from_stream` sends one compound frame up to.
///
/// - A staging temp takes today's `quick_write_limit`: anything bigger streams,
///   which is safe on a temp, and a frame the window refuses streams too.
/// - A real name keeps `max_write`: a small file never streams there, since a
///   drop mid-stream leaves part of a file at the person's filename, for far
///   longer than one frame takes. A frame the window refuses fails the write with
///   nothing on the wire, and nothing at the name.
pub(super) fn one_frame_write_limit(dest_is_scratch: bool, max_write: u64, quick_write_limit: u64) -> u64 {
    if dest_is_scratch {
        quick_write_limit.min(max_write)
    } else {
        max_write
    }
}

/// Whether `dest` is one of Cmdr's scratch names (a `.cmdr-tmp-*` staging
/// temp), which a partial write can never make look like the user's file.
fn is_scratch_name(dest: &AppPath) -> bool {
    dest.file_name()
        .is_some_and(|name| cmdr_fs::staging::is_staging_temp_name(&name.wire()))
}

/// Opens the streaming writer `mode` asks for: `FileCreate` for a name that
/// must be new, `FileOverwriteIf` for one the caller may replace.
async fn open_file_writer(
    tree: &Arc<smb2::client::Tree>,
    conn: smb2::client::Connection,
    path: &str,
    mode: WriteMode,
) -> Result<smb2::client::stream::FileWriter, smb2::Error> {
    match mode {
        WriteMode::CreateNew | WriteMode::CreateNewInFreshFolder => tree.create_file_writer_exclusive(conn, path).await,
        WriteMode::CreateOrReplace => tree.create_file_writer(conn, path).await,
    }
}

impl SmbVolume {
    /// The negotiated `max_write_size` for the live session, or `None` when
    /// there isn't one.
    ///
    /// Reads the client's own connection rather than cloning a session: the
    /// clones `clone_session` hands out share the connection's negotiated
    /// params, so this is the same number the upload will see, for the price of
    /// a brief uncontended mutex and no wire traffic. Only tests size a payload
    /// off it, so a release build without `testing` leaves it out.
    #[cfg(any(test, feature = "testing"))]
    pub(super) async fn negotiated_max_write(&self) -> Option<u64> {
        let guard = self.inner.session.lock().await;
        guard
            .as_ref()
            .and_then(|s| s.client.params())
            .map(|p| p.max_write_size as u64)
    }

    /// The largest write worth sending as one compound frame right now (smb2's
    /// `quick_write_limit`, see [`fits_one_compound_write`]) on the connection a
    /// write would ride: the transfer session's while one is up, else the main
    /// session's. `None` when there's neither. No clone, no wire.
    ///
    /// A promise made on the main session's limit and then written on a freshly
    /// opened transfer session is covered: the real name keeps `max_write`, the
    /// same on both sessions of one server (`one_frame_write_limit`).
    async fn quick_write_limit(&self) -> Option<u64> {
        if let Some(limit) = self
            .inner
            .transfer
            .live
            .with_connection(|c| c.params().is_some().then(|| c.quick_write_limit()))
            .flatten()
        {
            return Some(limit);
        }
        let guard = self.inner.session.lock().await;
        guard
            .as_ref()
            .map(|s| &s.client)
            .filter(|c| c.params().is_some())
            .map(|c| c.connection().quick_write_limit())
    }

    /// [`open_file_writer`] on the lease's tree, or through the DFS link the
    /// path sits behind (`dfs_links.rs`): first, under a known link, skipping
    /// the refused open.
    async fn open_writer(
        &self,
        tree: &Arc<smb2::client::Tree>,
        conn: smb2::client::Connection,
        lease: (RanOn, &LeaseOn),
        path: &str,
        mode: WriteMode,
    ) -> Result<smb2::client::stream::FileWriter, smb2::Error> {
        if self.inner.link_paths.covers(path)
            && let Some(opened) = self.inner.open_link_writer(lease.0, lease.1, tree, path, mode).await
        {
            return opened;
        }
        match open_file_writer(tree, conn, path, mode).await {
            Err(e) if is_behind_dfs_link(&e) => self
                .inner
                .open_link_writer(lease.0, lease.1, tree, path, mode)
                .await
                .unwrap_or(Err(e)),
            opened => opened,
        }
    }

    /// Closes a streamed-into `writer`: the copied xattrs, then its dates, then
    /// `finish()`. Beside the open writer (a stream opens past its no-sharing
    /// handle) and before its dates, which then outlast the stream writes' own
    /// bump on `streams_xattr` (`DETAILS.md` § "Xattrs on copies"). On any
    /// failure it closes the handle first (`abort()`, or `finish()` already
    /// consumed it) and then runs `delete_partial`, so a half-written file never
    /// keeps the user's name, unless `kept` lets a transport fault leave it
    /// for a continuation (`SmbVolume::settle_partial`).
    pub(super) async fn close_writer<F: Future<Output = ()>>(
        &self,
        mut writer: smb2::client::stream::FileWriter,
        smb_path: &str,
        ran_on: RanOn,
        WriteCarries {
            tree,
            side_conn,
            carried,
        }: WriteCarries<'_>,
        kept: Option<Kept>,
        delete_partial: &impl Fn() -> F,
    ) -> Result<ClosedWriter, VolumeError> {
        let xattrs: &[Xattr] = &carried.carried.xattrs;
        let xattrs_kept = match self
            .put_copied_xattrs(tree, side_conn, smb_path, ran_on, xattrs, false)
            .await
        {
            Ok(kept) => kept,
            Err(ve) => {
                let _ = writer.abort().await;
                self.settle_partial(&ve, kept, smb_path, delete_partial).await;
                return Err(ve);
            }
        };
        let mut times_refused = false;
        if let Some(times) = carried.times {
            match self.stamp_writer(&mut writer, times, smb_path, ran_on).await {
                Ok(took) => times_refused = !took,
                Err(ve) => {
                    // The connection died under the stamp: the same cleanup as
                    // a failed chunk.
                    let _ = writer.abort().await;
                    self.settle_partial(&ve, kept, smb_path, delete_partial).await;
                    return Err(ve);
                }
            }
        }
        let finish_result = writer.finish().await;
        match self.handle_smb_result("write_from_stream(finish)", smb_path, ran_on, finish_result) {
            Ok(confirmed) => Ok(ClosedWriter {
                xattrs_kept,
                times_refused,
                confirmed,
            }),
            Err(ve) => {
                self.settle_partial(&ve, kept, smb_path, delete_partial).await;
                Err(ve)
            }
        }
    }

    /// What the write takes from the stream beside its bytes. The creation
    /// date and Hidden ride the dates' frame; Read-only waits for the landing
    /// (the copy's `apply_metadata`). The xattrs go on as named streams before
    /// the dates, on a share that has them (`copy_xattrs.rs`). A share has no
    /// mode.
    pub(super) fn carried_for_write(&self, stream: &dyn VolumeReadStream) -> CarriedForWrite {
        let wanted = self
            .metadata_caps()
            .stores
            .intersection(MetadataClasses::CREATED | MetadataClasses::FLAGS | MetadataClasses::XATTRS);
        let carried = stream.metadata(wanted);
        let times = source_times(stream.modified_at(), carried.created, carried.flags);
        CarriedForWrite { carried, times }
    }

    /// Best-effort delete of a partial file on a FRESH cloned session.
    ///
    /// Once a `FileWriter` is open and bytes have streamed into it, an early
    /// error (source read error, `write_chunk` / `finish` failure) would
    /// otherwise leave a half-written file at the real destination name
    /// (AGENTS.md principle #4: a failed copy must not leave corrupt bytes under
    /// the user's intended name). The delete runs on a fresh session because the
    /// writer's own connection may be gone. The caller MUST close the leaked
    /// write handle first (`writer.abort()` where the writer is still owned),
    /// else this delete hits a sharing violation against the still-open handle.
    pub(super) fn partial_deleter<'a>(
        &'a self,
        smb_path: &'a str,
    ) -> impl Fn() -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> + 'a {
        move || {
            Box::pin(async move {
                if let Ok(SessionLease {
                    tree,
                    mut conn,
                    generation,
                }) = self.clone_session().await
                {
                    match tree.delete_file(&mut conn, smb_path).await {
                        Ok(()) => self.delete_apple_double_sidecar(&tree, &conn, smb_path).await,
                        Err(e) if is_behind_dfs_link(&e) => {
                            let _ = self
                                .inner
                                .link_delete_file(generation.into(), &LeaseOn::Main, &tree, smb_path)
                                .await;
                        }
                        Err(_) => {}
                    }
                }
            })
        }
    }

    /// A write's last step: the listing patch, then its report.
    ///
    /// The patch comes from local knowledge so the destination pane sees the
    /// new file without waiting for a CHANGE_NOTIFY round-trip. The SMB watcher
    /// has a loss window between consecutive `next_events()` calls; relying on
    /// it alone left bulk cross-volume copies showing only a subset of the
    /// just-copied files until the user navigated away and back.
    pub(super) async fn written(
        &self,
        dest: &AppPath,
        closed: ClosedWriter,
        carried: &CarriedForWrite,
        modified_at: Option<std::time::SystemTime>,
    ) -> StreamWritten {
        if let Some((parent, name)) = super::paths::parent_and_row_name(dest)
            && let Some(parent_display) = self.display_path_for(parent)
        {
            self.notify_mutation(&self.inner.volume_id, &parent_display, MutationEvent::Created(name))
                .await;
        }
        stamped(
            closed.confirmed,
            &carried.carried,
            modified_at,
            closed.times_refused,
            closed.xattrs_kept,
        )
    }

    /// Inherent body for the `write_is_single_shot` trait method (thin delegator
    /// in `volume_impl`): whether a write of `size` bytes goes out in one frame.
    pub(super) async fn write_is_single_shot_impl(&self, size: u64) -> bool {
        match self.quick_write_limit().await {
            Some(limit) => fits_one_compound_write(limit, size),
            // No live session: no promise.
            None => false,
        }
    }

    /// Streams an already drained file onto a staging temp, for a frame the credit
    /// window couldn't fund. One frame's worth, so there's no checkpoint to keep.
    pub(super) async fn stream_drained(
        &self,
        ride: Ride<'_>,
        conn: smb2::client::Connection,
        temp: &str,
        bytes: &[u8],
        carried: &CarriedForWrite,
    ) -> Result<ClosedWriter, VolumeError> {
        debug!(
            "SmbVolume: the credit window can't fund one compound write; streaming the drained {} bytes to the staging temp instead",
            bytes.len()
        );
        let Ride { tree, ran_on, on } = ride;
        let delete_partial = self.partial_deleter(temp);
        // For the xattrs beside the writer, which owns `conn`.
        let mut side_conn = conn.clone();
        let opened = Box::pin(self.open_writer(tree, conn, (ran_on, on), temp, WriteMode::CreateOrReplace)).await;
        let mut writer = self.handle_smb_result("write_from_stream(open)", temp, ran_on, opened)?;
        let write_result = writer.write_chunk(bytes).await;
        if let Err(ve) = self.handle_smb_result("write_from_stream(write_chunk)", temp, ran_on, write_result) {
            // Writer still owned: abort (closes the leaked handle), then delete
            // the partial, then propagate the original error.
            let _ = writer.abort().await;
            delete_partial().await;
            return Err(ve);
        }
        let carries = WriteCarries {
            tree,
            side_conn: &mut side_conn,
            carried,
        };
        let closed = Box::pin(self.close_writer(writer, temp, ran_on, carries, None, &delete_partial)).await?;
        Ok(ClosedWriter {
            confirmed: bytes.len() as u64,
            ..closed
        })
    }

    /// Inherent body for the `write_from_stream` trait method (thin delegator in `volume_impl`).
    pub(super) fn write_from_stream_impl<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        mut stream: Box<dyn VolumeReadStream>,
        on_progress: OnProgress<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        // Lock-free streaming write path.
        //
        // Both branches below drive the upload on a cloned `Connection`
        // (cheap `Arc::clone`) and an `Arc<Tree>`. The client mutex is
        // held only for the few microseconds of `clone_session()`, never
        // for the upload itself. With smb2 0.9's owned `FileWriter`, N
        // concurrent `write_from_stream` calls on one `SmbVolume`
        // pipeline N WRITE chains over a single SMB session: smb2's
        // receiver task multiplexes responses by `MessageId`.
        //
        // This collapses the historical two-phase pattern (brief
        // `clone_session` for the fast-path → drop → long
        // session-mutex hold for the streaming fallback) into a single
        // clone. The old shape deadlocked under sustained concurrent
        // pressure; the regression test
        // `smb_integration_concurrent_streaming_writes_no_deadlock`
        // pins this shape.
        Box::pin(async move {
            let smb_path = self.to_smb_path(dest)?;

            debug!(
                "SmbVolume::write_from_stream: share={:?}, path={:?}, length={length:?}",
                LogPrivate::volume(&self.inner.share_name),
                LogPrivate::file_path(&smb_path)
            );

            // Acquire a lease once, up front, on the transfer session
            // (`transfer_session.rs`). Both the compound fast-path and the
            // streaming fallback drive their write on this same clone, and the
            // lease lives to the end of the write.
            let TransferLease {
                tree,
                mut conn,
                ran_on,
                on,
            } = self.transfer_lease().await?;
            let carried = self.carried_for_write(&*stream);
            let delete_partial = self.partial_deleter(&smb_path);
            // A temp of a staged write: never left behind by a checkpoint it
            // didn't reach, and carried on past one (`checkpointed_write.rs`).
            self.inner.write_checkpoints.forget(&smb_path);

            // One frame for a write that fits it: drain the source, then send
            // CREATE+WRITE+FLUSH as one compound, then a standalone CLOSE (2 RTTs
            // instead of 4; smb2 keeps the FLUSH last in its chain because servers
            // may fail an async op mid-chain, and Samba before 4.18 crashes on it).
            let dest_is_scratch = is_scratch_name(dest);
            let closed = 'write: {
                let max_write = conn
                    .params()
                    .map(|p| p.max_write_size as u64)
                    .unwrap_or(ASSUMED_MAX_WRITE);
                let limit = one_frame_write_limit(dest_is_scratch, max_write, conn.quick_write_limit());
                if length.known().is_some_and(|size| fits_one_compound_write(limit, size)) {
                    let size = length.known().expect("the compound branch requires a known length");
                    let buffer = drained(&mut *stream, size, &smb_path, on_progress).await?;
                    debug!(
                        "SmbVolume::write_from_stream: using compound fast-path ({} bytes)",
                        buffer.len()
                    );
                    let ride = Ride {
                        tree: &tree,
                        ran_on,
                        on: &on,
                    };
                    let answer = self.send_one_frame(ride, &mut conn, &smb_path, &buffer, mode).await;
                    if !(dest_is_scratch && matches!(answer.result, Err(smb2::Error::CreditStarvation { .. }))) {
                        let through_link = answer.through_link;
                        let confirmed = self.settle_frame(ride, &smb_path, answer).await?;
                        self.changed_on_share(&smb_path);
                        break 'write self
                            .put_metadata_by_path(ride, &mut conn, &smb_path, &carried, (confirmed, through_link))
                            .await?;
                    }
                    // The window shrank after the limit was read, and smb2
                    // refused the frame before anything reached the wire. A
                    // staging temp can take the bytes streamed; a real name can't,
                    // so that one surfaced the error above with nothing written,
                    // whichever `mode`. ❌ This is the ONLY way a drained buffer
                    // reaches the streaming writer here.
                    break 'write self.stream_drained(ride, conn, &smb_path, &buffer, &carried).await?;
                }

                // Streaming path for large / unknown-size writes. Drives the
                // owned `FileWriter` on the cloned `Connection` directly —
                // no client mutex is held while WRITEs are in flight, so N
                // concurrent large copies pipeline over one SMB session.
                // For the xattrs beside the writer, which owns `conn`.
                let mut side_conn = conn.clone();
                let writer_result = Box::pin(self.open_writer(&tree, conn, (ran_on, &on), &smb_path, mode)).await;
                let writer = self.handle_smb_result("write_from_stream(open)", &smb_path, ran_on, writer_result)?;
                self.changed_on_share(&smb_path);
                let streamed = Streamed {
                    smb_path: &smb_path,
                    ran_on,
                    length,
                    on_progress,
                    // A temp checkpoints so an outage can carry it on; the
                    // user's real name never streams a partial worth keeping.
                    continuable: dest_is_scratch,
                    created: None,
                };
                let carries = WriteCarries {
                    tree: &tree,
                    side_conn: &mut side_conn,
                    carried: &carried,
                };
                Box::pin(self.stream_into_writer(writer, &streamed, &mut *stream, carries, &delete_partial)).await?
            };

            Ok(Box::pin(self.written(dest, closed, &carried, stream.modified_at())).await)
        })
    }
}

#[cfg(test)]
#[path = "write_stream_test.rs"]
mod write_stream_test;
