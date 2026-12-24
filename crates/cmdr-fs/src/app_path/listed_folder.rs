//! A folder its listed names join under (a walk's level, a patched listing's parent), its join
//! decided ONCE for every name it takes.

use std::borrow::Cow;

use super::{AppName, AppPath, AppPathBuf, NotAnAppPath, parse, platform, shape};

/// A folder its listed names join under, its join decided ONCE for every name it takes:
///
/// - A folder with a canonical twin joins as that canonical place, by the app path's own
///   join, so a remote or in-memory child never gains a Windows `\` and `/dot/.` or `/top/`
///   lose their spelling.
/// - A row spelling with none (a relative `src/album` a volume anchors under its own root, read
///   at a row door) joins as POSIX's `Path::join` joined it, by text with a `/`: the typed join
///   has no place to answer, and refusing would drop a walk's children or a pane's patch. By
///   text so a Windows host joins with the app's `/` too, where its `Path::join` put a `\` into
///   the app path (`rel/dir\x`).
pub struct ListedFolder<'a>(Joins<'a>);

enum Joins<'a> {
    Typed(Cow<'a, AppPath>),
    Spelled(&'a AppPath),
}

impl<'a> ListedFolder<'a> {
    /// `dir`, its canonical twin looked up now.
    pub fn new(dir: &'a AppPath) -> Self {
        match dir.to_canonical() {
            Ok(canonical) => Self(Joins::Typed(canonical)),
            Err(_) => Self(Joins::Spelled(dir)),
        }
    }

    /// `name` in this folder.
    ///
    /// # Errors
    ///
    /// What [`PathArithmetic::join`](super::PathArithmetic::join) refuses under a canonical
    /// folder (a drive or UNC folder takes no name holding `\`). A row-spelled folder's join
    /// refuses nothing, as `Path::join` didn't.
    pub fn join(&self, name: &AppName) -> Result<AppPathBuf, NotAnAppPath> {
        match &self.0 {
            Joins::Typed(dir) => dir.join_canonical_text(name.spelling()),
            Joins::Spelled(dir) => Ok(AppPathBuf(spelled_join_text(dir.spelling(), name.spelling()))),
        }
    }

    /// The name of `path` when it's canonical and sits right in this folder: [`Self::join`]
    /// backwards, reading only the name, so walking many paths of one folder checks the folder
    /// once. `None` is "not told", ❌ never "elsewhere": a path under another folder, one in a
    /// spelling of its own (`/a//x`, `C:\a\x`), and any path of a folder with no canonical twin.
    pub fn child_name<'p>(&self, path: &'p AppPath) -> Option<&'p AppName> {
        let Joins::Typed(dir) = &self.0 else {
            return None;
        };
        let dir = dir.spelling();
        let rest = path.spelling().strip_prefix(dir)?;
        let name = if dir.ends_with('/') {
            rest
        } else {
            rest.strip_prefix('/')?
        };
        if matches!(name, "" | "." | "..") || name.contains('/') {
            return None;
        }
        let checked = parse::checked_name(name, shape::root_of(dir).0).ok()?;
        (checked == name).then(|| AppName::new_unchecked(name))
    }
}

/// `name` under the row-spelled folder `dir`, as POSIX's `Path::join` spells it: no separator
/// after an empty folder or one that already ends in one. Escapes ride as text. On Windows a
/// folder spelled with `/` alone (`rel/dir`, a remote root) joins with `/` too, and one still
/// spelled natively (a native row holding `\`) keeps `Path::join`'s `\`.
fn spelled_join_text(dir: &str, name: &str) -> String {
    let native = platform::HOST_FLAVOR == super::PathFlavor::Windows && dir.contains('\\');
    let ends_in_separator = dir.ends_with('/') || (native && dir.ends_with('\\'));
    if dir.is_empty() || ends_in_separator {
        format!("{dir}{name}")
    } else if native {
        format!("{dir}\\{name}")
    } else {
        format!("{dir}/{name}")
    }
}

#[cfg(test)]
#[path = "listed_folder_test.rs"]
mod tests;
