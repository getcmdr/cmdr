//! The tag names the tag editor suggests: every tag Cmdr has shown or written, kept across
//! launches, plus a READ-ONLY look at Finder's own tag list.
//!
//! Suggestions only. ❌ Nothing here decides what a row shows: that's each file's own
//! `_kMDItemUserTags` (`tags_io`). And ❌ nothing here writes Finder's preferences: a rename
//! leaves Finder's list as it is, and the rename dialog says so.
//!
//! Names are matched by `cmdr_fs::finder_tags::tag_key` (case and Unicode form folded away),
//! so `Work` seen once and `work` seen later are one suggestion, spelled the first way Cmdr met
//! it. Its color is the latest one seen: Finder keeps one color per tag and rewrites every
//! file's value when a person recolors it. `file_system/DETAILS.md` § "Finder tags".

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use cmdr_fs::entry::TagRef;
use cmdr_fs::finder_tags::tag_key;
use cmdr_fs::ignore_poison::IgnorePoison;

/// How many names the list keeps. A person has dozens; a share full of tool-written tags
/// could have thousands, and the list mustn't grow without bound in memory or on disk.
const MAX_KNOWN: usize = 2_000;

/// The file the list survives in, beside the app's other state.
const FILE_NAME: &str = "known-tags.json";

/// Every tag name met so far, in the order Cmdr met them.
// DEFAULT-OK: an empty list claims nothing about any file: no name met yet.
#[derive(Debug, Default)]
struct KnownTags {
    tags: Vec<TagRef>,
    by_key: HashMap<String, usize>,
}

impl KnownTags {
    /// Notes `tag`; answers whether the list changed (a new name, or a new color for one).
    fn note(&mut self, tag: &TagRef) -> bool {
        let key = tag_key(&tag.name);
        if let Some(&at) = self.by_key.get(key.as_ref()) {
            let known = &mut self.tags[at];
            if known.color == tag.color {
                return false;
            }
            known.color = tag.color;
            return true;
        }
        if self.tags.len() >= MAX_KNOWN || cmdr_fs::finder_tags::check_tag_name(&tag.name).is_err() {
            return false;
        }
        self.by_key.insert(key.into_owned(), self.tags.len());
        self.tags.push(tag.clone());
        true
    }

    fn from_saved(tags: Vec<TagRef>) -> Self {
        let mut known = Self::default();
        for tag in &tags {
            known.note(tag);
        }
        known
    }
}

/// The list, read from disk on first use.
static KNOWN: LazyLock<Mutex<KnownTags>> = LazyLock::new(|| Mutex::new(KnownTags::from_saved(load())));

/// Whether a save is already on its way, so a burst of new names writes the file once.
static SAVE_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Notes every tag on `rows` (a display read's or a write's per-path sets). Costs a lock and a
/// fold per tag, nothing for an untagged row; a change saves the list off the caller's thread.
pub(crate) fn note_rows(rows: &[(String, Vec<TagRef>)]) {
    if rows.iter().all(|(_, tags)| tags.is_empty()) {
        return;
    }
    let changed = {
        let mut known = KNOWN.lock_ignore_poison();
        let mut changed = false;
        for tag in rows.iter().flat_map(|(_, tags)| tags) {
            changed |= known.note(tag);
        }
        changed
    };
    if changed {
        schedule_save();
    }
}

/// The editor's suggestions: every known tag, then Finder's list, then the seven system colors,
/// each name once ([`tag_key`]). A name Finder knows takes the color Finder gives it: the
/// registry is the tag's one color (its sidebar dot), where Cmdr's is only the last it saw.
pub(crate) fn suggestions() -> Vec<TagRef> {
    let known = KNOWN.lock_ignore_poison().tags.clone();
    merged(known, finder_registry())
}

/// The color a rename into `to` takes when it merges: Finder's registry color, else
/// `in_scope` (what the files in the rename's scope carry, from its count), else the last color
/// Cmdr saw. `None` when nothing knows `to`, which keeps each file's own color.
pub(crate) fn merge_color(to: &str, in_scope: Option<u8>) -> Option<u8> {
    let known = KNOWN.lock_ignore_poison().tags.clone();
    merge_color_from(to, in_scope, &known, &finder_registry())
}

fn merge_color_from(to: &str, in_scope: Option<u8>, known: &[TagRef], finder: &[TagRef]) -> Option<u8> {
    let key = tag_key(to);
    let color_in = |list: &[TagRef]| list.iter().find(|tag| tag_key(&tag.name) == key).map(|tag| tag.color);
    color_in(finder).or(in_scope).or_else(|| color_in(known))
}

