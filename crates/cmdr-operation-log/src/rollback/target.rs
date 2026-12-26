//! Where an inverse acts, and what a volume's "not there" means for it. Pure helpers
//! the acts (`inverse.rs`, `tags.rs`), the runner's progress, and the bookkeeping all
//! share, kept in a leaf so none of them depends on another for them.

use std::borrow::Cow;
use std::path::Path;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::staging::BULK_RENAME_TEMP_PREFIX;
use cmdr_fs::volume::{Volume, VolumeId};

use super::super::store::RollbackUnit;
use super::super::types::SkipReason;
use super::ItemResult;

/// The (volume, path) a removal inverse targets: the item's dest (the copy /
/// created path), falling back to source when no dest was recorded.
pub(super) fn removal_target<P>(unit: &RollbackUnit<P>) -> (&VolumeId, &P) {
    match (&unit.dest_volume_id, &unit.dest_path) {
        (Some(vol), Some(path)) => (vol, path),
        _ => (&unit.source_volume_id, &unit.source_path),
    }
}

/// A unit's path as the journal spells it, for the books the planner writes back (the
/// inverse op's rows, a skip's example name, the progress line, the confirm's places). A
/// refused row holds its stored text; a typed path writes its own spelling (`wire()`), escapes
/// and all, the text every row written since the escape mark holds. A person reads any of it
/// through `shown()` / `shownName`.
pub(super) trait StoredPath: PartialEq {
    /// The text the journal holds for this path.
    fn stored(&self) -> Cow<'_, str>;
}

impl StoredPath for AppPathBuf {
    fn stored(&self) -> Cow<'_, str> {
        self.wire()
    }
}

impl StoredPath for String {
    fn stored(&self) -> Cow<'_, str> {
        Cow::Borrowed(self)
    }
}

/// The leaf of a stored path, split as the journal splits one (`std::path`'s rule over the
/// stored text, which is what every row's dir and name were made by).
pub(super) fn stored_leaf<P: StoredPath>(path: &P) -> Option<String> {
    let stored = path.stored();
    Path::new(stored.as_ref())
        .file_name()
        .map(|leaf| leaf.to_string_lossy().into_owned())
}

/// What a person knows `unit`'s item by: the name it carries now, or, on a rotation's private
/// name (`rotation.rs`), the one it's about to get back. ❌ Never show the private one.
pub(super) fn known_name<P: StoredPath>(unit: &RollbackUnit<P>) -> Option<String> {
    stored_leaf(removal_target(unit).1)
        .filter(|name| !name.starts_with(BULK_RENAME_TEMP_PREFIX))
        .or_else(|| stored_leaf(&unit.source_path))
}

/// How deep a stored path sits, counted as the journal's `std::path` reading counts it
/// (its root's own components included), so the folder sweep's deepest-first order across
/// every root kind is the one it always was.
pub(super) fn stored_depth<P: StoredPath>(path: &P) -> usize {
    let stored = path.stored();
    Path::new(stored.as_ref()).components().count()
}

/// A stored path's (dir, name), split as [`stored_leaf`] splits it.
pub(super) fn stored_split<P: StoredPath>(path: &P) -> (String, String) {
    let stored = path.stored();
    let split = Path::new(stored.as_ref());
    let name = split
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = split
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    (dir, name)
}

/// The verdict for an item a volume answered "not there" about, given every
/// `(volume, path)` side the reversal touches.
///
/// A volume refuses a path above its own root as `NotFound`, and a remote place's
/// root can be narrowed after the operation ran (`crates/cmdr-network/DETAILS.md` § "Editing a
/// connected place"). An item there is NOT gone: it sits where the operation left
/// it, out of the volume's reach, and counting it as reversed reports an undo that
/// removed nothing. So it fails safe; only a path every side still serves can be
/// already gone. Containment is by whole names (the app path's `starts_with`), so
/// `/share/tmp2` isn't under `/share/tmp`.
pub(super) fn missing_item(sides: &[(&dyn Volume, &AppPath)]) -> ItemResult {
    if sides.iter().all(|(volume, path)| path.starts_with(volume.root())) {
        ItemResult::Skipped(SkipReason::AlreadyGone)
    } else {
        ItemResult::Skipped(SkipReason::Failed)
    }
}

