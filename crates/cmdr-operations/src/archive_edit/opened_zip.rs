//! The zip an edit opens before it plans, and lands on or refuses: the calls into the mutator, with
//! its failures as an [`EditError`]. `DETAILS.md` § "Another app saves the zip during an edit".

use std::path::Path;

use cmdr_archive::mutator::{self, Changeset, OriginalZip};

use super::edit_error::{EditError, of_mutation};
use super::engine::MutatorHooks;

/// Opens the zip at `working` for an edit, ❗ before anything is planned against it:
/// the plan and the rewrite then stand on one zip, and one saved in between is
/// refused (`mutator::apply_to`), a wait for the person's answer included.
pub(super) fn open_for_edit(working: &Path) -> Result<OriginalZip, EditError> {
    OriginalZip::open(working).map_err(|e| of_mutation(working, e))
}

/// Applies `changeset` to `original`, opened at `working`.
pub(super) fn apply_edit(
    working: &Path,
    original: OriginalZip,
    changeset: &Changeset,
    hooks: &MutatorHooks,
) -> Result<(), EditError> {
    mutator::apply_to(original, changeset, hooks).map_err(|e| of_mutation(working, e))
}

/// Refuses unless the zip at `working` is still `original`, for an edit that needs no
/// rewrite and whose operation still removes something because of what the zip holds.
pub(super) fn still_the_same(working: &Path, original: &OriginalZip) -> Result<(), EditError> {
    original.ensure_unchanged().map_err(|e| of_mutation(working, e))
}
