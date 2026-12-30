//! A path as someone typed it in a shell, made whole for Cmdr, which refuses a relative one: the shell's
//! folder goes in front, and nothing else changes. Every `..` stays for Cmdr, which asks the disk.
//!
//! ❗ What this hands on is what a verb copies, moves, or trashes. A path that can't be handed on exactly
//! is refused, ❌ never repaired, shortened, or guessed.

use std::ffi::OsStr;
use std::path::PathBuf;

use crate::platform::{self, Start};

/// The shell's folder, asked only when a path needs it.
pub(crate) struct Shell {
    folder: std::io::Result<PathBuf>,
    /// The call names a volume, so a path is one on that volume, and this folder may not be on it.
    beside_a_volume: bool,
}

impl Shell {
    /// The folder this process runs in: what every other command reads a relative path from.
    pub(crate) fn here() -> Self {
        Self {
            folder: std::env::current_dir(),
            beside_a_volume: false,
        }
    }

    /// The same folder, for a call that names a volume or doesn't.
    pub(crate) fn beside_a_volume(self, beside_a_volume: bool) -> Self {
        Self {
            beside_a_volume,
            ..self
        }
    }

    #[cfg(test)]
    pub(crate) fn at(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: Ok(folder.into()),
            beside_a_volume: false,
        }
    }

    /// The folder as text, to go in front of a path or to stand for one.
    pub(crate) fn folder(&self) -> Result<&str, String> {
        if self.beside_a_volume {
            return Err("Beside a volume, a path has to be whole: this folder may not be on that volume.".to_string());
        }
        let folder = self
            .folder
            .as_ref()
            .map_err(|err| format!("Can't tell which folder you're in ({err}). Give the whole path."))?;
        folder.to_str().ok_or_else(|| {
            "The name of the folder you're in isn't valid Unicode, so it can't be passed on exactly.".to_string()
        })
    }

    /// Whether the first name of `typed` is something in this folder, taken letter for letter.
    fn holds_first_name_of(&self, typed: &str) -> bool {
        let first = typed.split(platform::SEPARATORS).next().unwrap_or(typed);
        self.folder
            .as_ref()
            .is_ok_and(|folder| folder.join(first).symlink_metadata().is_ok())
    }

    /// `typed` as a whole path.
    pub(crate) fn whole(&self, typed: &str) -> Result<String, String> {
        match platform::start_of(typed) {
            Start::Whole => Ok(typed.to_string()),
            // The shell turns a bare `~` into the home folder itself, so one that gets here was quoted, or
            // is the name of a file that a `*` found.
            Start::HomeOrScheme if self.holds_first_name_of(typed) => Err(format!(
                "`{0}` could mean something in this folder or somewhere else. Write `./{0}` for the one here, or the whole path.",
                shown(typed)
            )),
            Start::HomeOrScheme => Ok(typed.to_string()),
            Start::Unclear => Err(format!(
                "`{}` doesn't say which drive or folder it starts from. Give the whole path.",
                shown(typed)
            )),
            Start::Here => {
                let folder = self.folder()?;
                let gap = match folder.ends_with(platform::SEPARATORS) {
                    true => "",
                    false => platform::SEPARATOR,
                };
                Ok(format!("{folder}{gap}{typed}"))
            }
        }
    }

    /// `typed` as the whole path of an item a verb acts on, a link itself included. A slash at the end asks for
    /// a folder, and Cmdr drops it: `link/` would be the link, where `rm` refuses and `cp` takes what's behind
    /// it. So a slash after anything but a folder is refused.
    pub(crate) fn item(&self, typed: &str) -> Result<String, String> {
        let whole = self.whole(typed)?;
        let bare = without_a_slash_at_the_end(&whole);
        // On a volume the call names, or past a scheme, this disk has no say. Nor has one that finds nothing.
        let isnt_a_folder = bare.len() < whole.len()
            && !self.beside_a_volume
            && std::fs::symlink_metadata(bare).is_ok_and(|found| !found.is_dir());
        match isnt_a_folder {
            true => Err(format!(
                "`{}` ends in a slash, and it's a file or a link. Leave out the slash for the item itself, or give the path of the folder a link leads to.",
                shown(typed)
            )),
            false => Ok(whole),
        }
    }

    /// The path of something to create, as the folder it goes in and its name.
    pub(crate) fn folder_and_name(&self, typed: &str) -> Result<(String, String), String> {
        let ends_unclear = || {
            format!(
                "`{}` doesn't end in the name of something new. Leave out a slash at the end.",
                shown(typed)
            )
        };
        let start = platform::start_of(typed);
        let is_a_scheme = start == Start::HomeOrScheme && !typed.starts_with('~');
        let cut = match is_a_scheme {
            true => typed.rfind('/'),
            false => typed.rfind(platform::SEPARATORS),
        };
        let Some(cut) = cut else {
            return match typed {
                "~" | "." | ".." => Err(ends_unclear()),
                _ if start == Start::Unclear => Err(self.whole(typed).err().unwrap_or_else(ends_unclear)),
                name => Ok((self.folder()?.to_string(), name.to_string())),
            };
        };
        let (above, name) = (&typed[..cut], &typed[cut + 1..]);
        // `mtp://phone` has no folder above it.
        if matches!(name, "" | "." | "..") || (is_a_scheme && platform::start_of(above) != Start::HomeOrScheme) {
            return Err(ends_unclear());
        }
        // A root keeps its slash: `/new` goes in `/`.
        let above = match above.is_empty() || above.ends_with(':') {
            true => &typed[..=cut],
            false => above,
        };
        Ok((self.whole(above)?, name.to_string()))
    }

    /// `search`'s scope with the shell's folder in front of each relative folder. What follows a `!` is a
    /// pattern, and stays.
    pub(crate) fn scope(&self, typed: &str) -> Result<String, String> {
        // Cmdr trims every part, and reads a comma, a quote mark, and a backslash as its own.
        if typed.trim() != typed {
            return Err(format!(
                "A folder whose name begins or ends with a space can't be a scope, so `{}` can't be passed on exactly.",
                shown(typed)
            ));
        }
        let marked = typed.contains([',', '"', '\'', '!']) || typed.contains(platform::SCOPE_ESCAPES);
        if marked
            && self
                .folder
                .as_ref()
                .is_ok_and(|folder| folder.join(typed).symlink_metadata().is_ok())
        {
            return Err(format!(
                "`{}` is the name of a folder and also reads as a list. In a scope, put a name with a comma, a quote mark, or a `!` in quotes of its own.",
                shown(typed)
            ));
        }
        let mut parts = Vec::new();
        for part in split_scope(typed)?.iter().map(|part| &part.raw) {
            let raw = part.trim();
            if raw.is_empty() || raw.starts_with('!') {
                parts.push(raw.to_string());
                continue;
            }
            // Without the spaces around it, so the ones left are inside its quotes.
            let text = split_scope(raw)?.pop().map(|part| part.text).unwrap_or_default();
            if text.trim() != text {
                return Err(format!(
                    "A folder whose name begins or ends with a space can't be a scope, so `{}` can't be passed on exactly.",
                    shown(raw)
                ));
            }
            let whole = self.whole(&text)?;
            parts.push(match whole == text {
                true => raw.to_string(),
                false => platform::escaped_for_a_scope(&whole),
            });
        }
        Ok(parts.join(", "))
    }
}

