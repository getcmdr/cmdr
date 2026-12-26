//! The freedesktop answer to "which app opens this file", read straight from the files the
//! specs name, with no subprocess: the file's MIME type from shared-mime-info's globs, then its
//! default handler from the `mimeapps.list` files (mime-apps spec 1.0.1), then that desktop
//! entry's `Name`, localized per the Desktop Entry spec.
//!
//! Plain file reads, so it compiles and its tests run on every OS; only Linux asks it.
//! `tests.rs` holds the walk's tests, including the one against `xdg-mime query default`.

mod desktop_entry;
mod exec_line;
mod globs;
mod mimeapps;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};

pub use desktop_entry::DesktopLocale;
pub use exec_line::AppCommand;
// The app's installed-apps scan reads entries too.
pub use desktop_entry::{MAX_DESKTOP_ENTRY_BYTES, desktop_entry_name};

use desktop_entry::{DesktopEntry, read_desktop_entry};
use mimeapps::{AppList, Associations};

/// How many bytes of a file with no matching glob are read to tell text from binary.
const SNIFF_BYTES: usize = 4096;

/// Where the specs look, from the XDG base-directory variables (each unset or empty one at its
/// default), plus the desktops this session names and the `PATH` an app's program is looked for
/// in.
#[derive(Debug, Clone, Default)]
pub struct XdgEnv {
    /// `XDG_CONFIG_HOME`: the person's own settings.
    pub config_home: Option<PathBuf>,
    /// `XDG_CONFIG_DIRS`: the system's settings, most important first.
    pub config_dirs: Vec<PathBuf>,
    /// `XDG_DATA_HOME`: the person's own data.
    pub data_home: Option<PathBuf>,
    /// `XDG_DATA_DIRS`: the system's data, most important first.
    pub data_dirs: Vec<PathBuf>,
    /// `XDG_CURRENT_DESKTOP`'s names, lowercased, in order: each picks a `<desktop>-mimeapps.list`.
    pub desktops: Vec<String>,
    /// `PATH`, in order.
    pub path: Vec<PathBuf>,
}

impl XdgEnv {
    /// This process's environment.
    #[cfg(target_os = "linux")]
    pub fn of_this_process() -> Self {
        Self::from_vars(|name| std::env::var_os(name), dirs::home_dir())
    }

    /// From `var` (the environment, or a test's) and the home folder. The values stay the OS's
    /// own bytes. A relative path in a variable is ignored, as the base-directory spec says.
    pub fn from_vars(var: impl Fn(&str) -> Option<OsString>, home: Option<PathBuf>) -> Self {
        let set = |name: &str| var(name).filter(|value| !value.is_empty());
        let one = |name: &str, default: &str| {
            set(name)
                .map(|native| -> PathBuf { native.into() })
                .filter(|path| path.is_absolute())
                .or_else(|| home.as_ref().map(|home| home.join(default)))
        };
        let list = |name: &str, default: &str| {
            let value = set(name).unwrap_or_else(|| OsString::from(default));
            std::env::split_paths(&value)
                .filter(|path| path.is_absolute())
                .collect::<Vec<_>>()
        };
        Self {
            config_home: one("XDG_CONFIG_HOME", ".config"),
            config_dirs: list("XDG_CONFIG_DIRS", "/etc/xdg"),
            data_home: one("XDG_DATA_HOME", ".local/share"),
            data_dirs: list("XDG_DATA_DIRS", "/usr/local/share:/usr/share"),
            desktops: set("XDG_CURRENT_DESKTOP")
                .and_then(|value| value.into_string().ok())
                .map(|value| {
                    value
                        .split(':')
                        .filter(|name| !name.is_empty())
                        .map(str::to_ascii_lowercase)
                        .collect()
                })
                .unwrap_or_default(),
            path: set("PATH")
                .map(|value| std::env::split_paths(&value).collect())
                .unwrap_or_default(),
        }
    }

    /// The data folders, most important first: `XDG_DATA_HOME`, then `XDG_DATA_DIRS`.
    fn data(&self) -> impl Iterator<Item = &PathBuf> {
        self.data_home.iter().chain(&self.data_dirs)
    }

    /// Where shared-mime-info's database is, most important first.
    fn mime_dirs(&self) -> Vec<PathBuf> {
        self.data().map(|dir| dir.join("mime")).collect()
    }

    /// Where desktop entries are installed, most important first.
    fn application_dirs(&self) -> Vec<PathBuf> {
        self.data().map(|dir| dir.join("applications")).collect()
    }

