//! [`OutageVolume::forwarding`]: the outage double as a transparent wrapper.
//! Every capability and every answer is the inner volume's, so an outage
//! composes with whichever backend the inner double plays (an S3-shaped one
//! that publishes whole, an MTP-shaped one with a window of one); the wrapper
//! adds only the session.
//!
//! Routing, method by method, through the full forward
//! (`forward_volume_methods!`):
//!
//! - **The session** (lane, connection state and generation, retirement and
//!   rejoining, reconnects) is the outage's. It owns its `lane_key` in both modes: the outage wait joins by
//!   lane, and the lane is the session the outage drops.
//! - **The calls the outage fires its arms on** (listings, stats, writes,
//!   renames, deletes, read opens, scans, space) go through it, and so do the
//!   methods whose trait default is built on them (`list_directory_for_scan`,
//!   `open_read_stream_for_copy`, `delete_files`, …), so a drop armed at a call
//!   fires however the engine reaches it. `InMemoryVolume` overrides none of
//!   those but `delete_files`, whose override only records the batch.
//! - **Every other call answering a `Result`** forwards behind the session gate,
//!   so a session that's down refuses it at once, as a real share does.
//! - **Everything else** (capabilities, names, the server-copy test) forwards
//!   as is.

use super::{Fut, OutageVolume};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{InMemoryVolume, Presence, VolumeError};
use std::ops::Deref;
use std::sync::Arc;

/// What [`OutageVolume::forwarding`] builds: the outage's arming API (through
/// `Deref`) over the inner volume's answers. The SMB arming calls
/// (`replace_atomically`, `publish_whole`, `copy_on_the_server`, `serve_as`)
/// panic here: set the inner volume's knob instead.
pub(crate) struct ForwardingOutageVolume {
    outage: OutageVolume,
    inner: Arc<InMemoryVolume>,
}

impl OutageVolume {
    /// An outage double that answers every capability as `inner` does
    /// (module docs). [`wrap`](Self::wrap) keeps the SMB shape.
    pub(crate) fn forwarding(inner: Arc<InMemoryVolume>, lane: &str) -> Arc<ForwardingOutageVolume> {
        let mut outage = Self::new(Arc::clone(&inner), lane);
        outage.shape_is_the_inners = true;
        Arc::new(ForwardingOutageVolume { outage, inner })
    }
}

impl Deref for ForwardingOutageVolume {
    type Target = OutageVolume;

    fn deref(&self) -> &OutageVolume {
        &self.outage
    }
}

impl ForwardingOutageVolume {
    /// How many copies the inner volume's server made
    /// (`InMemoryVolume::with_copy_within`): a server copy here is the inner's.
    pub(crate) fn server_copies(&self) -> usize {
        self.inner.server_copies()
    }

    /// The session's answer, which every gated call checks first.
    fn session_gate(&self) -> Result<(), VolumeError> {
        self.outage.gate()
    }
}

crate::forward_volume_methods!(impl Volume for ForwardingOutageVolume, inner => every_other_method,
    outage => [
        lane_key, connection_state, connection_generation, retirement, rejoin_as_superseded, attempt_reconnect,
        reconnect_with_credentials,
        remember_sign_in,
        list_directory, list_directory_with_cancel, list_directory_for_pane, list_directory_for_refresh,
        list_directory_as_source, list_directory_for_scan,
        get_metadata, exists, is_directory, entry_kind,
        create_file, create_directory, create_directory_all, apply_metadata,
        delete, delete_with_cancel, delete_directory, delete_files, rename, tally_subtree,
        get_space_info, get_live_space_info,
        open_read_stream, open_read_stream_with_hint, open_read_stream_for_copy, open_read_stream_for_scan,
        resume_read_stream,
        scan_for_copy, scan_for_copy_batch, scan_for_copy_batch_with_boundary, scan_for_conflicts,
        write_from_stream, write_and_land,
    ];
    gated by session_gate => [
        read_link_target, create_symlink, node_identity, find_stored_spelling, rename_work, write_xattr,
        remove_xattr, share_link, open_sequential_extract, get_space_info_at, open_read_stream_at_offset,
        read_range, open_random_reader, continue_write_from_stream, flush_writes, copy_within, copy_on_server,
    ]
{
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// The inner's answer while the session is up; a down session answers what
    /// a stat it refused says.
    fn presence<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Presence> {
        Box::pin(async move {
            match self.session_gate() {
                Ok(()) => self.inner.presence(path).await,
                Err(down) => Presence::of(&Err::<FileEntry, _>(down)),
            }
        })
    }
});

#[cfg(test)]
#[path = "outage_volume_test_support_forwarding_tests.rs"]
mod tests;
