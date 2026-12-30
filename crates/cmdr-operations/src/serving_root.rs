//! A start's paths, spelled at the root their share answers at now.
//!
//! On Windows one share can be reached at `Z:/`, at a second letter, and at `//server/share/`, all
//! under one id (#1905). The engine compares paths as text and reads through the one volume the id
//! names, so two spellings of one file would be two files to it (a move onto itself would delete
//! it), and a path spelled at another root would read as gone. So a start takes every path to the
//! active root first; the host says which roots are this share's
//! (`OperationVolumes::share_root_move`), and answers for no other volume.
//!
//! A phone has two spellings for one folder on every host: its rows say `/DCIM`, its root says
//! `mtp://{device}/{storage}`, and a destination is anchored at the root. So a transfer that stays on
//! one volume takes both ends to the spelling its rows carry (`Volume::listing_path`): the sources
//! ([`Operations::transfer_root`]) and the folder they land in ([`Operations::landing_beside`]).
//! ❌ Never to the root's spelling: what a walk lists under a source carries the rows' one, and the
//! checks before a move removes anything compare the two.

use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::app_paths::RootMove;
use cmdr_fs::volume::{Volume, VolumeId};

use super::Operations;
use super::source_binding::ExpectedSources;
use super::types::VolumeCopyConfig;
use super::wire_paths::{distinct_sources, text_without_trailing_separators};

/// Where one volume's paths go ([`Operations::serving_root`]), asked once per start.
pub(crate) struct ServingRoot {
    /// The share's roots, where it has more than one.
    moved: Option<RootMove>,
    /// The volume whose rows' spelling the paths take ([`Operations::transfer_root`]).
    as_rows_of: Option<Arc<dyn Volume>>,
}

impl ServingRoot {
    /// `path` at the active root and as the rows spell it, or as it came.
    pub(crate) fn place(&self, path: AppPathBuf) -> AppPathBuf {
        let moved = self.moved.as_ref().and_then(|roots| roots.rebase(&path.wire()));
        let path = moved.and_then(|text| AppPathBuf::from_wire(&text).ok()).unwrap_or(path);
        match &self.as_rows_of {
            Some(volume) => volume.listing_path(&path),
            None => path,
        }
    }

    /// [`Self::place`] over a start's sources.
    pub(crate) fn places(&self, paths: Vec<AppPathBuf>) -> Vec<AppPathBuf> {
        paths.into_iter().map(|path| self.place(path)).collect()
    }

    /// [`Self::place`] for a destination still in text. A volume-relative one stays as it is.
    pub(crate) fn place_text(&self, text: String) -> String {
        (self.moved.as_ref().and_then(|roots| roots.rebase(&text))).unwrap_or(text)
    }

    /// A caller's binding, keyed as its sources are after [`Self::places`].
    pub(crate) fn bound(&self, expected: Option<ExpectedSources>) -> Option<ExpectedSources> {
        if self.moved.is_none() && self.as_rows_of.is_none() {
            return expected;
        }
        expected.map(|expected| expected.placed(|path| self.place(path)))
    }
}

/// A copy's or move's request as its route takes it ([`Operations::placed_transfer`]).
pub(crate) struct PlacedTransfer {
    pub(crate) source_paths: Vec<AppPathBuf>,
    pub(crate) dest_path: String,
    pub(crate) config: VolumeCopyConfig,
    pub(crate) expected_sources: Option<ExpectedSources>,
}

impl Operations {
    /// Both ends of a transfer at the roots their volumes answer at, with everything keyed by a
    /// source moved along. A path the list names twice is one item (`wire_paths::distinct_sources`),
    /// and `x/link/` names the link, ❌ never its target (`wire_paths.rs`): the route trims the
    /// sources as it hands them on.
    pub(crate) async fn placed_transfer(
        &self,
        (source_volume_id, source_paths): (&VolumeId, Vec<AppPathBuf>),
        (dest_volume_id, dest_path): (&VolumeId, String),
        config: VolumeCopyConfig,
        expected_sources: Option<ExpectedSources>,
    ) -> PlacedTransfer {
        let root = self.transfer_root(source_volume_id, dest_volume_id).await;
        let leaves = config.leaves.placed(|path| root.place(path));
        let dest_path = self.serving_root(dest_volume_id).await.place_text(dest_path);
        PlacedTransfer {
            source_paths: distinct_sources(root.places(source_paths)),
            dest_path: text_without_trailing_separators(dest_path),
            config: VolumeCopyConfig { leaves, ..config },
            expected_sources: root.bound(expected_sources),
        }
    }

    /// Where the paths a start got for `volume_id` go. ❗ The first thing a start asks: it also
    /// registers a cloud drive nothing had registered yet ([`Self::adopt_unregistered`]).
    pub(crate) async fn serving_root(&self, volume_id: &VolumeId) -> ServingRoot {
        self.adopt_unregistered(volume_id).await;
        self.serving_root_again(volume_id)
    }

    /// [`Self::serving_root`] for an operation that already started.
    pub(crate) fn serving_root_again(&self, volume_id: &VolumeId) -> ServingRoot {
        ServingRoot {
            moved: self.host().volumes().share_root_move(volume_id),
            as_rows_of: None,
        }
    }

    /// [`Self::serving_root`] for the sources of a transfer from `source` to `dest`: on one volume,
    /// also as its rows spell them, which is how [`Self::landing_beside`] spells the destination.
    pub(crate) async fn transfer_root(&self, source: &VolumeId, dest: &VolumeId) -> ServingRoot {
        let root = self.serving_root(source).await;
        ServingRoot {
            as_rows_of: self.one_volume(source, dest),
            ..root
        }
    }

    /// The anchored folder a transfer lands in, spelled as [`Self::transfer_root`] spells its
    /// sources. Any other pair of volumes keeps the anchored path. ❗ Last: anchoring again puts the
    /// root's spelling back.
    pub(crate) fn landing_beside(&self, source: &VolumeId, dest: &VolumeId, landing: AppPathBuf) -> AppPathBuf {
        match self.one_volume(source, dest) {
            Some(volume) => volume.listing_path(&landing),
            None => landing,
        }
    }

    /// The volume both ids name, or `None` for two.
    fn one_volume(&self, source: &VolumeId, dest: &VolumeId) -> Option<Arc<dyn Volume>> {
        (source == dest).then(|| self.host().volumes().get(source)).flatten()
    }

    /// Gives the host its one chance to register `volume_id` where nothing is
    /// (`OperationVolumes::adopt_unregistered`), for a start whose paths need no
    /// [`Self::serving_root`].
    pub(crate) async fn adopt_unregistered(&self, volume_id: &VolumeId) {
        let volumes = self.host().volumes();
        if volumes.get(volume_id).is_none() {
            volumes.adopt_unregistered(volume_id).await;
        }
    }
}
