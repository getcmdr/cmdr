//! Reading one folder for the planning walk: how far it is shows while it's being read, and a
//! cancel ends the walk halfway through it (#2348). `DETAILS.md` § "The driver, op by op".

use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{ListingProgress, Volume, VolumeError};
use tokio::sync::watch;

use super::super::state::WriteOperationState;
use super::super::transfer_tree::TreeOrder;
use super::edit_error::EditError;
use super::left_out::Unpackable;
use super::off_thread::off_thread;

/// How far the planning walk has got: what it has found so far and the
/// directory it's listing. The op reports it as the `Scanning` phase.
#[derive(Debug, Clone, Copy)]
pub(super) struct PlanProgress<'a> {
    pub(super) files: usize,
    pub(super) dirs: usize,
    pub(super) bytes: u64,
    pub(super) current_dir: &'a AppPath,
}

pub(super) type PlanProgressObserver<'a> = &'a (dyn Fn(PlanProgress<'_>) + Sync);

/// What the walk has found so far, for the readout only: the selected items, then each listed
/// folder's children at once.
pub(super) struct FoundSoFar<'a> {
    observer: Option<PlanProgressObserver<'a>>,
    files: usize,
    dirs: usize,
    bytes: u64,
    /// The most that was shown. ❗ What's shown only grows: a listing's own count can hold items
    /// the plan leaves out, and a listing a dropped share cut off starts over.
    shown: Mutex<(usize, usize, u64)>,
}

impl<'a> FoundSoFar<'a> {
    pub(super) fn new(observer: Option<PlanProgressObserver<'a>>) -> Self {
        Self {
            observer,
            files: 0,
            dirs: 0,
            bytes: 0,
            shown: Mutex::default(),
        }
    }

    fn count(&mut self, item: &FileEntry) {
        if item.is_directory && !item.is_symlink {
            self.dirs += 1;
        } else if Unpackable::of(item).is_none() {
            self.files += 1;
            self.bytes = self.bytes.saturating_add(item.size.unwrap_or(0));
        }
    }

    pub(super) fn top(&mut self, item: &FileEntry, path: &AppPath) {
        self.count(item);
        self.show(path.parent().unwrap_or(path));
    }

    pub(super) fn listed(&mut self, children: &[FileEntry], dir: &AppPath) {
        children.iter().for_each(|child| self.count(child));
        self.show(dir);
    }

    pub(super) fn show(&self, current_dir: &AppPath) {
        self.show_with(ListingProgress::default(), current_dir);
    }

    /// With what the listing of `current_dir` underway has read so far.
    fn show_with(&self, listing: ListingProgress, current_dir: &AppPath) {
        let Some(report_to) = self.observer else {
            return;
        };
        let (files, dirs, bytes) = {
            let mut shown = self.shown.lock_ignore_poison();
            shown.0 = shown.0.max(self.files + listing.files);
            shown.1 = shown.1.max(self.dirs + listing.dirs);
            shown.2 = shown.2.max(self.bytes.saturating_add(listing.bytes));
            *shown
        };
        report_to(PlanProgress {
            files,
            dirs,
            bytes,
            current_dir,
        });
    }
}

/// Lists `path`, telling `found` how far the listing got while it runs. A cancel answers at once:
/// the listing hears it too, and one that doesn't listen finishes by itself, for nobody.
/// ❌ Never drops the read instead: a phone's session can't lose one halfway. It runs in place
/// until then, since a task of its own for each of thousands of small folders costs time.
pub(super) async fn list_folder(
    state: &Arc<WriteOperationState>,
    source: &Arc<dyn Volume>,
    path: &AppPath,
    found: &FoundSoFar<'_>,
) -> Result<Vec<FileEntry>, VolumeError> {
    let (told, mut hears) = watch::channel(ListingProgress::default());
    let mut listing = {
        let (source, path, cancel) = (Arc::clone(source), path.to_owned(), state.backend_cancel.clone());
        Box::pin(async move {
            let on_progress = |progress: ListingProgress| {
                told.send_replace(progress);
            };
            source
                .list_directory_with_cancel(&path, Some(&on_progress), Some(&cancel))
                .await
        })
    };
    loop {
        tokio::select! {
            biased;
            () = state.backend_cancel.cancelled() => {
                drop(state.scope().host().runtime().spawn(listing));
                return Err(VolumeError::Cancelled("the compress was cancelled".into()));
            }
            listed = &mut listing => return listed,
            Ok(()) = hears.changed() => {
                let progress = *hears.borrow_and_update();
                found.show_with(progress, path);
            }
        }
    }
}

/// How many children [`in_tree_order`] sorts right here: well under a tenth of a second's worth.
/// Fewer in a test, so a small folder takes the other route.
pub(super) const SORTED_IN_PLACE: usize = if cfg!(test) { 100 } else { 50_000 };

/// `children` in tree order. A big folder's take a while, so they're sorted off the shared
/// threads, where a cancel needn't wait for them.
pub(super) async fn in_tree_order(
    state: &Arc<WriteOperationState>,
    path: &AppPath,
    mut children: Vec<FileEntry>,
    order: &TreeOrder,
) -> Result<Vec<FileEntry>, EditError> {
    let sort = |order: &TreeOrder, children: &mut Vec<FileEntry>| {
        order.sort(children, |child| {
            (child.is_directory && !child.is_symlink, child.name.wire())
        });
    };
    if children.len() <= SORTED_IN_PLACE {
        sort(order, &mut children);
        return Ok(children);
    }
    let order = order.clone();
    off_thread(state, path, move |_| {
        sort(&order, &mut children);
        children
    })
    .await
}
