//! "Only some files" (#707): which files a COPY takes, by name, in the house filter syntax
//! ([`crate::name_filter`]).
//!
//! ❗ **A copy's own type, never [`crate::os_junk_files`]' choice.** That one also rides a
//! move, whose sweep removes the files it left out from the source. A filtered move would
//! delete exactly the files the person didn't pick, so nothing here is reachable from one:
//! only the copy's start takes a [`CopyFilter`].
//!
//! The rules, the same in every walk (the scan, the local copy, the cross-volume merge):
//!
//! - **Files only.** A folder always goes, whatever its name, even when nothing in it matches.
//! - **A symlink is judged by its own name**, as Synchronize folders does.
//! - **Selected files too**, unlike OS junk: "select all, F5, `*.jpg`" is the main use.
//! - **A `._photo.jpg` goes along with `photo.jpg`** ([`CopyFilter::leaves_out`]): it holds that
//!   file's Mac metadata, and losing it wouldn't show anywhere.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::sync::Arc;

use crate::app_path::{AppNameBuf, AppPath, PathArithmetic};
use crate::name_filter::{NameFilter, NamePatterns};
use crate::volume::ScanConflict;

/// Which files a copy takes. Cheap to clone; two are equal when they take the same names.
// DEFAULT-OK: taking every file is what a copy does until the person asks otherwise.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CopyFilter(Option<Arc<NamePatterns>>);

impl CopyFilter {
    /// The filter the person typed. One with no pattern in it takes everything.
    pub fn of(filter: &NameFilter) -> Self {
        let patterns = NamePatterns::of(filter);
        Self((!patterns.is_empty()).then(|| Arc::new(patterns)))
    }

    /// No filter: the copy takes every file.
    pub fn takes_everything(&self) -> bool {
        self.0.is_none()
    }

    /// Whether the copy leaves out the entry called `name`. `is_directory` is the listing's own
    /// word, `false` for a symlink wherever it points: a folder always goes.
    ///
    /// A `._name` is judged as `name` too: it goes when either is taken and neither is left out
    /// by name. So `*.jpg` brings `._photo.jpg`, `!photo.jpg` leaves both, and `!._*` still
    /// leaves the sidecars out.
    pub fn leaves_out_str(&self, name: &str, is_directory: bool) -> bool {
        let Some(patterns) = &self.0 else { return false };
        if is_directory {
            return false;
        }
        match name.strip_prefix("._").filter(|of| !of.is_empty()) {
            Some(of) => {
                patterns.excludes(name) || patterns.excludes(of) || !(patterns.includes(name) || patterns.includes(of))
            }
            None => !patterns.takes(name),
        }
    }

    /// [`Self::leaves_out_str`] for the item at `path`, known not to be a folder.
    pub fn leaves_out_item(&self, path: &AppPath) -> bool {
        path.file_name()
            .is_some_and(|name| self.leaves_out_str(name.spelling(), false))
    }

    /// `conflicts` without the ones about a file this leaves out: the copy never lands it, so nobody
    /// has a question to answer about it. A folder always goes along, so its clash always stands.
    pub fn conflicts_it_meets(&self, mut conflicts: Vec<ScanConflict>) -> Vec<ScanConflict> {
        conflicts.retain(|conflict| {
            let name = conflict.source_path.rsplit('/').next().unwrap_or_default();
            !self.leaves_out_str(name, conflict.source_is_directory)
        });
        conflicts
    }

    /// [`Self::leaves_out_str`] for a name straight off this computer's disk, judged by its app
    /// spelling, as every listing row is, so a scan and a merge answer alike.
    pub fn leaves_out(&self, name: &OsStr, is_directory: bool) -> bool {
        if self.takes_everything() || is_directory {
            return false;
        }
        let spelled = AppNameBuf::from_native_os(name);
        let text = match &spelled {
            Ok(spelled) => Cow::Borrowed(spelled.spelling()),
            Err(_) => name.to_string_lossy(),
        };
        self.leaves_out_str(&text, false)
    }
}

#[cfg(test)]
#[path = "copy_filter_test.rs"]
mod tests;
