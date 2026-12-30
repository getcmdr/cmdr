//! What a move that ended leaves of the cut it was pasted from: the items to put back on the
//! clipboard, in the cut's order. How they get there is `clipboard/platform/`.
//!
//! ❗ A paste moves whatever has a cut path, so a path stays only when its item surely does: ❌ never
//! one the move reported gone (whatever has that name now is somebody else's), and any other only
//! once its source says it's there. Why, and the one exception: `clipboard/DETAILS.md` § "What a
//! stopped move leaves".

use std::path::PathBuf;

use cmdr_fs::volume::{VolumeError, VolumeId};
use futures_util::StreamExt;

use crate::clipboard::CutLeft;
use crate::clipboard::cut_paste::CutEnd;

/// How many items a server or phone is asked about at once.
const ASKED_AT_ONCE: usize = 8;

/// What the source says about one item of the cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    There,
    Gone,
    /// It couldn't say: the server or phone is away, or refused.
    NoAnswer,
}

/// Which of the cut's items stay on it. `found` holds what the source said about each, `None` for one
/// the move reported gone, which nobody asks about. `took_some`: whether it reported any.
fn stays(found: &[Option<Found>], took_some: bool) -> Vec<bool> {
    let something_left = took_some || found.iter().any(|item| matches!(item, None | Some(Found::Gone)));
    found
        .iter()
        .map(|item| match item {
            Some(Found::There) => true,
            None | Some(Found::Gone) => false,
            // As far as anyone knows the move took nothing (the server went away first), so the cut is
            // the one it was.
            Some(Found::NoAnswer) => !something_left,
        })
        .collect()
}

fn keep<T>(items: Vec<T>, stays: &[bool]) -> Vec<T> {
    items
        .into_iter()
        .zip(stays)
        .filter_map(|(item, stays)| stays.then_some(item))
        .collect()
}

/// A cut of files on a server or a phone, as a paste read it.
pub(crate) struct RemoteCut {
    volume_id: VolumeId,
    paths: Vec<String>,
    /// The same items as the volume's rows spell them, which is how a move within it reports them: a
    /// phone's `mtp://…/65537/DCIM` is `/DCIM` there.
    as_rows: Vec<String>,
}

impl RemoteCut {
    /// The cut of `paths` on `volume_id`. ❗ Made at the read, while the volume is there to spell them.
    pub(crate) fn new(volume_id: VolumeId, paths: Vec<String>) -> Self {
        let volume = crate::volume_registry::get_volume_manager().get(&volume_id);
        let as_row = |path: &String| {
            let app = crate::wire_path::on_volume(path).ok()?;
            Some(volume.as_ref()?.listing_path(&app).wire().into_owned())
        };
        let as_rows = paths
            .iter()
            .map(|path| as_row(path).unwrap_or_else(|| path.clone()))
            .collect();
        Self {
            volume_id,
            paths,
            as_rows,
        }
    }

    /// The items that stay cut, in order: none when it's used up.
    pub(crate) async fn left(self, end: CutEnd) -> Vec<String> {
        let CutEnd::Stopped { gone } = end else {
            return Vec::new();
        };
        let asks: Vec<_> = self
            .paths
            .iter()
            .zip(&self.as_rows)
            .map(|(path, as_row)| {
                let is_gone = gone.contains(path) || gone.contains(as_row);
                ask_unless_gone(self.volume_id.clone(), path.clone(), is_gone)
            })
            .collect();
        // ❌ No deadline: dropping a phone's answer halfway wedges the phone. A late one finds the
        // clipboard moved on and changes nothing.
        let found: Vec<Option<Found>> = futures_util::stream::iter(asks).buffered(ASKED_AT_ONCE).collect().await;
        keep(self.paths, &stays(&found, !gone.is_empty()))
    }
}

async fn ask_unless_gone(volume_id: VolumeId, path: String, gone: bool) -> Option<Found> {
    if gone {
        return None;
    }
    Some(ask_volume(&volume_id, &path).await)
}

async fn ask_volume(volume_id: &VolumeId, path: &str) -> Found {
    let Some(volume) = crate::volume_registry::get_volume_manager().get(volume_id) else {
        return Found::NoAnswer;
    };
    let Ok(path) = crate::wire_path::on_volume(path) else {
        return Found::NoAnswer;
    };
    match volume.fresh_metadata(&path).await {
        Ok(_) => Found::There,
        Err(VolumeError::NotFound(_)) => Found::Gone,
        Err(_) => Found::NoAnswer,
    }
}

/// What's left of a cut of local files, `natives` as the clipboard held them and `paths` the same as
/// app paths. Blocks on the disk.
pub(super) fn of_local(natives: Vec<PathBuf>, paths: &[String], end: CutEnd) -> CutLeft {
    let CutEnd::Stopped { gone } = end else {
        return CutLeft::UsedUp;
    };
    let found: Vec<Option<Found>> = natives
        .iter()
        .zip(paths)
        .map(|(native, path)| (!gone.contains(path)).then(|| ask_disk(native)))
        .collect();
    CutLeft::Files(keep(natives, &stays(&found, !gone.is_empty())))
}

fn ask_disk(native: &std::path::Path) -> Found {
    if std::fs::symlink_metadata(native).is_ok() {
        Found::There
    } else if super::clipboard::moved_away(native) {
        Found::Gone
    } else {
        Found::NoAnswer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THERE: Option<Found> = Some(Found::There);
    const GONE: Option<Found> = Some(Found::Gone);
    const NO_ANSWER: Option<Found> = Some(Found::NoAnswer);

    #[test]
    fn only_what_is_surely_there_stays_once_something_left() {
        assert_eq!(stays(&[THERE, None, GONE, THERE], true), [true, false, false, true]);
        assert_eq!(stays(&[THERE, None, NO_ANSWER], true), [true, false, false]);
        assert_eq!(stays(&[GONE, NO_ANSWER], false), [false, false]);
    }

    /// The server went away before the move took anything: the cut is still good for later.
    #[test]
    fn a_cut_nothing_left_stays_whole_when_its_source_is_silent() {
        assert_eq!(stays(&[NO_ANSWER, THERE, NO_ANSWER], false), [true, true, true]);
    }

    /// A pulled stick says "not found" for its files too.
    #[test]
    fn a_missing_drive_is_no_answer() {
        let native = crate::test_support::TestDir::new("clipboard_rest_disk");
        std::fs::write(native.join("here.txt"), b"x").expect("a file");
        assert_eq!(ask_disk(&native.join("here.txt")), Found::There);
        assert_eq!(ask_disk(&native.join("gone.txt")), Found::Gone);
        assert_eq!(ask_disk(&native.join("unplugged").join("a.txt")), Found::NoAnswer);
    }
}
