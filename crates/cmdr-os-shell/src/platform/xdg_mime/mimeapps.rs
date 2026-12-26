//! One `mimeapps.list` (or a desktop's own `<desktop>-mimeapps.list`), and the associations a
//! data folder's desktop entries make by listing a type in `MimeType=`.

use std::path::{Path, PathBuf};

use super::desktop_entry::{DesktopEntry, read_desktop_entry};

/// The largest `mimeapps.list` or `mimeinfo.cache` read. A distribution's cache is ~100 KB.
const MAX_LIST_BYTES: u64 = 2 * 1024 * 1024;

/// How deep a scan of an `applications` folder with no `mimeinfo.cache` goes.
const MAX_SCAN_DEPTH: usize = 3;

/// One `type=id;id;` group, as read.
type Group = Vec<(String, Vec<String>)>;

/// What one list file says. A missing or unreadable file says nothing.
#[derive(Debug, Default)]
pub(super) struct AppList {
    defaults: Group,
    added: Group,
    removed: Group,
    /// The entries installed beside the list (a data folder's), whose `MimeType=` lines associate.
    associations: Associations,
    plain: bool,
}

impl AppList {
    /// The list at `path`, with the entries installed beside it: [`Associations::none`] for a
    /// config folder's and for a desktop's own list, which only sets defaults.
    pub(super) fn read(path: &Path, associations: Associations) -> Self {
        let plain = path.file_name().is_some_and(|name| name == "mimeapps.list");
        let text = super::read_capped(path, MAX_LIST_BYTES).unwrap_or_default();
        Self {
            defaults: group(&text, "Default Applications"),
            // The spec allows additions and removals in a plain `mimeapps.list` only.
            added: if plain {
                group(&text, "Added Associations")
            } else {
                Vec::new()
            },
            removed: if plain {
                group(&text, "Removed Associations")
            } else {
                Vec::new()
            },
            associations,
            plain,
        }
    }

    pub(super) fn is_plain(&self) -> bool {
        self.plain
    }

    /// The apps `[Default Applications]` names for `mime_type`, in order.
    pub(super) fn defaults(&self, mime_type: &str) -> Vec<String> {
        ids(&self.defaults, mime_type)
    }

    /// The apps `[Added Associations]` adds for `mime_type`, most preferred first.
    pub(super) fn added(&self, mime_type: &str) -> Vec<String> {
        ids(&self.added, mime_type)
    }

    /// The apps `[Removed Associations]` takes away from `mime_type`.
    pub(super) fn removed(&self, mime_type: &str) -> Vec<String> {
        ids(&self.removed, mime_type)
    }

    /// The apps this list's data folder installs that list `mime_type` in `MimeType=`.
    pub(super) fn listing(&self, mime_type: &str) -> Vec<String> {
        self.associations.listing(mime_type)
    }
}

/// The desktop entries in one `applications` folder, by the types they list.
#[derive(Debug, Default)]
pub(super) struct Associations {
    dir: Option<PathBuf>,
}

impl Associations {
    /// A config folder's: it installs no desktop entries.
    pub(super) fn none() -> Self {
        Self::default()
    }

    /// A data folder's `applications`.
    pub(super) fn of_dir(dir: PathBuf) -> Self {
        Self { dir: Some(dir) }
    }

    /// The ids of this folder's entries that list `mime_type`: from `mimeinfo.cache`, which
    /// `update-desktop-database` writes from exactly those lines, or, with no cache, from the
    /// entries themselves (sorted by id, so the answer doesn't depend on `readdir` order).
    fn listing(&self, mime_type: &str) -> Vec<String> {
        let Some(dir) = &self.dir else {
            return Vec::new();
        };
        if let Some(cache) = super::read_capped(&dir.join("mimeinfo.cache"), MAX_LIST_BYTES) {
            return ids(&group(&cache, "MIME Cache"), mime_type);
        }
        let mut found = Vec::new();
        scan(dir, "", 0, &mut |id, path| {
            if let Some(text) = read_desktop_entry(path)
                && DesktopEntry::parse(&text).lists(mime_type)
            {
                found.push(id);
            }
        });
        found.sort();
        found
    }
}

/// Every `.desktop` file under `dir`, with its desktop-file id (`prefix` plus the name, a
/// subfolder adding `<folder>-`).
fn scan(dir: &Path, prefix: &str, depth: usize, found: &mut dyn FnMut(String, &Path)) {
    let Ok(entries) = cmdr_fs::dir_read::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()).map(str::to_string) else {
            continue;
        };
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && depth < MAX_SCAN_DEPTH {
            scan(&path, &format!("{prefix}{name}-"), depth + 1, found);
        } else if name.ends_with(".desktop") {
            found(format!("{prefix}{name}"), &path);
        }
    }
}

/// The `key=value;value;` lines of one `[group]` in an INI-style list. A key's first line wins.
fn group(text: &str, wanted: &str) -> Group {
    let mut lines = Group::new();
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            inside = name == wanted;
            continue;
        }
        if !inside || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if lines.iter().any(|(seen, _)| seen == key) {
            continue;
        }
        let values = value
            .split(';')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect();
        lines.push((key.to_string(), values));
    }
    lines
}

fn ids(group: &Group, mime_type: &str) -> Vec<String> {
    group
        .iter()
        .find(|(key, _)| key == mime_type)
        .map(|(_, ids)| ids.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_reads_its_own_lines_only_and_the_first_of_a_key() {
        let text = "[Added Associations]\ntext/plain=b.desktop;\n\n[Default Applications]\n# a comment\ntext/plain = a.desktop;c.desktop\ntext/plain=z.desktop\n";
        let defaults = group(text, "Default Applications");
        assert_eq!(ids(&defaults, "text/plain"), ["a.desktop", "c.desktop"]);
        assert_eq!(ids(&group(text, "Added Associations"), "text/plain"), ["b.desktop"]);
        assert!(ids(&defaults, "image/png").is_empty());
    }
}
