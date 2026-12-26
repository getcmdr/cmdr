//! Where a Linux desktop keeps the person's standard folders (Desktop, Documents, Downloads,
//! Music, Pictures, Public, Templates, Videos), read from `$XDG_CONFIG_HOME/user-dirs.dirs`
//! (default `~/.config/user-dirs.dirs`), the file `xdg-user-dirs-update` writes in the
//! desktop's language: a Hungarian desktop's `XDG_VIDEOS_DIR="$HOME/Videók"`. A missing file or
//! key falls back to XDG's English default (`~/Videos`).
//!
//! The format, per `man user-dirs.dirs` and xdg-user-dirs' own `xdg-user-dir-lookup.c`: one
//! `XDG_<NAME>_DIR="<value>"` per line, `#` comments, the value either `$HOME/<path>` or an
//! absolute path, shell-quoted (a `\` escapes the next byte). Any other line is ignored, and a
//! later line for the same key wins. A value of `$HOME` or `$HOME/` turns the folder off: it is
//! the home folder itself.
//!
//! Plain file reads, so it compiles and its tests run on every unix; only Linux asks it.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The standard folders `user-dirs.dirs` names, in XDG's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UserDir {
    /// What the desktop shows.
    Desktop,
    /// Documents.
    Documents,
    /// What a browser saves.
    Downloads,
    /// Music.
    Music,
    /// Pictures.
    Pictures,
    /// What the person shares on the network.
    Public,
    /// What a new file starts from.
    Templates,
    /// Videos.
    Videos,
}

impl UserDir {
    /// Every one, in declaration order.
    pub const ALL: [UserDir; 8] = [
        UserDir::Desktop,
        UserDir::Documents,
        UserDir::Downloads,
        UserDir::Music,
        UserDir::Pictures,
        UserDir::Public,
        UserDir::Templates,
        UserDir::Videos,
    ];

    /// The `<NAME>` in its `XDG_<NAME>_DIR` key.
    fn key_name(self) -> &'static str {
        match self {
            UserDir::Desktop => "DESKTOP",
            UserDir::Documents => "DOCUMENTS",
            UserDir::Downloads => "DOWNLOAD",
            UserDir::Music => "MUSIC",
            UserDir::Pictures => "PICTURES",
            UserDir::Public => "PUBLICSHARE",
            UserDir::Templates => "TEMPLATES",
            UserDir::Videos => "VIDEOS",
        }
    }

    /// XDG's English default, in the home folder (`xdg-user-dirs`' `user-dirs.defaults`).
    fn english_name(self) -> &'static str {
        match self {
            UserDir::Desktop => "Desktop",
            UserDir::Documents => "Documents",
            UserDir::Downloads => "Downloads",
            UserDir::Music => "Music",
            UserDir::Pictures => "Pictures",
            UserDir::Public => "Public",
            UserDir::Templates => "Templates",
            UserDir::Videos => "Videos",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// Where each standard folder is. `None`: the file turns it off (points it at the home folder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserDirs {
    dirs: [Option<PathBuf>; 8],
}

impl UserDirs {
    /// XDG's English defaults in `home`: what a desktop with no `user-dirs.dirs` uses.
    pub fn english(home: &Path) -> UserDirs {
        UserDirs {
            dirs: UserDir::ALL.map(|dir| Some(home.join(dir.english_name()))),
        }
    }

    /// From a `user-dirs.dirs` file's bytes, `$HOME` being `home`. A key the file doesn't
    /// set keeps its English default.
    pub fn parse(contents: &[u8], home: &Path) -> UserDirs {
        let mut dirs = UserDirs::english(home);
        for line in contents.split(|&byte| byte == b'\n') {
            let Some((key, value)) = parse_line(line) else {
                continue;
            };
            let Some(dir) = UserDir::ALL.into_iter().find(|dir| dir.key_name().as_bytes() == key) else {
                continue;
            };
            dirs.dirs[dir.index()] = match value {
                Value::Home => None,
                Value::InHome(relative) => Some(home.join(OsStr::from_bytes(&relative))),
                Value::Absolute(path) => Some(PathBuf::from(OsStr::from_bytes(&path))),
            };
        }
        dirs
    }