/// `path` without the slashes at its end, and without a `/.`, which says the same.
fn without_a_slash_at_the_end(path: &str) -> &str {
    let mut bare = path;
    loop {
        let shorter = bare.trim_end_matches(platform::SEPARATORS);
        let shorter = match shorter.strip_suffix('.') {
            Some(folder) if folder.ends_with(platform::SEPARATORS) => folder,
            _ => shorter,
        };
        if shorter == bare {
            return bare;
        }
        bare = shorter;
    }
}

/// Whether `typed` ends in `.` or `..`, slashes after it or not.
pub(crate) fn names_a_folder_by_its_dots(typed: &str) -> bool {
    let bare = typed.trim_end_matches(platform::SEPARATORS);
    matches!(bare.rsplit(platform::SEPARATORS).next(), Some("." | ".."))
}

/// One part of a scope: as typed, and what it says without its quotes and escapes.
#[derive(Default)]
struct Part {
    raw: String,
    text: String,
}

/// `typed` at its commas, by the rules Cmdr reads a scope with (`split_scope_segments` in `cmdr-search`).
fn split_scope(typed: &str) -> Result<Vec<Part>, String> {
    let mut parts = Vec::new();
    let mut part = Part::default();
    let mut quote = None;
    let mut chars = typed.chars();
    while let Some(c) = chars.next() {
        if c == ',' && quote.is_none() {
            parts.push(std::mem::take(&mut part));
            continue;
        }
        part.raw.push(c);
        if quote.is_none() && platform::SCOPE_ESCAPES.contains(&c) {
            let next = chars.next().ok_or_else(|| unfinished(typed))?;
            part.raw.push(next);
            part.text.push(next);
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '"' | '\'') {
            quote = Some(c);
        } else {
            part.text.push(c);
        }
    }
    if quote.is_some() {
        return Err(unfinished(typed));
    }
    parts.push(part);
    Ok(parts)
}

fn unfinished(typed: &str) -> String {
    format!(
        "`{}` opens a quote or an escape it doesn't close. In a scope, put a name with a quote mark in quotes of the other kind.",
        shown(typed)
    )
}

/// Whether `text` starts with `<scheme>://`, as Cmdr reads one: two letters or more, so `C://x` isn't.
pub(crate) fn has_a_scheme(text: &str) -> bool {
    text.split_once("://").is_some_and(|(scheme, _)| {
        scheme.len() >= 2
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    })
}

/// Text for a sentence on a terminal: a control character in a name can't move the cursor or recolor it.
pub(crate) fn shown(text: impl AsRef<OsStr>) -> String {
    let mut out = String::new();
    for c in text.as_ref().to_string_lossy().chars() {
        match c.is_control() {
            true => out.extend(c.escape_default()),
            false => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
