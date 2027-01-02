//! Tab in "Go to folder" (⌘G): what the last name of a typed path completes to.
//!
//! Pure: the typed text, the folders really there, and how their drive compares names come in as
//! arguments, so every rule is one table test (`path_completion_test.rs`). Two hosts call it: the
//! desktop (`apps/desktop/src-tauri/src/go_to_path/complete.rs`, where the decisions live) and the
//! browser demo (`crates/cmdr-demo/src/go_to.rs`).
//!
//! What the person typed before the last name stays as they typed it (`~`, `..`, a `\` on
//! Windows). Only the name being completed takes the spelling the drive holds.

use std::borrow::Cow;
use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::app_path::{AppNameBuf, AppPathBuf, PathArithmetic, PathFlavor, is_scheme_url};
use crate::go_to_name::TextPart;
use crate::name_fold::{Folding, composed, fold_name};
use crate::twin_path::own_pick_app;
use crate::typed_path::namer_of;

/// The most folders an answer lists.
pub const MAX_FOLDERS: usize = 10;

/// What the dialog wants to know about its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CompletionAsk {
    /// Tab: complete it, from what's in the folder now.
    Fill,
    /// A letter typed while the list is up: which of the folders are left. The text stays as typed.
    Narrow,
}

/// What a typed path completes to.
///
/// `rename_all_fields = "camelCase"` is REQUIRED: without it, struct-variant fields ship
/// snake_case through tauri-specta and read `undefined` on the TS side (`ipc-enum-camelcase`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PathCompletion {
    /// No folder starts with it, or there's no such place.
    Nothing,
    /// One folder does.
    Filled {
        /// The box's new text, ending in a separator, so the next Tab goes deeper.
        text: String,
    },
    /// Several do, or one whose name can't be typed.
    Several {
        /// The box's new text: what the names share, filled in.
        text: String,
        /// The first of them, at most [`MAX_FOLDERS`].
        folders: Vec<CompletedFolder>,
        /// How many there are.
        total: u32,
    },
    /// The drive didn't answer in time, or nobody waited for it.
    NoAnswer,
}

/// One folder the typed text can become.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompletedFolder {
    /// The folder, as an app path.
    pub path: String,
    /// Its name, the typed part marked.
    pub name: Vec<TextPart>,
    /// The box's text once this one is filled in. `None` when typing its name can't reach it.
    pub text: Option<String>,
}

/// A folder in the place the text names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Its name, as a person reads it.
    pub name: String,
    /// Where it is.
    pub path: AppPathBuf,
}

/// Typed text, split at the name being completed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedStart<'a> {
    /// Everything up to and including the last separator, as typed. Empty for a lone `~`.
    head: &'a str,
    /// The last name, as far as it's typed.
    started: &'a str,
    /// What goes after a name that's filled in.
    separator: char,
    flavor: PathFlavor,
}

impl<'a> TypedStart<'a> {
    /// `text` as a path to complete, `None` when it isn't one: nothing typed, a plain name, or a
    /// `<scheme>://` address.
    pub fn of(text: &'a str, flavor: PathFlavor) -> Option<Self> {
        let text = text.trim_start();
        if is_scheme_url(text) {
            return None;
        }
        let is_separator = |c: char| c == '/' || (c == '\\' && flavor == PathFlavor::Windows);
        let separator = match flavor {
            PathFlavor::Posix => '/',
            PathFlavor::Windows => text.chars().rfind(|c| is_separator(*c)).unwrap_or('\\'),
        };
        let (head, started) = text.split_at(text.rfind(is_separator).map_or(0, |at| at + 1));
        let start = Self {
            head,
            started,
            separator,
            flavor,
        };
        (!head.is_empty() || started.starts_with('~') || start.names_a_place()).then_some(start)
    }