    /// The folders `mimeapps.list` files sit in, most important first (mime-apps spec, "File
    /// name and location"): the config folders, then the data folders' `applications`. A data
    /// folder's is also where its desktop entries are, so its own associations count.
    fn list_dirs(&self) -> Vec<(PathBuf, bool)> {
        let config = self
            .config_home
            .iter()
            .chain(&self.config_dirs)
            .map(|dir| (dir.clone(), false));
        let data = self.application_dirs().into_iter().map(|dir| (dir, true));
        config.chain(data).collect()
    }
}

/// The app that opens a file, by its desktop entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultHandler {
    /// The desktop-file id without `.desktop` (`org.gnome.TextEditor`), the shape the installed
    /// apps scan names them by.
    pub id: String,
    /// The entry's `Name`, localized when it carries the locale; the id when it has none.
    pub name: String,
}

/// The app a file named `file_name` opens with, or `None` when nothing is set for its type (or
/// it has none). `looks_like_text` is asked only when no glob names the type, the way
/// shared-mime-info falls back to `text/plain` for a file that reads as text.
///
/// For each type from the most specific to its parents, the mime-apps spec's two steps: the
/// first runnable app a `[Default Applications]` line names (each list in order, a desktop's own
/// list before the plain one at each level), then the first runnable app associated with the
/// type (`[Added Associations]`, minus the `[Removed Associations]` seen so far, then the
/// entries a data folder's own desktop files list). A more specific type's handler wins over a
/// default for its parent.
pub fn default_handler(
    env: &XdgEnv,
    file_name: &str,
    looks_like_text: impl FnOnce() -> bool,
    locale: &DesktopLocale,
) -> Option<DefaultHandler> {
    let (id, entry) = default_entry(env, &mime_type_of(env, file_name, looks_like_text)?)?;
    let id = id.strip_suffix(".desktop").unwrap_or(&id).to_string();
    let name = entry.name(locale).map_or_else(|| id.clone(), str::to_string);
    Some(DefaultHandler { id, name })
}

/// The MIME type of a file named `file_name`, `None` when its name doesn't say and it doesn't look
/// like text.
pub fn mime_type_of(env: &XdgEnv, file_name: &str, looks_like_text: impl FnOnce() -> bool) -> Option<String> {
    globs::mime_type_for_name(&env.mime_dirs(), file_name)
        .or_else(|| looks_like_text().then(|| "text/plain".to_string()))
}

/// How to start the app files of `mime_type` open with ([`default_handler`]'s pick), or `None` when
/// there's no app, or no command here can start it: one that runs in a terminal, one only D-Bus
/// starts, or an `Exec` line that breaks the spec. `xdg-open` still opens those.
pub fn default_command(env: &XdgEnv, mime_type: &str) -> Option<AppCommand> {
    let (id, _) = default_entry(env, mime_type)?;
    command_of(env, &id)
}

/// How to start the app the desktop entry `id` (with `.desktop`) names, `None` as
/// [`default_command`].
pub fn command_of(env: &XdgEnv, id: &str) -> Option<AppCommand> {
    let entry_path = find_desktop_file(&env.application_dirs(), id)?;
    let entry = DesktopEntry::parse(&read_desktop_entry(&entry_path)?);
    AppCommand::from_entry(id, &entry, &entry_path)
}

fn default_entry(env: &XdgEnv, mime_type: &str) -> Option<(String, DesktopEntry)> {
    let lists = read_lists(env);
    globs::type_chain(&env.mime_dirs(), mime_type)
        .iter()
        .find_map(|mime_type| explicit_default(env, &lists, mime_type).or_else(|| associated(env, &lists, mime_type)))
}

/// The default application for one MIME type as `xdg-mime query default` reads it: the
/// `[Default Applications]` step alone, as the desktop-file id with `.desktop`.
#[cfg(all(test, target_os = "linux"))]
pub fn default_for_type(env: &XdgEnv, mime_type: &str) -> Option<String> {
    let lists = read_lists(env);
    explicit_default(env, &lists, mime_type).map(|(id, _)| id)
}

/// Every `mimeapps.list` the spec names, most important first, read once per lookup.
fn read_lists(env: &XdgEnv) -> Vec<AppList> {
    let mut lists = Vec::new();
    for (dir, holds_apps) in env.list_dirs() {
        for desktop in &env.desktops {
            lists.push(AppList::read(
                &dir.join(format!("{desktop}-mimeapps.list")),
                Associations::none(),
            ));
        }
        let installed = if holds_apps {
            Associations::of_dir(dir.clone())
        } else {
            Associations::none()
        };
        lists.push(AppList::read(&dir.join("mimeapps.list"), installed));
    }
    lists
}

/// The first runnable app a `[Default Applications]` line names for `mime_type`.
fn explicit_default(env: &XdgEnv, lists: &[AppList], mime_type: &str) -> Option<(String, DesktopEntry)> {
    lists
        .iter()
        .flat_map(|list| list.defaults(mime_type))
        .find_map(|id| runnable(env, &id).map(|entry| (id, entry)))
}

