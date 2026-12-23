//! Whether an original that isn't on a local disk wears something its archive doesn't hold. A
//! compress writes no sidecar for one (`archive_edit/fresh_zip.rs`), so anything a person would
//! miss (`would_be_missed`) keeps it. A local one is judged beside its `lstat` (`packed_originals.rs`).

use std::collections::HashMap;
use std::time::Duration;

use cmdr_archive::mutator::{FINDER_INFO_XATTR, apple_double_would_be_missed, may_be_missed, would_be_missed};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_error::LogError;
use cmdr_fs::volume::{Volume, VolumeError, XattrReadMode};

/// How many items one ask covers: enough that a slow server answers them together, few enough
/// that the answers are still fresh when the last of them goes.
const ASKED_TOGETHER: usize = 256;
/// The longest `._name` read whole, as long as any sidecar in an archive.
const LONGEST_SIDECAR: u64 = 16 * 1024 * 1024;

/// Whether each of `paths` is without anything a person would miss, in order. A path that couldn't
/// say isn't. No frame on a volume that stores no xattrs.
///
/// # Errors
///
/// When the volume went away or the operation stopped: ask again, ❌ never read as an answer.
pub(crate) async fn are_plain(volume: &dyn Volume, paths: &[AppPathBuf]) -> Result<Vec<bool>, VolumeError> {
    let mut plain = Vec::with_capacity(paths.len());
    // An item whose only candidate is its Finder Info, which mostly says nothing.
    let mut unsure = Vec::new();
    for (index, names) in volume.list_xattrs_many(paths).await.into_iter().enumerate() {
        let names = match names {
            Ok(names) => names,
            Err(error) => {
                // One that's gone has nothing left to lose; its delete finds that out.
                plain.push(matches!(settle(error)?, VolumeError::NotFound(_)));
                continue;
            }
        };
        let mut worth = names.iter().filter(|name| may_be_missed(name)).peekable();
        let only_finder_info = worth.peek().is_some() && worth.all(|name| name == FINDER_INFO_XATTR);
        if only_finder_info {
            unsure.push(index);
        }
        plain.push(!names.iter().any(|name| may_be_missed(name)));
    }
    let asked: Vec<AppPathBuf> = unsure.iter().map(|index| paths[*index].clone()).collect();
    if !asked.is_empty() {
        let infos = volume
            .read_xattr_many(&asked, FINDER_INFO_XATTR, XattrReadMode::Verified)
            .await;
        for (index, info) in unsure.into_iter().zip(infos) {
            plain[index] = match info {
                Ok(info) => info.is_none_or(|info| !would_be_missed(FINDER_INFO_XATTR, &info)),
                Err(error) => matches!(settle(error)?, VolumeError::NotFound(_)),
            };
        }
    }
    Ok(plain)
}

/// An error that's an answer about one path, or the `Err` that ends the ask.
fn settle(error: VolumeError) -> Result<VolumeError, VolumeError> {
    if error.transport_fault().is_some() || matches!(error, VolumeError::Cancelled(_)) {
        return Err(error);
    }
    log::debug!(target: "delete", "an original's attributes didn't read: {}", LogError(&error));
    Ok(error)
}

/// Whether the `._name` file at `path`, which the archive doesn't have, is without anything
/// a person would miss. One that can't be read, or isn't an AppleDouble file, isn't.
///
/// # Errors
///
/// As [`are_plain`].
pub(crate) async fn is_plain_sidecar(
    volume: &dyn Volume,
    path: &AppPath,
    listed: &FileEntry,
) -> Result<bool, VolumeError> {
    if listed.size.is_none_or(|size| size > LONGEST_SIDECAR) {
        return Ok(false);
    }
    let read = async {
        let mut stream = volume.open_read_stream(path).await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend(chunk?);
            if bytes.len() as u64 > LONGEST_SIDECAR {
                return Ok(None);
            }
        }
        Ok::<_, VolumeError>(Some(bytes))
    };
    match read.await {
        Ok(bytes) => Ok(bytes.is_some_and(|bytes| !apple_double_would_be_missed(&bytes))),
        Err(error) => settle(error).map(|_| false),
    }
}

/// The answers of the last ask, each good for one use.
// DEFAULT-OK: nothing asked yet
#[derive(Default)]
pub(crate) struct Answers {
    plain: HashMap<AppPathBuf, bool>,
    asked_at: Option<crate::rt::Instant>,
    took: Duration,
}

impl Answers {
    /// Whether `file` is without anything a person would miss. Asks about the files `with_later` names
    /// in the same go (`file` first, [`ASKED_TOGETHER`] at most), and again once the answers are
    /// over `fresh` old (ten times what an ask takes, for a slow server).
    ///
    /// # Errors
    ///
    /// As [`are_plain`].
    pub(crate) async fn is_plain(
        &mut self,
        volume: &dyn Volume,
        file: &AppPath,
        with_later: impl FnOnce(usize) -> Vec<AppPathBuf>,
        fresh: Duration,
    ) -> Result<bool, VolumeError> {
        let stale = self
            .asked_at
            .is_none_or(|at| crate::rt::since(at) > fresh.max(self.took * 10));
        if !stale && let Some(plain) = self.plain.remove(file) {
            return Ok(plain);
        }
        let asked = with_later(ASKED_TOGETHER);
        let asked_at = crate::rt::now();
        let answers = are_plain(volume, &asked).await?;
        self.took = crate::rt::since(asked_at);
        self.asked_at = Some(asked_at);
        self.plain = asked.into_iter().zip(answers).collect();
        Ok(self.plain.remove(file).unwrap_or(false))
    }

    /// Lets go of every answer: the server went away since.
    pub(crate) fn forget(&mut self) {
        self.plain.clear();
    }
}