/// `known` first, then each of `finder`'s names Cmdr hasn't met, then the system colors. A
/// known name Finder also lists keeps Cmdr's spelling and takes Finder's color.
fn merged(known: Vec<TagRef>, finder: Vec<TagRef>) -> Vec<TagRef> {
    let known: Vec<TagRef> = known
        .into_iter()
        .map(|tag| {
            let key = tag_key(&tag.name);
            match finder.iter().find(|f| tag_key(&f.name) == key) {
                Some(f) => TagRef { color: f.color, ..tag },
                None => tag,
            }
        })
        .collect();
    let system = (1..=7).filter_map(|color| {
        crate::file_system::tags::system_color_name(color).map(|name| TagRef {
            name: name.to_string(),
            color,
        })
    });
    let mut list = KnownTags::default();
    for tag in known.iter().chain(&finder).cloned().chain(system) {
        let key = tag_key(&tag.name);
        if !list.by_key.contains_key(key.as_ref()) {
            list.note(&tag);
        }
    }
    list.tags
}

/// Where the list survives. The one place of the file tools' own state that asks the app.
fn saved_path() -> Option<PathBuf> {
    (crate::file_system::from_app::from_app().data_dir)().map(|dir| dir.join(FILE_NAME))
}

/// The saved list, or none: a missing or unreadable file starts an empty one.
fn load() -> Vec<TagRef> {
    let Some(path) = saved_path() else {
        return Vec::new();
    };
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            log::warn!(target: "tags", "the saved tag list doesn't parse, so it starts over: {e}");
            Vec::new()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            log::warn!(target: "tags", "couldn't read the saved tag list: {:?}", e.kind());
            Vec::new()
        }
    }
}

/// Saves the list off the caller's thread, once per burst. Tag names are the person's own
/// words, so the file is private to them from its first byte (`private_file`).
fn schedule_save() {
    if SAVE_PENDING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    tokio::task::spawn_blocking(|| {
        SAVE_PENDING.store(false, std::sync::atomic::Ordering::Release);
        let Some(path) = saved_path() else {
            return;
        };
        let tags = KNOWN.lock_ignore_poison().tags.clone();
        let written = serde_json::to_vec(&tags)
            .map_err(std::io::Error::other)
            .and_then(|bytes| cmdr_fs::private_file::write_atomically(&path, &bytes));
        if let Err(e) = written {
            log::warn!(target: "tags", "couldn't save the tag list: {:?}", e.kind());
        }
    });
}

/// Finder's own tag list, read-only, through CFPreferences (the door `defaults` uses; the file
/// behind it is `cfprefsd`'s). Two sources, either may be missing:
///
/// - `FavoriteTagNames` in `com.apple.finder`: the sidebar's tags, names only (the first entry
///   is an empty placeholder).
/// - `FinderTagDict` in the synced domain, every tag with its color, where macOS keeps one
///   (`values.FinderTagDict.value.FinderTags`, entries `{n: name, l: color}`).
///
/// (verified on macOS 27.2.1: only `FavoriteTagNames` is present, and the synced domain is
/// absent, 2026-12-20). A read that fails reads as no names: suggestions are a convenience.
fn finder_registry() -> Vec<TagRef> {
    let favorites = read_pref("com.apple.finder", "FavoriteTagNames");
    let synced = read_pref("com.apple.finder", "FinderTagDict");
    registry_names(favorites.as_ref(), synced.as_ref())
}

/// One value of another app's preferences, or `None`.
fn read_pref(domain: &str, key: &str) -> Option<plist::Value> {
    use objc2_core_foundation::{CFPreferencesCopyAppValue, CFString};
    let key = CFString::from_str(key);
    let domain = CFString::from_str(domain);
    let value = CFPreferencesCopyAppValue(&key, &domain)?;
    cmdr_os_shell::platform::cf_plist::to_plist(&value)
}

/// The names in Finder's two lists, with the colors the synced one gives. Pure, for tests.
fn registry_names(favorites: Option<&plist::Value>, synced: Option<&plist::Value>) -> Vec<TagRef> {
    let mut out = Vec::new();
    let synced_tags = synced
        .and_then(|dict| dict.as_dictionary())
        .and_then(|dict| dict.get("value").and_then(plist::Value::as_dictionary).or(Some(dict)))
        .and_then(|dict| dict.get("FinderTags"))
        .and_then(plist::Value::as_array);
    for entry in synced_tags.into_iter().flatten() {
        let Some(dict) = entry.as_dictionary() else { continue };
        let Some(name) = dict.get("n").and_then(plist::Value::as_string) else {
            continue;
        };
        let color = dict
            .get("l")
            .and_then(plist::Value::as_unsigned_integer)
            .and_then(|l| u8::try_from(l).ok())
            .filter(|l| *l <= cmdr_fs::finder_tags::MAX_TAG_COLOR)
            .unwrap_or(0);
        out.push(TagRef {
            name: name.to_string(),
            color,
        });
    }
    for name in favorites
        .and_then(plist::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(plist::Value::as_string)
    {
        let color = system_color_of(name);
        out.push(TagRef {
            name: name.to_string(),
            color,
        });
    }
    out.retain(|tag| cmdr_fs::finder_tags::check_tag_name(&tag.name).is_ok());
    out
}

/// The system color a name spells (`Red` is red), else none.
fn system_color_of(name: &str) -> u8 {
    (1..=7)
        .find(|&color| crate::file_system::tags::system_color_name(color).is_some_and(|system| system == name))
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "known_tags_test.rs"]
mod tests;