    /// Reads `file` (a missing or unreadable one reads as no file: the English defaults).
    pub fn read(file: &Path, home: &Path) -> UserDirs {
        match std::fs::read(file) {
            Ok(contents) => UserDirs::parse(&contents, home),
            Err(_) => UserDirs::english(home),
        }
    }

    /// Where `dir` is, or `None` when the file turns it off.
    pub fn get(&self, dir: UserDir) -> Option<&Path> {
        self.dirs[dir.index()].as_deref()
    }
}

/// The file's path: `$XDG_CONFIG_HOME/user-dirs.dirs`, with `XdgEnv`'s base-directory rules
/// (an unset, empty, or relative `XDG_CONFIG_HOME` is `~/.config`).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn user_dirs_file(config_home: &Path) -> PathBuf {
    config_home.join("user-dirs.dirs")
}

/// This person's standard folders, `$HOME` being `home` (the real one, or a dev build's fixture
/// home), read once and re-read only when the file's mtime moves (one `stat` per ask). Blocking:
/// call it off the main thread.
#[cfg(target_os = "linux")]
pub fn of_this_user(home: &Path) -> std::sync::Arc<UserDirs> {
    match super::xdg_mime::XdgEnv::of_this_process().config_home {
        Some(config_home) => CACHE.get(&user_dirs_file(&config_home), home),
        // No home to find `~/.config` in: XDG's defaults.
        None => std::sync::Arc::new(UserDirs::english(home)),
    }
}

#[cfg(target_os = "linux")]
static CACHE: UserDirsCache = UserDirsCache::new();

/// The last read, keyed by the file, the home folder, and the file's mtime (`None`: no file).
#[cfg(any(target_os = "linux", test))]
pub(crate) struct UserDirsCache {
    last: std::sync::Mutex<Option<CachedRead>>,
}

#[cfg(any(target_os = "linux", test))]
struct CachedRead {
    file: PathBuf,
    home: PathBuf,
    modified: Option<std::time::SystemTime>,
    dirs: std::sync::Arc<UserDirs>,
}

#[cfg(any(target_os = "linux", test))]
impl UserDirsCache {
    pub(crate) const fn new() -> UserDirsCache {
        UserDirsCache {
            last: std::sync::Mutex::new(None),
        }
    }

    /// `file`'s folders, read again only when it, `home`, or its mtime changed.
    pub(crate) fn get(&self, file: &Path, home: &Path) -> std::sync::Arc<UserDirs> {
        use cmdr_fs::ignore_poison::IgnorePoison;
        let modified = std::fs::metadata(file).and_then(|metadata| metadata.modified()).ok();
        let mut last = self.last.lock_ignore_poison();
        if let Some(cached) = last.as_ref()
            && cached.file == file
            && cached.home == home
            && cached.modified == modified
        {
            return cached.dirs.clone();
        }
        let dirs = std::sync::Arc::new(UserDirs::read(file, home));
        *last = Some(CachedRead {
            file: file.to_path_buf(),
            home: home.to_path_buf(),
            modified,
            dirs: dirs.clone(),
        });
        dirs
    }
}

/// A value, unquoted and unescaped.
#[derive(Debug, PartialEq, Eq)]
enum Value {
    /// `$HOME` or `$HOME/`: the folder is off.
    Home,
    /// `$HOME/<this>`.
    InHome(Vec<u8>),
    /// An absolute path.
    Absolute(Vec<u8>),
}

