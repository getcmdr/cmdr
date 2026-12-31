//! What a move that ended leaves of the cut it was pasted from: the items to put back on the
//! clipboard, in the cut's order. How they get there is `clipboard/platform/`.
//!
//! ❗ A paste moves whatever has a cut path, so a path stays only when its item surely does: ❌ never
//! one the move reported gone (whatever has that name now is somebody else's), and any other only
//! once its source says it's there. A server or phone that can't say keeps the item, and the next paste
//! asks. Why, and the local exception: `clipboard/DETAILS.md` § "What a stopped move leaves".

use std::path::PathBuf;
use std::time::Duration;

use cmdr_agent_tools::place::{VolumeFacts, VolumeKind};
use cmdr_fs::deadline::{Raced, race_detached};
use cmdr_fs::volume::{VolumeError, VolumeId};
use cmdr_operation_log::types::OperationId;
use futures_util::StreamExt;
use tauri_specta::Event as _;

use crate::clipboard::CutLeft;
use crate::clipboard::cut_paste::CutEnd;
use crate::clipboard::remote::EntryMark;

/// `cut-rest-left`: a paste of cut files brought some of them and stopped, and the clipboard holds the others
/// now, still cut, a folder that arrived in part among them. Sent once they're there, so after the move's own ending, and never when the clipboard
/// had moved on.
#[derive(Debug, Clone, serde::Serialize, specta::Type, tauri_specta::Event)]
#[tauri_specta(event_name = "cut-rest-left")]
#[serde(rename_all = "camelCase")]
pub struct CutRestLeft {
    operation_id: String,
}

/// Tells the windows that the rest of a cut is on the clipboard, after the move `OperationId` names.
pub(super) type TellRestLeft = Box<dyn FnOnce(OperationId) + Send>;

pub(super) fn tell_windows(app: tauri::AppHandle) -> TellRestLeft {
    Box::new(move |operation_id| {
        let left = CutRestLeft {
            operation_id: operation_id.to_string(),
        };
        if let Err(error) = left.emit(&app) {
            log::warn!(target: "clipboard", "Couldn't say that the rest of a cut is on the clipboard: {error}");
        }
    })
}

/// `paste-checks-phone`: a paste asks a phone which of a cut's items are still on it, which can take
/// seconds. Carries nothing; the paste's own answer ends it.
#[derive(Debug, Clone, serde::Serialize, specta::Type, tauri_specta::Event)]
#[tauri_specta(event_name = "paste-checks-phone")]
pub struct PasteChecksPhone;

/// Tells the windows that a paste checks a phone.
pub(super) type TellChecksPhone = Box<dyn FnOnce() + Send>;

/// What the windows hear of a paste of files on a server or a phone.
pub(super) type Tellers = (TellRestLeft, TellChecksPhone);

pub(super) fn tellers(app: &tauri::AppHandle) -> Tellers {
    let to_ask = app.clone();
    let checks_phone = Box::new(move || {
        if let Err(error) = PasteChecksPhone.emit(&to_ask) {
            log::warn!(target: "clipboard", "Couldn't say that a paste checks a phone: {error}");
        }
    });
    (tell_windows(app.clone()), checks_phone)
}

/// Whether `volume_id` is a phone.
pub(super) fn is_a_phone(facts: &VolumeFacts, volume_id: &VolumeId) -> bool {
    let kind = facts
        .volumes
        .iter()
        .find(|fact| fact.id == *volume_id)
        .map(|fact| fact.kind);
    matches!(kind, Some(VolumeKind::Mtp | VolumeKind::Adb))
}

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

/// Which of a cut's LOCAL items stay on it. `found` holds what the source said about each, `None` for one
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

pub(super) fn keep<T>(items: Vec<T>, stays: &[bool]) -> Vec<T> {
    items
        .into_iter()
        .zip(stays)
        .filter_map(|(item, stays)| stays.then_some(item))
        .collect()
}

