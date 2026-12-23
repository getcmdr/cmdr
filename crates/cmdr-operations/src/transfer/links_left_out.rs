//! Links a local copy or cross-drive move leaves out, because the destination's
//! file system can't hold one (FAT, exFAT): each is one counted skip
//! (`SkipReason::LinkNotHeld`), and everything else arrives (#1843).
//!
//! The volume engine's half is `volume/link_carry.rs`; both count into
//! `state.skip_counts` and name into `state.skips`, so an ending reads the same
//! whichever engine ran.
//!
//! A selected link with nothing beside it is refused instead
//! (`WriteOperationError::LinksNotSupported`): there's nothing else to carry on
//! for, and the dialog says what to do.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_operation_log::types::SkipReason;

use crate::overwrite::try_out_link;
use crate::state::{FileInfo, WriteOperationState};
use crate::types::{SkipCause, WriteOperationError};
use crate::validation::path_exists_or_is_symlink;

/// What one operation knows about its destination and links, and which it left out.
pub(in crate::transfer) struct LinksLeftOut {
    /// The person picked one link and nothing else.
    alone: bool,
    /// The destination's answer, once a link has asked it.
    held: Option<bool>,
    left_out: HashSet<PathBuf>,
}

impl LinksLeftOut {
    pub(in crate::transfer) fn new(sources: &[PathBuf], files: &[FileInfo]) -> Self {
        let alone = matches!((sources, files), ([source], [file]) if file.is_symlink && file.path == *source);
        Self {
            alone,
            held: None,
            left_out: HashSet::new(),
        }
    }

    /// Whether the destination can't hold the link that would land at `dest`, known
    /// BEFORE its name is asked about: a person never answers a clash for a link that
    /// can't land, and no `name (1)` is reserved for one. A free name costs nothing here
    /// (making the link there is the question); a taken one is asked once per operation,
    /// on a temp beside it that goes at once.
    ///
    /// Only the typed "holds no links" counts. Any other refusal (no permission, Windows
    /// wanting Developer Mode) is left to the landing, which reports it as it always did.
    pub(in crate::transfer) fn refused_at(
        &mut self,
        state: &Arc<WriteOperationState>,
        dest: &Path,
        make_link: impl FnOnce(&Path) -> Result<(), WriteOperationError>,
    ) -> bool {
        if self.held.is_none() && path_exists_or_is_symlink(dest) {
            self.note_answer(&try_out_link(state, state.scope().host().announce(dest), make_link));
        }
        self.held == Some(false)
    }

    /// Reads the destination's answer off a link that was made, or wasn't.
    pub(in crate::transfer) fn note_answer(&mut self, made: &Result<(), WriteOperationError>) {
        match made {
            Ok(()) => self.held = Some(true),
            Err(WriteOperationError::LinksNotSupported { .. }) => self.held = Some(false),
            Err(_) => {}
        }
    }

    /// Leaves `source` out: named for an agent, counted for the person.
    ///
    /// # Errors
    ///
    /// `LinksNotSupported` at `dest` when it's all the person picked.
    pub(in crate::transfer) fn leave_out(
        &mut self,
        state: &WriteOperationState,
        source: &Path,
        dest: &Path,
    ) -> Result<(), WriteOperationError> {
        if self.alone {
            return Err(WriteOperationError::LinksNotSupported {
                path: crate::wire_paths::engine_text(dest),
            });
        }
        state
            .skips
            .record(crate::wire_paths::engine_text(source), SkipCause::Link);
        state.skip_counts.note(Some(SkipReason::LinkNotHeld), 1);
        self.left_out.insert(source.to_path_buf());
        Ok(())
    }

    /// The links left out so far.
    pub(in crate::transfer) fn paths(&self) -> &HashSet<PathBuf> {
        &self.left_out
    }

    /// Why nothing of `source` landed, when it's a link that was left out. ❌ Nothing for
    /// a folder: what stayed behind in one can have several reasons.
    pub(in crate::transfer) fn reason_for(&self, source: &Path) -> Option<SkipReason> {
        self.left_out.contains(source).then_some(SkipReason::LinkNotHeld)
    }
}
