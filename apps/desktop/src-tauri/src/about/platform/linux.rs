//! Linux: the download record from the `user.xdg.*` xattrs Chromium writes, the
//! installed apps from the desktop entries, the default app from the freedesktop
//! MIME database (`cmdr_os_shell::platform::xdg_mime`), and nothing that needs Spotlight,
//! code signing, or receipts (the plan leaves those rows out here, so those answers
//! are never asked).

use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use cmdr_about::owner::{HomeFolders, KnownApp, StandardFolder};

use crate::ignore_poison::IgnorePoison;

use cmdr_about::card::OsCaps;
use cmdr_about::fact::{AboutTarget, Fact, NotApplicableWhy, UnknownWhy};
use cmdr_about::payload::{AppRef, Signature, Usage};
use cmdr_about::provenance::{Download, MAX_XATTR_BYTES, xdg_download_fact};
use cmdr_about::text::ItemText;

use cmdr_os_shell::platform::xdg_mime::{
    DesktopLocale, MAX_DESKTOP_ENTRY_BYTES, XdgEnv, default_handler, desktop_entry_name, looks_like_text,
};
use cmdr_os_shell::platform::xdg_user_dirs::UserDir;

use super::StatExtras;
use super::unix::{XattrSyscalls, download_with, errno, executable, hard_links, mode, physical_size};

/// Where `home`'s standard folders are: where `user-dirs.dirs` puts them, under the
/// desktop's own names (`~/Videók`), each named on the card as it is on disk.
pub(crate) fn home_folders(home: &str) -> HomeFolders {
    let dirs = cmdr_os_shell::platform::xdg_user_dirs::of_this_user(Path::new(home));
    HomeFolders::linux(
        home,
        UserDir::ALL.into_iter().filter_map(|dir| {
            let folder = match dir {
                UserDir::Desktop => StandardFolder::Desktop,
                UserDir::Documents => StandardFolder::Documents,
                UserDir::Downloads => StandardFolder::Downloads,
                UserDir::Music => StandardFolder::Music,
                UserDir::Pictures => StandardFolder::Pictures,
                UserDir::Public => StandardFolder::Public,
                UserDir::Templates => StandardFolder::Templates,
                UserDir::Videos => StandardFolder::Videos,
            };
            Some((folder, dirs.get(dir)?.to_string_lossy().into_owned()))
        }),
    )
}

pub(crate) fn os_caps() -> OsCaps {
    OsCaps {
        download_records: true,
        use_history: false,
        code_signing: false,
        default_app: true,
        install_receipts: false,
    }
}

pub(crate) fn stat_extras(metadata: &std::fs::Metadata) -> StatExtras {
    StatExtras {
        executable: executable(metadata),
        online_only: false,
        physical_size: physical_size(metadata),
        hard_links: hard_links(metadata),
        mode: mode(metadata),
    }
}

/// `lgetxattr`: the link itself, never what it points at.
struct Linux;

impl XattrSyscalls for Linux {
    const NO_ATTR: i32 = libc::ENODATA;

    fn size(path: &CString, name: &CString) -> Result<usize, i32> {
        // SAFETY: both pointers are live NUL-terminated strings for the call; a null
        // buffer with size 0 asks only for the value's size.
        let size = unsafe { libc::lgetxattr(path.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0) };
        usize::try_from(size).map_err(|_| errno())
    }