/// What a move left of a cut of files on a server or a phone.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RemoteLeft {
    /// The items that stay cut, in the cut's order.
    pub(crate) paths: Vec<String>,
    /// The ones of them nobody could ask about. ❗ They may have moved, so ❌ no paste moves them
    /// before it asked.
    pub(crate) unsure: Vec<String>,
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

    /// Every spelling an operation may report the items by.
    pub(crate) fn places(&self) -> Vec<String> {
        self.paths.iter().chain(&self.as_rows).cloned().collect()
    }

    /// The cut's items, in order.
    pub(crate) fn paths(&self) -> &[String] {
        &self.paths
    }

    /// Without the items Cmdr took another way since it put the entry `mark` names on the clipboard.
    pub(crate) fn without_left(self, mark: &EntryMark) -> Self {
        let left = crate::clipboard::left_the_entry(mark, self.paths.iter().zip(&self.as_rows));
        let stays: Vec<bool> = left.into_iter().map(|left| !left).collect();
        Self {
            volume_id: self.volume_id,
            paths: keep(self.paths, &stays),
            as_rows: keep(self.as_rows, &stays),
        }
    }

    /// Whether one of these items is on the clipboard's cut still, ❌ not taken another way meanwhile.
    /// `mark` names any entry that held the cut.
    pub(crate) fn waits(self, mark: &EntryMark) -> bool {
        crate::clipboard::cut_paste::entry_now(mark).is_some_and(|held| {
            let left = self.without_left(&held).paths;
            !crate::clipboard::cut_paste::still_on(&held, left).is_empty()
        })
    }

    /// The items the move took, as the cut spells them.
    pub(crate) fn taken(&self, end: &CutEnd) -> Vec<String> {
        let items = self.paths.iter().zip(&self.as_rows);
        items
            .filter(|(path, as_row)| end.took(path) || end.took(as_row))
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// The items that stay cut: none when it's used up.
    pub(crate) async fn left(self, end: CutEnd) -> RemoteLeft {
        if end == CutEnd::UsedUp {
            return RemoteLeft {
                paths: Vec::new(),
                unsure: Vec::new(),
            };
        }
        let asks: Vec<_> = self
            .paths
            .iter()
            .zip(&self.as_rows)
            .map(|(path, as_row)| {
                let is_gone = end.took(path) || end.took(as_row);
                ask_unless_gone(self.volume_id.clone(), path.clone(), is_gone)
            })
            .collect();
        // ❌ No deadline: dropping a phone's answer halfway wedges the phone. A late one finds the
        // clipboard moved on and changes nothing.
        let found: Vec<Option<Found>> = futures_util::stream::iter(asks).buffered(ASKED_AT_ONCE).collect().await;
        remote_left(self.paths, &found)
    }
}

/// `found` as for [`stays`]. An item without an answer stays, as an unsure one.
fn remote_left(paths: Vec<String>, found: &[Option<Found>]) -> RemoteLeft {
    let unsure: Vec<bool> = found.iter().map(|item| *item == Some(Found::NoAnswer)).collect();
    let stay: Vec<bool> = found
        .iter()
        .map(|item| matches!(item, Some(Found::There | Found::NoAnswer)))
        .collect();
    RemoteLeft {
        unsure: keep(paths.clone(), &unsure),
        paths: keep(paths, &stay),
    }
}

/// The ones of `paths` that are surely gone from their volume, asked again for a paste. ❌ None when
/// the volume takes longer than `budget`: the asking goes on by itself, since dropping it wedges a
/// phone, and the paste asks the person either way. `checks_phone` hears it when that's a
/// phone.
pub(super) async fn gone_by_now(
    (facts, volume_id): (&VolumeFacts, VolumeId),
    paths: Vec<String>,
    budget: Duration,
    checks_phone: TellChecksPhone,
) -> Vec<String> {
    if is_a_phone(facts, &volume_id) {
        checks_phone();
    }
    let asked = async move {
        let asks = paths.into_iter().map(|path| {
            let volume_id = volume_id.clone();
            async move { (ask_volume(&volume_id, &path).await == Found::Gone).then_some(path) }
        });
        let asks: Vec<_> = asks.collect();
        let gone: Vec<Option<String>> = futures_util::stream::iter(asks).buffered(ASKED_AT_ONCE).collect().await;
        gone.into_iter().flatten().collect()
    };
    match race_detached(budget, asked).await {
        Raced::Answered(Ok(gone)) => gone,
        Raced::Answered(Err(_)) | Raced::StillRunning(_) => Vec::new(),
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
    let CutEnd::Stopped { gone, .. } = &end else {
        return CutLeft::UsedUp;
    };
    let found: Vec<Option<Found>> = natives
        .iter()
        .zip(paths)
        .map(|(native, path)| (!end.took(path)).then(|| ask_disk(native)))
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

    /// The phone went away halfway: whatever it can't say stays, and is known as unsure.
    #[test]
    fn a_remote_item_without_an_answer_stays_unsure() {
        let paths = ["there", "reported", "gone", "silent"].map(str::to_string).to_vec();
        let left = remote_left(paths, &[THERE, None, GONE, NO_ANSWER]);
        assert_eq!(left.paths, ["there", "silent"]);
        assert_eq!(left.unsure, ["silent"]);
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
