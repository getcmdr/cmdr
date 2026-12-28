//! The items nobody can tell about: the one step that gave them their name at the destination went out,
//! and a server that was lost never said whether it did it.
//!
//! **In two halves**, since who sends that step doesn't know whose item it is, and who knows the item
//! doesn't see the step. The step marks the place ([`InTheAir`], [`NotSure::may_have_landed`]); the
//! item's own route, which is [`UntilSure`], reads the mark as it ends. An item that turns out to have
//! landed takes its mark back, so one that rode out a drop is never listed.
//!
//! ❗ A dropped future counts as well: a concurrent sibling the driver lets go, a wait a Cancel ends.
//! Both types answer in their `Drop`, the step's before the item's.
//!
//! It's apart from what failed: that provably didn't land. An item here ends the operation
//! ([`NotSure::is_unsure_of`]), and no route that ends in an error puts an item in a ledger of what was
//! carried, so a move keeps its original. Only for an operation that carries on past failures: any
//! other marks nothing.

use std::path::Path;
use std::sync::Mutex;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_error::OsErrorClass;

use super::types::NotSureItem;
use super::wire_paths::engine_text;

/// What one operation isn't sure of. Lives with the rest of what it carries on past
/// (`carry_on.rs::CarryOn`).
// DEFAULT-OK: lists nothing, like the operation that stops at its first failure.
#[derive(Debug, Default)]
pub(crate) struct NotSure {
    is_kept: bool,
    noted: Mutex<Noted>,
}

/// The marked places, and the items whose route has ended on one.
// DEFAULT-OK: nothing sent yet.
#[derive(Debug, Default)]
struct Noted {
    /// Wire paths at the destination.
    places: Vec<String>,
    items: Vec<NotSureItem>,
}

impl NotSure {
    /// From here on it's kept.
    pub(crate) fn keep(&mut self) {
        self.is_kept = true;
    }

    /// A step that may have put an item at `place` (its wire text) got no answer.
    pub(crate) fn may_have_landed(&self, place: impl FnOnce() -> String) {
        if !self.is_kept {
            return;
        }
        let place = place();
        let mut noted = self.noted.lock_ignore_poison();
        if !noted.places.contains(&place) {
            noted.places.push(place);
        }
    }

    /// Lists `item`, which the operation ends on.
    pub(crate) fn list(&self, item: NotSureItem) {
        if self.is_kept {
            self.noted.lock_ignore_poison().items.push(item);
        }
    }

    /// Whether nobody can tell about the item that was to take `place`, or about any item that has
    /// ended. ❗ The operation stops then, whatever the item's own error says.
    pub(crate) fn is_unsure_of(&self, place: &str) -> bool {
        let noted = self.noted.lock_ignore_poison();
        !noted.items.is_empty() || noted.places.iter().any(|marked| marked == place)
    }

    pub(crate) fn items(&self) -> Vec<NotSureItem> {
        self.noted.lock_ignore_poison().items.clone()
    }

    /// Takes the mark at `place` back, and answers whether there was one.
    fn take_mark(&self, place: &str) -> bool {
        let mut noted = self.noted.lock_ignore_poison();
        let marked = noted.places.iter().position(|marked| marked == place);
        marked.map(|at| noted.places.swap_remove(at)).is_some()
    }
}

/// One item on its way to one place, held by the route that knows both for as long as it works on it.
pub(crate) struct UntilSure<'a> {
    not_sure: &'a NotSure,
    /// Taken as it's listed.
    item: Option<NotSureItem>,
}

impl<'a> UntilSure<'a> {
    /// `None` for an operation that stops at its first failure, which lists nothing.
    pub(crate) fn of(not_sure: &'a NotSure, item: impl FnOnce() -> NotSureItem) -> Option<Self> {
        not_sure.is_kept.then(|| Self {
            not_sure,
            item: Some(item()),
        })
    }

    /// It's at its place, whatever went unanswered on the way there.
    pub(crate) fn landed(mut self) {
        if let Some(item) = self.item.take() {
            self.not_sure.take_mark(&item.place);
        }
    }
}

impl Drop for UntilSure<'_> {
    fn drop(&mut self) {
        if let Some(item) = self.item.take()
            && self.not_sure.take_mark(&item.place)
        {
            self.not_sure.list(item);
        }
    }
}

/// A request that puts an item at its final name by itself, from before it goes out until its answer.
/// Dropped before that, it marks the place.
pub(crate) struct InTheAir<'a> {
    not_sure: &'a NotSure,
    place: Option<&'a AppPath>,
}

impl<'a> InTheAir<'a> {
    /// `place`: `None` for a request that can't.
    pub(crate) fn to(not_sure: &'a NotSure, place: Option<&'a AppPath>) -> Self {
        Self { not_sure, place }
    }

    /// The answer came, and says what the request did.
    pub(crate) fn answered(mut self) {
        self.place = None;
    }
}

impl Drop for InTheAir<'_> {
    fn drop(&mut self) {
        if let Some(place) = self.place {
            self.not_sure.may_have_landed(|| place.wire().into_owned());
        }
    }
}

/// Marks `to` when a local rename of `from` onto it failed in a way that doesn't say whether it
/// happened, which only a share the OS mounted, or a drive that left, does.
///
/// ❗ Over a lost connection a look at `from` proves nothing: the OS may answer it from what it
/// remembers of the share. A drive that merely refused is asked.
pub(crate) fn note_unanswered_rename(not_sure: &NotSure, failed_with: &std::io::Error, from: &Path, to: &Path) {
    if !not_sure.is_kept {
        return;
    }
    let native = to.to_string_lossy();
    let unanswered = OsErrorClass::of_io_at(failed_with, &native).is_some_and(|class| match class {
        class if class.is_transport() => true,
        OsErrorClass::HostDown | OsErrorClass::NetworkReset | OsErrorClass::Stale => true,
        OsErrorClass::Io | OsErrorClass::NoDevice | OsErrorClass::DeviceNotConfigured => {
            cmdr_fs::disk::symlink_metadata(from).is_err()
        }
        _ => false,
    });
    if unanswered {
        not_sure.may_have_landed(|| engine_text(to));
    }
}

/// The local routes' [`UntilSure`]: they take one item at a time, so every mark is about the `source`
/// whose step ended in an error, wherever a clash sent it.
pub(crate) fn list_local(not_sure: &NotSure, source: &Path, is_folder: bool) {
    if !not_sure.is_kept {
        return;
    }
    let places = std::mem::take(&mut not_sure.noted.lock_ignore_poison().places);
    for place in places {
        not_sure.list(NotSureItem {
            path: engine_text(source),
            is_folder,
            place,
        });
    }
}

#[cfg(test)]
#[path = "not_sure_tests.rs"]
mod tests;
