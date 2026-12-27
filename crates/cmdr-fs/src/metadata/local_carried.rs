//! What a local file carries, read for a copy onto LOCAL disk: [`CarriedMetadata`], except a
//! resource fork too large to hold in memory, which stays at the source and streams across.
//!
//! A resource fork is an xattr (`com.apple.ResourceFork`), but unlike the others it can be
//! hundreds of MB (old Mac apps, fonts, some media), and a copy reading it whole holds all of
//! it in memory, times the files copying at once. macOS lets the fork alone be read and written
//! in slices (`fgetxattr` / `fsetxattr` take a position for it), so a large one goes
//! chunk by chunk from the source's fd to the staged item, in [`super::apply_staged_local`]'s
//! xattr step. ❌ Never a cap that drops the fork instead: that turns a memory cost into lost
//! data.

use std::fs::{File, Metadata};

use super::{CarriedMetadata, platform};

/// A resource fork larger than this stays at its source and streams across; a smaller one is
/// read whole like any xattr. 16 MiB: the cap the archive codec holds a sidecar's fork to
/// (`cmdr-archive`'s `apple_double.rs`), well past the KB-to-few-MB forks most files carry, so
/// streaming costs nothing extra for them.
pub const FORK_STREAM_THRESHOLD: u64 = 16 * 1024 * 1024;

/// What the local file a copy holds open carries, for a copy onto local disk
/// ([`super::apply_staged_local`]). Borrows the source's handle: a fork past
/// [`FORK_STREAM_THRESHOLD`] is read off it only as it's written.
///
/// ❗ Local disk only. A destination that needs every xattr's bytes in hand (a share, an
/// archive) takes a [`CarriedMetadata`] from [`CarriedMetadata::of_local_file_wanting`].
#[derive(Debug)]
pub struct LocalCarried<'src> {
    carried: CarriedMetadata,
    fork: Option<SourceFork<'src>>,
}

/// A resource fork left at its source: the handle to read it off, and its length.
#[derive(Debug, Clone, Copy)]
pub(super) struct SourceFork<'src> {
    pub(super) file: &'src File,
    pub(super) len: u64,
}

impl<'src> LocalCarried<'src> {
    /// What `file` carries, off the handle the copy already holds and the `meta` its `fstat`
    /// returned: [`CarriedMetadata::of_local_file_wanting`] with every class, except that a
    /// resource fork past [`FORK_STREAM_THRESHOLD`] is measured, never read. A file with no
    /// xattrs costs one `flistxattr`; only a file with a resource fork pays one more call, to
    /// measure it.
    pub fn read(file: &'src File, meta: &Metadata) -> Self {
        let (xattrs, fork_len) = platform::local_xattrs_leaving_large_fork(file);
        Self {
            carried: CarriedMetadata {
                xattrs,
                ..CarriedMetadata::of_local_stat(meta)
            },
            fork: fork_len.map(|len| SourceFork { file, len }),
        }
    }

    /// Everything read into memory: every class, every xattr but a large resource fork.
    pub fn carried(&self) -> &CarriedMetadata {
        &self.carried
    }

    /// The length of the resource fork left at the source, if one was.
    #[cfg(test)]
    pub fn streamed_fork_len(&self) -> Option<u64> {
        self.fork.map(|fork| fork.len)
    }

    pub(super) fn fork(&self) -> Option<SourceFork<'src>> {
        self.fork
    }
}
