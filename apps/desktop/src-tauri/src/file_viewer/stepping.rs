//! Next file and Previous file in the viewer: which folder a viewer window goes through, and
//! where in it the window is (#1136).
//!
//! A pane that opens a viewer registers the listing it opened the file from, before the
//! window exists (`register`), so the listing id never travels in the window's URL. From then
//! on the window asks by its own label. A window nobody registered (a search result, Ask
//! Cmdr, the debug log) has nothing to step through.
//!
//! A step only MOVES: it answers the file the window shows next, and the window opens it
//! with the `viewer_open` it opens everything with. So the window is on the new file even
//! when that file can't be opened, and the step after it goes on past it instead of trying
//! the same file forever.
//!
//! The rows are the listing engine's (`Listings::files_around`), read afresh on every step: no
//! copy of the folder lives here to go stale.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::VolumeId;
use cmdr_listing::{FilesAround, ListingId, Listings};
use serde::{Deserialize, Serialize};

/// Which way a viewer window steps through its folder's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ViewerStepDirection {
    /// The file before this one, in the pane's order.
    Previous,
    /// The file after it.
    Next,
}

/// Why a file opens in a viewer window, which decides whether it counts as an open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum OpenReason {
    /// Somebody asked for this file: a new window, a followed link, or another view of it.
    Asked,
    /// The window went on to its folder's next or previous file. Not counted as an open, or
    /// one trip through a photo folder would drown the rest.
    Step,
}

/// Which ways there's a file to step to: what Go > Previous file and Next file show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ViewerCanStep {
    pub previous: bool,
    pub next: bool,
}

impl From<&FilesAround> for ViewerCanStep {
    fn from(around: &FilesAround) -> Self {
        Self {
            previous: around.previous.is_some(),
            next: around.next.is_some(),
        }
    }
}

/// Why a step went nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ViewerStepError {
    /// The window wasn't opened from a folder's pane.
    NotStepping,
    /// No file that way: of the selected files when the window steps among those, else of the
    /// folder.
    AtEnd { among_selected: bool },
    /// No pane shows the folder anymore, so there's no order to step in.
    FolderGone,
}

/// The file a window shows next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ViewerStep {
    /// The file, as the pane that lists it hands it to `viewer_open`.
    pub path: String,
    pub can_step: ViewerCanStep,
}

/// `viewer-stepped`: a viewer window went on to another file of a folder. Emitted to the main
/// window, so the pane showing that folder moves its cursor along.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ViewerStepped {
    pub listing_id: String,
    /// The file's name, as the listing spells it.
    pub name: String,
}

/// Where one viewer window is.
#[derive(Debug, Clone)]
struct StepContext {
    /// The listing the last step read: the pane's own at first.
    listing: ListingId,
    /// The folder it lists, for finding another listing of it once that one is gone. The
    /// listing's own volume, which for an archive isn't the drive its files open through.
    folder: (VolumeId, AppPathBuf),
    /// The file on screen, as the listing spells it.
    name: String,
    /// The row it was last on, which is where the way on starts once the file is gone.
    row: usize,
    /// The names of the files to step among, the ones selected when the window opened; `None`
    /// is every file. Frozen then: what's selected later is about the pane, not this window.
    among: Option<Arc<HashSet<String>>>,
}

/// The viewer windows that can step, by window label. One per app, in its managed state.
#[derive(Default)]
pub struct ViewerStepping {
    windows: Mutex<HashMap<String, StepContext>>,
}

impl ViewerStepping {
    fn windows(&self) -> MutexGuard<'_, HashMap<String, StepContext>> {
        self.windows.lock_ignore_poison()
    }

    /// The window `label` opens on the file `name` of `listing`, to step through its files or
    /// through those named in `among` alone. A listing that's gone already registers nothing:
    /// the window opens, and can't step.
    pub fn register(
        &self,
        listings: &Listings,
        label: &str,
        listing: ListingId,
        name: String,
        among: Option<Vec<String>>,
    ) {
        let Some(folder) = listings.location(&listing) else {
            return;
        };
        let among = among.map(|names| Arc::new(names.into_iter().collect::<HashSet<_>>()));
        let Ok(around) = listings.files_around(&listing, &name, 0, among.as_deref()) else {
            return;
        };
        self.windows().insert(
            label.to_string(),
            StepContext {
                listing,
                folder,
                name,
                row: around.row,
                among,
            },
        );
    }

    /// Forgets a window that closed.
    ///
    /// ❗ From the window's `Destroyed` alone, never `viewer_close`: a viewer closes a session
    /// on every step, view switch, and followed link, and lives on.
    pub fn forget(&self, label: &str) {
        self.windows().remove(label);
    }

    /// Which ways the window `label` can step now.
    pub fn can_step(&self, listings: &Listings, label: &str) -> ViewerCanStep {
        let Some(context) = self.windows().get(label).cloned() else {
            return ViewerCanStep::default();
        };
        shown_listing(listings, &context)
            .and_then(|listing| files_around(listings, &listing, &context))
            .map(|around| ViewerCanStep::from(&around))
            .unwrap_or_default()
    }

    /// Moves the window `label` to the nearest file on the `direction` side, and answers it
    /// with what the pane has to hear. A window that can't go there stays where it is.
    pub fn step(
        &self,
        listings: &Listings,
        label: &str,
        direction: ViewerStepDirection,
    ) -> Result<(ViewerStep, ViewerStepped), ViewerStepError> {
        // Held across the reads, so two quick steps are two files on, never the same one twice.
        // The engine never calls back in here.
        let mut windows = self.windows();
        let context = windows.get_mut(label).ok_or(ViewerStepError::NotStepping)?;
        let listing = shown_listing(listings, context).ok_or(ViewerStepError::FolderGone)?;
        // The one refusal this read has: the pane left the folder this very moment.
        let around = files_around(listings, &listing, context).ok_or(ViewerStepError::FolderGone)?;
        let file = match direction {
            ViewerStepDirection::Previous => around.previous,
            ViewerStepDirection::Next => around.next,
        }
        .ok_or(ViewerStepError::AtEnd {
            among_selected: context.among.is_some(),
        })?;

        context.name = file.listed_name().into_owned();
        context.row = around.row;
        context.listing = listing.clone();
        // And from there: its own row, and which ways are left.
        let landed = files_around(listings, &listing, context);
        if let Some(landed) = &landed {
            context.row = landed.row;
        }
        Ok((
            ViewerStep {
                path: file.path.wire().into_owned(),
                can_step: landed.as_ref().map(ViewerCanStep::from).unwrap_or_default(),
            },
            ViewerStepped {
                listing_id: listing.as_str().to_string(),
                name: context.name.clone(),
            },
        ))
    }
}

/// The files around the one the window is on, or `None` once the listing is gone.
fn files_around(listings: &Listings, listing: &ListingId, context: &StepContext) -> Option<FilesAround> {
    listings
        .files_around(listing, &context.name, context.row, context.among.as_deref())
        .ok()
}

/// The listing to step in: the window's own while a pane still shows it, else any other
/// listing of the same folder (the other pane, or the same one back from a detour).
fn shown_listing(listings: &Listings, context: &StepContext) -> Option<ListingId> {
    if listings.contains(&context.listing) {
        return Some(context.listing.clone());
    }
    let (volume_id, folder) = &context.folder;
    listings
        .listings_for_path_on_volume(volume_id, folder)
        .into_iter()
        .next()
}