/// `XDG_<NAME>_DIR=<value>` → (`<NAME>`, the value), or `None` for a comment or any other line.
fn parse_line(line: &[u8]) -> Option<(&[u8], Value)> {
    let line = line.trim_ascii();
    if line.starts_with(b"#") {
        return None;
    }
    let (key, value) = line.split_at(line.iter().position(|&byte| byte == b'=')?);
    let name = key.trim_ascii().strip_prefix(b"XDG_")?.strip_suffix(b"_DIR")?;
    let value = unquote(value[1..].trim_ascii())?;
    let value = if let Some(rest) = value.strip_prefix(b"$HOME") {
        match rest {
            [] => Value::Home,
            [b'/', relative @ ..] if relative.iter().all(|&byte| byte == b'/') => Value::Home,
            [b'/', relative @ ..] => Value::InHome(relative.to_vec()),
            // `$HOMEX`: another variable, which the spec doesn't allow.
            _ => return None,
        }
    } else if value.starts_with(b"/") {
        Value::Absolute(value)
    } else {
        // A relative path: the spec allows only `$HOME/…` or an absolute one.
        return None;
    };
    Some((name, value))
}

/// The value without its double quotes, `\x` read as `x`. Unquoted is accepted (a shell reads
/// it the same); an unclosed quote isn't.
fn unquote(raw: &[u8]) -> Option<Vec<u8>> {
    let (inner, quoted) = match raw {
        [b'"', inner @ .., b'"'] => (inner, true),
        [b'"', ..] => return None,
        _ => (raw, false),
    };
    let mut value = Vec::with_capacity(inner.len());
    let mut bytes = inner.iter();
    while let Some(&byte) = bytes.next() {
        match byte {
            b'\\' => value.push(*bytes.next()?),
            // An unescaped quote inside means the line isn't one value.
            b'"' if quoted => return None,
            _ => value.push(byte),
        }
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/home/test_user_1";

    fn parsed(contents: &str) -> UserDirs {
        UserDirs::parse(contents.as_bytes(), Path::new(HOME))
    }

    fn at(dirs: &UserDirs, dir: UserDir) -> Option<String> {
        dirs.get(dir).map(|path| path.to_string_lossy().into_owned())
    }

    /// What `xdg-user-dirs-update` writes on a German desktop, comments and all.
    const GERMAN: &str = r#"# This file is written by xdg-user-dirs-update
# If you want to change or add directories, just edit the line you're
# interested in. All local changes will be retained on the next run.
# Format is XDG_xxx_DIR="$HOME/yyy", where yyy is a shell-escaped
# homedir-relative path, or XDG_xxx_DIR="/yyy", where /yyy is an
# absolute path. No other format is supported.
#
XDG_DESKTOP_DIR="$HOME/Schreibtisch"
XDG_DOWNLOAD_DIR="$HOME/Downloads"
XDG_TEMPLATES_DIR="$HOME/Vorlagen"
XDG_PUBLICSHARE_DIR="$HOME/Öffentlich"
XDG_DOCUMENTS_DIR="$HOME/Dokumente"
XDG_MUSIC_DIR="$HOME/Musik"
XDG_PICTURES_DIR="$HOME/Bilder"
XDG_VIDEOS_DIR="$HOME/Videos"
"#;

    #[test]
    fn reads_every_folder_under_the_desktops_own_name() {
        let dirs = parsed(GERMAN);
        for (dir, name) in [
            (UserDir::Desktop, "Schreibtisch"),
            (UserDir::Downloads, "Downloads"),
            (UserDir::Templates, "Vorlagen"),
            (UserDir::Public, "Öffentlich"),
            (UserDir::Documents, "Dokumente"),
            (UserDir::Music, "Musik"),
            (UserDir::Pictures, "Bilder"),
            (UserDir::Videos, "Videos"),
        ] {
            assert_eq!(at(&dirs, dir), Some(format!("{HOME}/{name}")), "{dir:?}");
        }
    }

    #[test]
    fn a_missing_key_or_file_keeps_the_english_default() {
        let dirs = parsed("XDG_VIDEOS_DIR=\"$HOME/Videók\"\n");
        assert_eq!(at(&dirs, UserDir::Videos), Some(format!("{HOME}/Videók")));
        assert_eq!(at(&dirs, UserDir::Templates), Some(format!("{HOME}/Templates")));
        assert_eq!(parsed(""), UserDirs::english(Path::new(HOME)));
        let empty = cmdr_fs::testing::TestDir::new("user-dirs-missing");
        assert_eq!(
            UserDirs::read(&user_dirs_file(&empty), Path::new(HOME)),
            UserDirs::english(Path::new(HOME))
        );
    }

    #[test]
    fn reads_absolute_paths_escapes_spaces_and_the_last_line_for_a_key() {
        let dirs = parsed(concat!(
            "  XDG_DOWNLOAD_DIR = \"/data/test_user_1/Letöltések\"  \r\n",
            "XDG_MUSIC_DIR=\"$HOME/My \\\"Music\\\" \\$stuff\"\n",
            "XDG_PICTURES_DIR=$HOME/Képek\n",
            "XDG_VIDEOS_DIR=\"$HOME/Old\"\n",
            "XDG_VIDEOS_DIR=\"$HOME/Videók\"\n",
        ));
        assert_eq!(
            at(&dirs, UserDir::Downloads),
            Some("/data/test_user_1/Letöltések".into())
        );
        assert_eq!(at(&dirs, UserDir::Music), Some(format!("{HOME}/My \"Music\" $stuff")));
        assert_eq!(at(&dirs, UserDir::Pictures), Some(format!("{HOME}/Képek")));
        assert_eq!(at(&dirs, UserDir::Videos), Some(format!("{HOME}/Videók")));
    }

    #[test]
    fn home_itself_turns_a_folder_off() {
        let dirs = parsed("XDG_DESKTOP_DIR=\"$HOME/\"\nXDG_PUBLICSHARE_DIR=\"$HOME\"\n");
        assert_eq!(dirs.get(UserDir::Desktop), None);
        assert_eq!(dirs.get(UserDir::Public), None);
    }

    #[test]
    fn lines_the_spec_doesnt_allow_are_ignored() {
        let dirs = parsed(concat!(
            "#XDG_DESKTOP_DIR=\"$HOME/Commented\"\n",
            "XDG_DOCUMENTS_DIR=\"Relative\"\n",
            "XDG_MUSIC_DIR=\"$HOMEWORK/Music\"\n",
            "XDG_PICTURES_DIR=\"$HOME/Unclosed\n",
            "XDG_VIDEOS_DIR\n",
            "XDG_UNKNOWN_DIR=\"$HOME/Whatever\"\n",
            "export XDG_TEMPLATES_DIR=\"$HOME/Exported\"\n",
        ));
        assert_eq!(dirs, UserDirs::english(Path::new(HOME)));
    }

    #[test]
    fn the_cache_reads_again_only_when_the_file_changes() {
        let folder = cmdr_fs::testing::TestDir::new("user-dirs-cache");
        let file = user_dirs_file(&folder);
        let home = Path::new(HOME);
        let cache = UserDirsCache::new();
        let write = |contents: &str, seconds: u64| {
            std::fs::write(&file, contents).expect("the fixture file");
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
            std::fs::File::options()
                .write(true)
                .open(&file)
                .and_then(|opened| opened.set_modified(at))
                .expect("the fixture's mtime");
        };

        write("XDG_VIDEOS_DIR=\"$HOME/Videók\"\n", 1_000);
        let first = cache.get(&file, home);
        assert_eq!(at(&first, UserDir::Videos), Some(format!("{HOME}/Videók")));
        // Same mtime: the cached answer, even though the bytes moved under it.
        write("XDG_VIDEOS_DIR=\"$HOME/Filmek\"\n", 1_000);
        assert!(std::sync::Arc::ptr_eq(&first, &cache.get(&file, home)));
        // A new mtime reads again.
        write("XDG_VIDEOS_DIR=\"$HOME/Filmek\"\n", 2_000);
        assert_eq!(
            at(&cache.get(&file, home), UserDir::Videos),
            Some(format!("{HOME}/Filmek"))
        );
        // Gone: the English defaults.
        std::fs::remove_file(&file).expect("the fixture removed");
        assert_eq!(*cache.get(&file, home), UserDirs::english(home));
    }
}