/// The most preferred runnable app associated with `mime_type` (mime-apps spec, "Adding/removing
/// associations"): each plain list's added apps, then its removals, then, for a data folder,
/// the desktop entries there that list the type. Desktop-specific lists hold defaults only.
fn associated(env: &XdgEnv, lists: &[AppList], mime_type: &str) -> Option<(String, DesktopEntry)> {
    let mut removed: Vec<String> = Vec::new();
    for list in lists.iter().filter(|list| list.is_plain()) {
        let added = list.added(mime_type);
        removed.extend(list.removed(mime_type));
        let listed = list.listing(mime_type);
        // An app listed by a folder's own entries counts only if the entry the id resolves to
        // (perhaps a more important folder's copy) still lists the type.
        let candidates = added
            .into_iter()
            .map(|id| (id, false))
            .chain(listed.into_iter().map(|id| (id, true)));
        for (id, must_list) in candidates {
            if removed.contains(&id) {
                continue;
            }
            if let Some(entry) = runnable(env, &id)
                && (!must_list || entry.lists(mime_type))
            {
                return Some((id, entry));
            }
        }
    }
    None
}

/// The desktop entry `id` names, if it's installed and can run.
fn runnable(env: &XdgEnv, id: &str) -> Option<DesktopEntry> {
    let entry = DesktopEntry::parse(&read_desktop_entry(&find_desktop_file(&env.application_dirs(), id)?)?);
    entry.runs(&env.path).then_some(entry)
}

/// Where the desktop entry with this desktop-file id is installed, in the first `applications`
/// folder that has it. An id's `-` can stand for a subfolder (`foo-bar.desktop` is also
/// `foo/bar.desktop`), so each spelling is tried. An id that could climb out names nothing.
fn find_desktop_file(dirs: &[PathBuf], id: &str) -> Option<PathBuf> {
    if !id.ends_with(".desktop") || id.contains(['/', '\\', '\0']) || id.starts_with('.') {
        return None;
    }
    let spellings = id_spellings(id);
    dirs.iter()
        .flat_map(|dir| spellings.iter().map(move |relative| dir.join(relative)))
        .find(|path| path.is_file())
}

/// `id` as a path, with each subset of its first four `-` read as a subfolder; the plain name
/// first.
fn id_spellings(id: &str) -> Vec<PathBuf> {
    let dashes: Vec<usize> = id.match_indices('-').map(|(at, _)| at).take(4).collect();
    let mut spellings = Vec::with_capacity(1 << dashes.len());
    for mask in 0u32..(1 << dashes.len()) {
        let mut spelled = id.to_string().into_bytes();
        for (bit, at) in dashes.iter().enumerate() {
            if mask & (1 << bit) != 0 {
                spelled[*at] = b'/';
            }
        }
        if let Ok(spelled) = String::from_utf8(spelled)
            && !spelled.split('/').any(str::is_empty)
        {
            spellings.push(PathBuf::from(spelled));
        }
    }
    spellings
}

/// Whether a regular file's first bytes read as text: UTF-8 (a character cut by the read is
/// fine) with no control characters but tabs, line breaks, form feeds, and escapes. An empty
/// file, a non-regular one (a FIFO is opened non-blocking and never read), or an unreadable one
/// isn't.
pub fn looks_like_text(path: &Path) -> bool {
    let Some(head) = read_head(path) else {
        return false;
    };
    let text = match std::str::from_utf8(&head) {
        Ok(text) => text,
        // A multi-byte character the read cut in two.
        Err(error) if error.error_len().is_none() && head.len() == SNIFF_BYTES => {
            std::str::from_utf8(&head[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return false,
    };
    text.chars()
        .all(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r' | '\x0c' | '\x1b'))
}

/// Whether the file at `path` is a program by its first bytes, whatever it's called: Linux's own
/// (ELF, an AppImage included), or Windows' (`MZ`), which Wine starts.
pub fn holds_a_program(path: &Path) -> bool {
    read_head(path).is_some_and(|head| head.starts_with(b"\x7fELF") || head.starts_with(b"MZ"))
}

/// The first [`SNIFF_BYTES`] of a regular file, `None` for an empty one, a non-regular one, or one
/// that can't be read.
fn read_head(path: &Path) -> Option<Vec<u8>> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return None;
    }
    let mut head = Vec::with_capacity(SNIFF_BYTES);
    file.take(SNIFF_BYTES as u64).read_to_end(&mut head).ok()?;
    (!head.is_empty()).then_some(head)
}

/// A file's text, read capped. `None`: missing, unreadable, past `max` bytes, or not UTF-8.
fn read_capped(path: &Path, max: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > max {
        return None;
    }
    String::from_utf8(bytes).ok()
}