    /// The text of the folder to look in, for the typed-path resolver.
    pub fn folder(&self) -> &'a str {
        if self.head.is_empty() { "./" } else { self.head }
    }

    /// The answer nobody has to look anything up for: the last name already is a place (`~`, `..`),
    /// so all it needs is its separator.
    pub fn place(&self, ask: CompletionAsk) -> Option<PathCompletion> {
        self.names_a_place().then(|| match ask {
            CompletionAsk::Fill => PathCompletion::Filled {
                text: self.filled(self.started),
            },
            CompletionAsk::Narrow => PathCompletion::Nothing,
        })
    }

    /// A lone `.` counts, but `~/.` is the start of a dot folder's name.
    fn names_a_place(&self) -> bool {
        let is_drive = || {
            let mut chars = self.started.chars();
            self.flavor == PathFlavor::Windows
                && matches!((chars.next(), chars.next(), chars.next()), (Some(c), Some(':'), None) if c.is_ascii_alphabetic())
        };
        self.started == ".." || (self.head.is_empty() && (matches!(self.started, "~" | ".") || is_drive()))
    }

    /// The box's text with `name` as its last one.
    fn filled(&self, name: &str) -> String {
        format!("{}{name}{}", self.head, self.separator)
    }

    /// The answer over `folders`, everything in the place [`Self::folder`] names. `folding` is how
    /// their drive compares names, and `order` how a list of them is sorted.
    ///
    /// Folders whose name starts with a dot count only once the dot is typed.
    pub fn complete(
        &self,
        ask: CompletionAsk,
        folders: &[Candidate],
        folding: Folding,
        order: impl Fn(&str, &str) -> Ordering,
    ) -> PathCompletion {
        let started = key(self.started, folding);
        let wants_dots = self.started.starts_with('.');
        let mut matching: Vec<&Candidate> = folders
            .iter()
            .filter(|folder| wants_dots || !folder.name.starts_with('.'))
            .filter(|folder| key(&folder.name, folding).starts_with(&*started))
            .collect();
        let total = matching.len();
        let by_order = |a: &&Candidate, b: &&Candidate| order(&a.name, &b.name).then_with(|| a.name.cmp(&b.name));
        if total > MAX_FOLDERS {
            // A folder can hold 100,000 of them, and only the first ones show.
            matching.select_nth_unstable_by(MAX_FOLDERS - 1, by_order);
        }
        let listed = &mut matching[..total.min(MAX_FOLDERS)];
        listed.sort_unstable_by(by_order);

        let rows: Vec<CompletedFolder> = listed
            .iter()
            .map(|folder| CompletedFolder {
                path: folder.path.wire().into_owned(),
                name: self.marked(&folder.name, &started, folding),
                text: self.can_be_typed(folder).then(|| self.filled(&folder.name)),
            })
            .collect();
        match (ask, rows.as_slice()) {
            (_, []) => PathCompletion::Nothing,
            (CompletionAsk::Fill, [CompletedFolder { text: Some(text), .. }]) => {
                PathCompletion::Filled { text: text.clone() }
            }
            _ => PathCompletion::Several {
                text: match ask {
                    CompletionAsk::Fill => format!("{}{}", self.head, self.shared(&matching, &started, folding)),
                    CompletionAsk::Narrow => format!("{}{}", self.head, self.started),
                },
                folders: rows,
                total: u32::try_from(total).unwrap_or(u32::MAX),
            },
        }
    }

    /// The start every name in `matching` shares, spelled as the first one spells it. Never less
    /// than what's typed.
    fn shared<'b>(&self, matching: &[&'b Candidate], started: &str, folding: Folding) -> Cow<'b, str>
    where
        'a: 'b,
    {
        let typed = Cow::Borrowed(self.started);
        let Some((first, rest)) = matching.split_first() else {
            return typed;
        };
        // Up to anything the box can't hold: a cut there still leads to the same folders.
        let typable = first.name.find(cant_be_typed).unwrap_or(first.name.len());
        let mut ends: Vec<usize> = std::iter::once(0)
            .chain(first.name.grapheme_indices(true).map(|(at, one)| at + one.len()))
            .take_while(|end| *end <= typable)
            .collect();
        let mut shared = key(&first.name[..ends.last().copied().unwrap_or(0)], folding);
        for other in rest {
            let other = key(&other.name, folding);
            while !other.starts_with(&*shared) {
                ends.pop();
                shared = key(&first.name[..ends.last().copied().unwrap_or(0)], folding);
            }
        }
        if !shared.starts_with(started) {
            return typed;
        }
        Cow::Borrowed(&first.name[..ends.last().copied().unwrap_or(0)])
    }

    /// `name` with the typed part marked, whole characters only.
    fn marked(&self, name: &str, started: &str, folding: Folding) -> Vec<TextPart> {
        let end = if started.is_empty() {
            0
        } else {
            name.grapheme_indices(true)
                .map(|(at, one)| at + one.len())
                .find(|end| key(&name[..*end], folding).starts_with(started))
                .unwrap_or(name.len())
        };
        [(&name[..end], true), (&name[end..], false)]
            .into_iter()
            .filter(|(text, _)| !text.is_empty())
            .map(|(text, matched)| TextPart {
                text: text.to_owned(),
                matched,
            })
            .collect()
    }

    /// Whether the folder's shown name, typed, names that folder: not when it holds bytes nobody can
    /// type, has a same-named twin on a phone, or ends in what Windows drops.
    fn can_be_typed(&self, folder: &Candidate) -> bool {
        let wire = folder.path.wire();
        let explorer_trims = self.flavor == PathFlavor::Windows && !is_scheme_url(&wire);
        !folder.name.contains(cant_be_typed)
            && own_pick_app(&folder.path).is_none()
            && !(explorer_trims && folder.name.ends_with(['.', ' ']))
            && AppNameBuf::from_typed(&folder.name, namer_of(&wire))
                .is_ok_and(|typed| folder.path.file_name() == Some(typed.as_app_name()))
    }
}

/// A line break or a tab doesn't survive a one-line box, and U+FFFD stands for bytes that have no text.
fn cant_be_typed(c: char) -> bool {
    c.is_control() || c == char::REPLACEMENT_CHARACTER
}

/// What a name is matched by. `é` has two Unicode forms, and nobody can tell which one they typed,
/// so the form never counts, also where the drive keeps both.
fn key(name: &str, folding: Folding) -> Cow<'_, str> {
    match folding {
        Folding::Folded => fold_name(name),
        Folding::Exact => composed(name),
    }
}

#[cfg(test)]
#[path = "path_completion_test.rs"]
mod tests;