/// The verdict for a restore whose item is gone from BOTH sides: `Vanished`, under the same
/// containment rule as [`missing_item`] (a path a narrowed root no longer reaches isn't gone).
pub(super) fn vanished_item(sides: &[(&dyn Volume, &AppPath)]) -> ItemResult {
    match missing_item(sides) {
        ItemResult::Skipped(SkipReason::AlreadyGone) => ItemResult::Skipped(SkipReason::Vanished),
        out_of_reach => out_of_reach,
    }
}

#[cfg(test)]
mod tests {
    use cmdr_fs::volume::InMemoryVolume;

    use super::*;

    /// "Already gone" needs a path every side's root still reaches, by whole names. A
    /// recorded path holding a `..` sits under no root: `Path::starts_with` read
    /// `/Volumes/x/../y` as under `/Volumes/x`, though it names `/Volumes/y`, outside it,
    /// so the undo credited a removal it never checked. It fails safe now.
    #[test]
    fn only_a_path_its_root_reaches_by_whole_names_is_already_gone() {
        let volume = InMemoryVolume::new("t").with_root("/Volumes/x");
        let sides = |path: &AppPath| missing_item(&[(&volume, path)]);
        assert!(matches!(
            sides(cmdr_fs::app_path!("/Volumes/x/a")),
            ItemResult::Skipped(SkipReason::AlreadyGone)
        ));
        assert!(matches!(
            sides(cmdr_fs::app_path!("/Volumes/xa")),
            ItemResult::Skipped(SkipReason::Failed)
        ));
        assert!(matches!(
            vanished_item(&[(&volume, cmdr_fs::app_path!("/Volumes/x/a"))]),
            ItemResult::Skipped(SkipReason::Vanished)
        ));
        // A `..` never reaches here: the typed reading refuses it as `UnreadablePath`
        // (`store/rollback_unit.rs`), so no act or verdict ever reads it.
        assert!(AppPathBuf::from_wire("/Volumes/x/../y").is_err());
    }

    /// The journal's spelling of a typed path is its own spelling, escapes and all, so the
    /// inverse op's rows (written after the escape mark, so read `Live`) read back as the very
    /// path the planner acted on, whichever alphabet its volume's namer escaped a literal
    /// escape-range code point with (#1831: they wrote the literal text, which a live reading
    /// turns into a different name).
    #[test]
    fn a_typed_path_is_stored_as_its_own_spelling_and_reads_back_live() {
        use cmdr_fs::app_path::Namer;
        // A device's scheme path, which reads as an app path on every host (a POSIX `/d`
        // is no app path on Windows).
        let held = "mtp://mtp-0-1/65537/d/caf\u{10FEC3}\u{10FEA9}.txt";
        for namer in [Namer::Bytes, Namer::Units] {
            let typed = AppPathBuf::from_literal_store(held, namer).expect("an app path");
            assert_ne!(typed.as_str(), held, "{namer:?} escapes the literal code points");
            assert_eq!(typed.stored(), typed.wire(), "{namer:?}");
            assert_eq!(
                AppPathBuf::from_wire(&typed.stored()).expect("reads back live"),
                typed,
                "{namer:?}"
            );
            let leaf = stored_leaf(&typed).expect("a leaf");
            assert_eq!(
                Some(leaf.as_str()),
                typed.file_name().map(|name| name.wire()).as_deref()
            );
        }
        let plain = AppPathBuf::from_wire("mtp://mtp-0-1/65537/d/a.txt").expect("an app path");
        assert!(matches!(plain.stored(), Cow::Borrowed("mtp://mtp-0-1/65537/d/a.txt")));
        assert_eq!(
            stored_split(&plain),
            ("mtp://mtp-0-1/65537/d".to_string(), "a.txt".to_string())
        );
    }
}