    fn read(path: &CString, name: &CString, buf: &mut [u8]) -> Result<usize, i32> {
        // SAFETY: `buf` is a live, writable slice of exactly `buf.len()` bytes, and the
        // kernel writes at most that many.
        let read = unsafe { libc::lgetxattr(path.as_ptr(), name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        usize::try_from(read).map_err(|_| errno())
    }
}

pub(crate) fn download(path: &Path) -> Fact<Download> {
    download_with::<Linux>(path, MAX_XATTR_BYTES, download_record)
}

pub(crate) fn download_record(read: super::ReadXattr<'_>) -> Fact<Download> {
    let origin = read("user.xdg.origin.url");
    let referrer = read("user.xdg.referrer.url");
    xdg_download_fact(origin.as_deref(), referrer.as_deref())
}

pub(crate) fn last_opened(_path: &Path) -> Fact<Usage> {
    Fact::unknown(UnknownWhy::NoRecord)
}

/// The app `xdg-open` hands the file to, read from the files the freedesktop specs
/// name (no `xdg-mime` subprocess), and named in Cmdr's own language when its desktop
/// entry carries it. Nothing set for the file's type is `Unknown(NoRecord)`.
pub(crate) fn default_app(path: &Path) -> Fact<AppRef> {
    let Some(name) = path.file_name().map(|name| name.to_string_lossy()) else {
        return Fact::unknown(UnknownWhy::NoRecord);
    };
    let locale = DesktopLocale::from_bcp47(&crate::intl::active_locale());
    match default_handler(&XdgEnv::of_this_process(), &name, || looks_like_text(path), &locale) {
        Some(handler) => Fact::Known(AppRef {
            name: ItemText::new(&handler.name),
            id: Some(ItemText::new(&handler.id)),
        }),
        None => Fact::unknown(UnknownWhy::NoRecord),
    }
}

pub(crate) fn signature(_path: &Path, _target: AboutTarget, _extension: Option<&str>) -> Fact<Signature> {
    Fact::NotApplicable(NotApplicableWhy::NoCodeSigningOnThisOs)
}

/// How long a scan of the desktop entries stands. Linux has no app-change
/// notification Cmdr listens to, so age alone renews it.
const APPS_MAX_AGE: Duration = Duration::from_secs(30 * 60);

/// The last scan, and when it ran.
type AppScan = Option<(Instant, Vec<KnownApp>)>;

static APPS: LazyLock<Mutex<AppScan>> = LazyLock::new(|| Mutex::new(None));

/// The folders desktop entries are installed into: the system's, the person's,
/// flatpak's exports, and snapd's.
fn desktop_entry_folders() -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = [
        Path::new("/usr/share/applications"),
        Path::new("/usr/local/share/applications"),
        Path::new("/var/lib/flatpak/exports/share/applications"),
        Path::new("/var/lib/snapd/desktop/applications"),
    ]
    .into_iter()
    .map(Path::to_path_buf)
    .collect();
    if let Some(home) = dirs::home_dir() {
        folders.push(home.join(".local/share/applications"));
        folders.push(home.join(".local/share/flatpak/exports/share/applications"));
    }
    folders
}

/// The installed apps, by their desktop entries: the entry's `Name=` and its
/// desktop-file id. Cached; the first card pays for the scan.
pub(crate) fn installed_apps() -> Vec<KnownApp> {
    if let Some((at, apps)) = APPS.lock_ignore_poison().as_ref()
        && at.elapsed() < APPS_MAX_AGE
    {
        return apps.clone();
    }
    let apps = scan_desktop_entries(&desktop_entry_folders());
    *APPS.lock_ignore_poison() = Some((Instant::now(), apps.clone()));
    apps
}

/// Every `.desktop` file directly in `folders`.
pub(crate) fn scan_desktop_entries(folders: &[PathBuf]) -> Vec<KnownApp> {
    let mut apps = Vec::new();
    for folder in folders {
        let Ok(entries) = cmdr_fs::dir_read::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "desktop") {
                continue;
            }
            let Some(id) = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()) else {
                continue;
            };
            let small = entry.metadata().is_ok_and(|meta| meta.len() <= MAX_DESKTOP_ENTRY_BYTES);
            let name = small
                .then(|| std::fs::read_to_string(&path).ok())
                .flatten()
                .and_then(|text| desktop_entry_name(&text));
            apps.push(known_app(id, name));
        }
    }
    apps
}

/// An app from its desktop-file id and `Name=`. snapd names its entries
/// `<snap>_<app>`, so the snap's own name is one the app answers to too.
fn known_app(id: String, name: Option<String>) -> KnownApp {
    let mut other_names = vec![id.clone()];
    if let Some((snap, _app)) = id.split_once('_') {
        other_names.push(snap.to_string());
    }
    KnownApp {
        name: name.unwrap_or_else(|| id.clone()),
        id: Some(id),
        other_names,
        path: None,
    }
}

/// A flatpak or snap with this id installed on this disk, by its install folder.
/// A desktop entry is optional for both, so the scan can miss one.
pub(crate) fn app_with_id(id: &str) -> Option<KnownApp> {
    // The id comes from a folder name; one that could climb out of the install
    // folder names nothing.
    if id.is_empty() || id.contains('/') || id == "." || id == ".." {
        return None;
    }
    let mut places = vec![
        PathBuf::from("/var/lib/flatpak/app").join(id),
        PathBuf::from("/snap").join(id),
    ];
    if let Some(home) = dirs::home_dir() {
        places.push(home.join(".local/share/flatpak/app").join(id));
    }
    places.iter().any(|place| place.is_dir()).then(|| KnownApp {
        name: id.to_string(),
        id: Some(id.to_string()),
        other_names: Vec::new(),
        path: None,
    })
}

/// Linux keeps no receipts Cmdr reads (`OsCaps::install_receipts` is off), so
/// the plan never asks.
pub(crate) fn receipts(_path: &str) -> Result<Vec<String>, UnknownWhy> {
    Err(UnknownWhy::NoRecord)
}

#[cfg(test)]
mod apps_tests {
    use super::*;

    #[test]
    fn a_snaps_entry_answers_to_the_snaps_name() {
        let app = known_app("firefox_firefox".to_string(), Some("Firefox".to_string()));
        assert!(app.other_names.contains(&"firefox".to_string()));
    }

    #[test]
    fn an_id_that_climbs_out_names_no_app() {
        assert_eq!(app_with_id(".."), None);
        assert_eq!(app_with_id("a/b"), None);
    }
}
