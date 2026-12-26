//! macOS: "Open with" through LaunchServices and AppKit (`open_with.rs` has the shared half and
//! the story). Asks about each row at its own path, a folder included, and caches the answers per
//! [`CacheKey`]; draws app names and icons the way Finder does; launches with one multi-URL
//! `openURLs:`; and runs "Other…"'s `NSOpenPanel`. [`OpenWithMenu`] is what the context menu
//! draws: the candidates, plus the remembered "Send to" apps (`send_to/`) above them.

use super::{
    AppCandidate, AppIcon, OpenWithChoices, OpenWithLaunchError, extension_cache_key, intersect_candidate_lists,
};
use crate::ignore_poison::IgnorePoison;
use crate::platform::macos_at_least;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSBundle, NSString, NSURL, NSURLBookmarkResolutionOptions};
use plist::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use cmdr_fs::file_extension::NameKind;

use crate::file_system::open_rules::RuleApp;
use crate::file_system::open_rules::platform::resolve::{AppLocator, resolve_app};
use crate::file_system::send_to::SEND_TO;
use crate::file_system::send_to::lookup::Lookup;
use crate::file_system::send_to::remember::rows_hold_a_folder;

/// How long a right-click's "Open with" waits for the remembered apps to be found and drawn.
/// Each is a LaunchServices lookup, or a `stat` of a saved path that can hang on a dead mount;
/// past this the submenu goes on with the apps found last time (none before the first lookup
/// lands), and the answer, once it lands, serves the next right-click (`send_to/lookup.rs`).
const SEND_TO_BUDGET: Duration = Duration::from_millis(250);

/// The remembered apps as menu candidates, per list revision and set of installed apps.
static SEND_TO_APPS: LazyLock<Lookup<(u32, u64), Vec<AppCandidate>>> = LazyLock::new(Lookup::default);

/// Whether two candidates are the same app: by bundle id (case-insensitively, as LaunchServices
/// compares them) when both carry one, else by path. `open_rules::rules::same_app`'s rule.
fn same_app(a: &AppCandidate, b: &AppCandidate) -> bool {
    if a.bundle_id.is_empty() || b.bundle_id.is_empty() {
        return a.app_path == b.app_path;
    }
    a.bundle_id.eq_ignore_ascii_case(&b.bundle_id)
}

/// What the candidate cache files a row's apps under.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum CacheKey {
    /// A file, or a package, by its lowercased extension: every file of a type gets the same apps.
    Ext(String),
    /// A plain folder: every folder gets the same apps (Finder's, and those declaring
    /// `public.folder`).
    Folder,
}

/// The key a row's apps are cached under, or `None` for a file with no extension, which is asked
/// afresh each time.
fn cache_key(path: &Path, kind: NameKind) -> Option<CacheKey> {
    match kind {
        NameKind::Folder => Some(CacheKey::Folder),
        NameKind::File | NameKind::Package => extension_cache_key(path).map(CacheKey::Ext),
    }
}

/// What the "Other…" panel says it picks an app for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenPanelFor {
    /// "…the selected files".
    Files,
    /// "…the selected items": a folder is among them.
    Items,
}

/// What macOS's "Open with" submenu draws for a right-click.
// DEFAULT-OK: no candidates, no remembered apps, and no folder is what an empty selection is.
#[derive(Clone, Debug, Default)]
pub struct OpenWithMenu {
    /// LaunchServices' apps for every row, the OS default first.
    pub choices: OpenWithChoices,
    /// "Cmdr rule for .ext files": set when every file shares one extension. Asked with the
    /// candidates, off the main thread, since it reads the rules file. Never set when a row is a
    /// folder: a rule opens files by extension, and a folder isn't one.
    pub always: Option<crate::file_system::open_rules::platform::always::AlwaysOpenOffer>,
    /// The remembered "Send to" apps that are on this Mac, most recently used first, drawn above
    /// the candidates ([`Self::listed`]).
    pub send_to: Vec<AppCandidate>,
    /// Whether a row is a folder (a package counts as a file: macOS shows it as one item). A
    /// listed app picked for such a selection joins "Send to"; one picked for files alone
    /// doesn't, since the per-extension list already offers it.
    pub rows_hold_a_folder: bool,
}

impl OpenWithMenu {
    /// Puts the remembered apps that are on this Mac above the candidates. Blocking, for at
    /// most [`SEND_TO_BUDGET`]: finding each app and reading its bundle. Past it, or while another
    /// lookup is out, the apps found last time.
    pub fn with_send_to(mut self) -> Self {
        let (revision, entries) = SEND_TO.snapshot();
        let key = (revision, apps_changed_generation());
        let found = SEND_TO_APPS
            .get(key, SEND_TO_BUDGET, move || {
                send_to_candidates(entries.iter().filter_map(|entry| find_rule_app(&entry.app)).collect())
            })
            .latest();
        if found.is_none() {
            log::debug!(target: "send_to", "The remembered apps weren't found in {SEND_TO_BUDGET:?}; this menu shows none");
        }
        self.add_send_to(found.unwrap_or_default());
        self
    }

    /// Sets the remembered apps. One that is the OS default for the rows keeps the "(default)"
    /// mark there, since [`Self::listed`] leaves it out of the candidates.
    fn add_send_to(&mut self, mut send_to: Vec<AppCandidate>) {
        for remembered in &mut send_to {
            remembered.is_default |= self
                .choices
                .candidates
                .iter()
                .any(|listed| listed.is_default && same_app(listed, remembered));
        }
        self.send_to = send_to;
    }

    /// The candidates the submenu lists below "Send to": every one not already there, so no app
    /// shows twice. `choices.candidates` stays whole for the rule submenu, which offers every app
    /// that opens the type.
    pub fn listed(&self) -> Vec<&AppCandidate> {
        self.choices
            .candidates
            .iter()
            .filter(|listed| !self.send_to.iter().any(|remembered| same_app(listed, remembered)))
            .collect()
    }
}

/// Candidate cache TTL fallback. The primary invalidation signal is
/// `NSWorkspace.didLaunchApplicationNotification` (subscribed in
/// `start_invalidation_observer`), but a TTL guards against missed signals (apps installed
/// via Finder drag, system updates).
const CACHE_TTL: Duration = Duration::from_secs(30 * 60);

/// Stack size for LaunchServices worker threads. Must accommodate deep
/// FileProvider XPC chains for cloud-stub files.
const THREAD_STACK_SIZE: usize = 8 * 1024 * 1024;

struct CacheEntry {
    candidates: Vec<PathBuf>,
    fetched_at: Instant,
}

/// Session-scoped cache of `URLsForApplicationsToOpenURL:` results, per [`CacheKey`]. A file
/// with no extension has no key and is asked afresh (rare).
static CANDIDATE_CACHE: LazyLock<Mutex<HashMap<CacheKey, CacheEntry>>> = LazyLock::new(Default::default);

/// Bumped each time the set of apps may have changed, so a cache elsewhere (the
/// "Tell me about this" card's installed-apps scan) knows to rebuild without a
/// second observer.
static APPS_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Clears the candidate cache. Called from the NSWorkspace notification observer
/// when an app launches or terminates.
fn invalidate_cache() {
    let mut cache = CANDIDATE_CACHE.lock_ignore_poison();
    cache.clear();
    APPS_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// How many times the observer has seen the set of apps change. A cache of
/// installed apps rebuilds when this moves on from the value it was built at.
pub fn apps_changed_generation() -> u64 {
    APPS_GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

/// Subscribes to `NSWorkspaceDidLaunchApplicationNotification` and
/// `NSWorkspaceDidTerminateApplicationNotification` to invalidate the candidate
/// cache when the set of installed apps may have changed.
pub fn start_invalidation_observer() {
    use block2::RcBlock;
    use objc2_foundation::NSNotification;
    use std::ptr::NonNull;

    let workspace = NSWorkspace::sharedWorkspace();
    let center = workspace.notificationCenter();

    let block = RcBlock::new(move |_n: NonNull<NSNotification>| {
        invalidate_cache();
    });
    // Observer is retained by the notification center for the app's lifetime.
    // SAFETY: `center` is the live `NSWorkspace` notification center; the two notification-name
    // arguments are framework-exported `&'static NSString` constants, and `block` is a live
    // `RcBlock` with the expected `(NonNull<NSNotification>) -> ()` signature. The returned
    // observer tokens are intentionally dropped: the center retains the block for the app's whole
    // lifetime (it's never deregistered), so the block and its captures stay alive that long.
    unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(objc2_app_kit::NSWorkspaceDidLaunchApplicationNotification),
            None,
            None,
            &block,
        );
        center.addObserverForName_object_queue_usingBlock(
            Some(objc2_app_kit::NSWorkspaceDidTerminateApplicationNotification),
            None,
            None,
            &block,
        );
    }
}

fn nsurl_from_path(path: &Path) -> Option<Retained<NSURL>> {
    let path_str = path.to_str()?;
    let ns_path = NSString::from_str(path_str);
    Some(NSURL::fileURLWithPath(&ns_path))
}

/// Calls `URLsForApplicationsToOpenURL:` synchronously. Runs on the calling thread;
/// callers should arrange to be off the main thread and on a stack ≥ 8 MB.
///
/// Below macOS 12 that selector doesn't exist, so the menu falls back to
/// `URLForApplicationToOpenURL:` (macOS 10.10) and offers the one app the OS
/// would open the file with. A shorter menu on an old Mac; not a crash.
fn fetch_candidates_for_path(path: &Path) -> Vec<PathBuf> {
    autoreleasepool(|_| {
        let Some(url) = nsurl_from_path(path) else {
            return Vec::new();
        };
        let workspace = NSWorkspace::sharedWorkspace();
        if !macos_at_least(12, 0) {
            let default_app = workspace.URLForApplicationToOpenURL(&url);
            return default_app
                .and_then(|app_url| app_url.path().map(|p| PathBuf::from(p.to_string())))
                .into_iter()
                .collect();
        }
        // allowed-newer-selector: guarded by the `macos_at_least(12, 0)` early return above
        let arr: Retained<NSArray<NSURL>> = workspace.URLsForApplicationsToOpenURL(&url);
        arr.iter()
            .filter_map(|app_url| app_url.path().map(|p| PathBuf::from(p.to_string())))
            .collect()
    })
}

/// The app macOS opens the file at `path` in by default (`URLForApplicationToOpenURL:`, macOS
/// 10.6), a "Always open with" set for this one file included, or `None` when nothing opens it.
/// Reads the file's metadata, never its content, so a file that only lives in the cloud stays
/// there. Call it on a stack of at least 8 MB, off the main thread.
pub fn default_app_for_file(path: &Path) -> Option<PathBuf> {
    autoreleasepool(|_| {
        let url = nsurl_from_path(path)?;
        let app_url = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url)?;
        app_url.path().map(|p| PathBuf::from(p.to_string()))
    })
}

/// The default-app name is a LaunchServices lookup plus a name read, no file I/O. The
/// toast is worth a short wait at most, so it words the nameless variant past this.
const DEFAULT_APP_NAME_TIMEOUT: Duration = Duration::from_millis(500);

/// The name of the app a file opens in by default, by its open rule or the OS's default for its
/// extension. `commands::file_actions::default_app_name` says what the caller sees.
pub async fn default_app_name(path: String, ignore_rules: bool) -> Option<String> {
    use cmdr_fs::deadline::blocking_with_timeout_flag;

    use crate::file_system::open_rules::{RuleOpen, RuleRole, host::rule_open_for};

    blocking_with_timeout_flag(DEFAULT_APP_NAME_TIMEOUT, None, move || {
        let rule = if ignore_rules {
            RuleOpen::NoRule
        } else {
            rule_open_for(&path, RuleRole::Open)
        };
        let app_path = match rule {
            RuleOpen::App(app_path) => app_path,
            RuleOpen::Missing { .. } => return None,
            RuleOpen::NoRule => {
                let native = crate::wire_path::native(&path).ok()?;
                let ext = native.extension()?.to_str()?.to_owned();
                cmdr_os_shell::platform::macos_icons::default_app_path_for_extension(&ext)?
            }
        };
        Some(read_app_display_name(&app_path))
    })
    .await
    .data
}

/// Where the Finder alias at `path` leads, or `None` for anything that's no alias (or a symbolic
/// link), and for one that leads nowhere right now. Never mounts a drive and never asks anything.
pub fn alias_target(path: &Path) -> Option<PathBuf> {
    autoreleasepool(|_| {
        let url = nsurl_from_path(path)?;
        if cmdr_local::nsurl::get_bool_resource(&url, "NSURLIsAliasFileKey") != Some(true) {
            return None;
        }
        let quietly = NSURLBookmarkResolutionOptions::WithoutUI | NSURLBookmarkResolutionOptions::WithoutMounting;
        let target = NSURL::URLByResolvingAliasFileAtURL_options_error(&url, quietly).ok()?;
        target.path().map(|p| PathBuf::from(p.to_string()))
    })
}

/// What the row at `path` is: a folder, a package (a folder macOS shows as one item, `.rtfd`,
/// `.app`, opening like a file of its type), or a file (also anything that won't `stat`, which then asks about itself). Blocking: a `stat`,
/// plus `NSURLIsPackageKey` for a folder with a dot in its name, the only kind that can be a
/// package by type.
fn row_kind(path: &Path) -> NameKind {
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
        return NameKind::File;
    }
    let is_package = path.extension().is_some()
        && path
            .to_str()
            .is_some_and(crate::file_system::packages::is_package_to_the_os);
    if is_package {
        NameKind::Package
    } else {
        NameKind::Folder
    }
}

/// Looks up cached candidates for the row's [`CacheKey`], falling back to a fresh query if
/// not present or expired.
fn candidates_for_path_cached(path: &Path, kind: NameKind) -> Vec<PathBuf> {
    let Some(key) = cache_key(path, kind) else {
        return fetch_candidates_for_path(path);
    };
    if let Some(entry) = CANDIDATE_CACHE.lock_ignore_poison().get(&key)
        && entry.fetched_at.elapsed() < CACHE_TTL
    {
        return entry.candidates.clone();
    }
    let candidates = fetch_candidates_for_path(path);
    CANDIDATE_CACHE.lock_ignore_poison().insert(
        key,
        CacheEntry {
            candidates: candidates.clone(),
            fetched_at: Instant::now(),
        },
    );
    candidates
}

/// The app's name the way Finder shows it. Every surface that names an app (the
/// "Open with" menu, the terminal and text editor rows, the file-viewer row) wants
/// this one: VS Code's plist says `Code`, while Finder, Spotlight, and the Dock say
/// "Visual Studio Code".
///
/// Asks `NSFileManager` first, which honors a localized bundle name and otherwise
/// takes the bundle folder's name. When there's no bundle at the path to ask about,
/// falls back to the plist's `CFBundleDisplayName` / `CFBundleName`, then to the
/// folder name.
pub fn read_app_display_name(app_path: &Path) -> String {
    if let Some(name) = finder_display_name(app_path) {
        return name;
    }
    let plist_data = std::fs::read(app_path.join("Contents/Info.plist")).ok();
    let plist = plist_data.and_then(|data| plist::from_bytes::<Value>(&data).ok());
    if let Some(plist) = plist
        && let Some(dict) = plist.as_dictionary()
    {
        for key in &["CFBundleDisplayName", "CFBundleName"] {
            if let Some(name) = dict.get(key).and_then(|v| v.as_string()) {
                return name.to_string();
            }
        }
    }
    // Fallback: directory name without ".app"
    app_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown")
        .to_string()
}

/// `displayNameAtPath:` (macOS 10.0), or `None` when it has nothing better than the
/// path itself, which is what it answers for a path with nothing at it.
fn finder_display_name(app_path: &Path) -> Option<String> {
    let path = app_path.to_str()?;
    autoreleasepool(|_| {
        let name = objc2_foundation::NSFileManager::defaultManager()
            .displayNameAtPath(&NSString::from_str(path))
            .to_string();
        if name == path {
            return None;
        }
        let name = trim_app_extension(&name);
        (!name.is_empty()).then(|| name.to_string())
    })
}

/// `name` without a trailing `.app`, matched case-insensitively. The display name
/// keeps it when Finder's "Show all filename extensions" is on. A name that is only
/// `.app` stays as it is.
fn trim_app_extension(name: &str) -> &str {
    const SUFFIX: &str = ".app";
    let stem_len = name.len().saturating_sub(SUFFIX.len());
    match (name.get(..stem_len), name.get(stem_len..)) {
        (Some(stem), Some(ext)) if !stem.is_empty() && ext.eq_ignore_ascii_case(SUFFIX) => stem,
        _ => name,
    }
}

/// Where the app with this bundle id lives, or `None` if LaunchServices knows no
/// such app. One LaunchServices lookup, which is why a settings row can ask on
/// every render and an action can ask again at launch time. ❌ Never a
/// `/Applications` scan.
pub fn installed_app_path(bundle_id: &str) -> Option<PathBuf> {
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let url = workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))?;
        url.path().map(|p| PathBuf::from(p.to_string()))
    })
}

/// Whether an app at `path` is on this computer's own disk and not thrown away: an app on a
/// backup disk or a mounted disk image isn't installed, and LaunchServices still answers for
/// both (and for one in the Trash).
pub fn counts_as_on_this_disk(path: &Path) -> bool {
    !path.starts_with("/Volumes") && !path.components().any(|part| part.as_os_str() == ".Trash")
}

/// This Mac as the open rules' `AppLocator`: LaunchServices for bundle ids, the filesystem for
/// saved paths. Here, beside the LaunchServices calls it makes, so "Open with" (the remembered
/// apps) and the open rules (`open_rules/platform/macos.rs`) share it without a module cycle.
struct ThisMac;

impl AppLocator for ThisMac {
    fn installed_bundle(&self, bundle_id: &str) -> Option<PathBuf> {
        installed_app_on_this_disk(bundle_id)
    }

    fn app_exists(&self, path: &Path) -> bool {
        path.is_dir()
    }
}

/// Where LaunchServices would launch the app with this bundle id from, when that copy is on this
/// computer's own disk (`counts_as_on_this_disk`) and still there.
pub fn installed_app_on_this_disk(bundle_id: &str) -> Option<PathBuf> {
    // LaunchServices keeps answering for a deleted bundle until it notices, and for copies on a
    // backup disk or in the Trash, none of which count as installed. The path check comes first
    // and touches no disk, so a copy on a mount that stopped answering is passed over without a
    // `stat` that could hang.
    installed_app_path(bundle_id).filter(|path| counts_as_on_this_disk(path) && path.is_dir())
}

/// Where a rule's (or a remembered) app is now: the bundle id first, the saved path second
/// (`open_rules/platform/resolve.rs`). Blocking: a lookup, and a `stat` of a saved path that can
/// hang on a dead mount.
pub fn find_rule_app(app: &RuleApp) -> Option<PathBuf> {
    resolve_app(app, &ThisMac)
}

/// The app's icon as a base64 WebP data URL, for a settings row. `None` when the
/// bundle carries no readable icon.
///
/// Read from the bundle's own `.icns` rather than `NSWorkspace`: a plain file read
/// needs no TCC permission and can't descend into a FileProvider XPC chain deep
/// enough to blow a pool thread's stack.
pub fn app_icon_data_url(app_path: &Path) -> Option<String> {
    load_app_icon(app_path).and_then(|icon| crate::icons::rgba_to_data_url(&icon.rgba, icon.width, icon.height))
}

/// Reads `CFBundleIdentifier` from Info.plist. Used as a stable menu-item ID.
pub fn read_bundle_identifier(app_path: &Path) -> Option<String> {
    let p = app_path.to_str()?;
    let ns_path = NSString::from_str(p);
    let url = NSURL::fileURLWithPath(&ns_path);
    let bundle = NSBundle::bundleWithURL(&url)?;
    Some(bundle.bundleIdentifier()?.to_string())
}

/// Target pixel size for menu icons. macOS renders menu items at ~16pt; we load 32x32
/// so Retina displays get @2x without upscaling, and @1x screens downscale a tiny bit.
const MENU_ICON_SIZE: u32 = 32;

/// Reads the app's main icon (`CFBundleIconFile` from Info.plist) and returns it as
/// an RGBA buffer, which the menu encodes as PNG for its `NSImage`. The `.icns` file
/// usually contains multiple sizes. We prefer 32x32, falling back to larger sizes
/// (resized via the `image` crate) if 32x32 isn't present.
pub fn load_app_icon(app_path: &Path) -> Option<AppIcon> {
    use icns::{IconFamily, IconType};
    use image::{DynamicImage, RgbaImage, imageops::FilterType};

    let plist_data = std::fs::read(app_path.join("Contents/Info.plist")).ok()?;
    let plist: Value = plist::from_bytes(&plist_data).ok()?;
    let icon_name = plist
        .as_dictionary()?
        .get("CFBundleIconFile")
        .and_then(|v| v.as_string())?
        .to_string();
    let icon_filename = if icon_name.ends_with(".icns") {
        icon_name
    } else {
        format!("{icon_name}.icns")
    };
    let icon_path = app_path.join("Contents/Resources").join(&icon_filename);
    let file = std::fs::File::open(&icon_path).ok()?;
    let family = IconFamily::read(file).ok()?;

    // Preferred sizes in order: exact match first to avoid resampling, then larger
    // sizes that we'll downsample. Skip 16x16 (it's blurry on Retina).
    let candidates = [
        IconType::RGBA32_32x32,
        IconType::RGBA32_64x64,
        IconType::RGBA32_128x128,
        IconType::RGBA32_256x256,
        IconType::RGBA32_512x512,
    ];
    for icon_type in candidates {
        let Ok(icon) = family.get_icon_with_type(icon_type) else {
            continue;
        };
        let w = icon.width();
        let h = icon.height();
        let bytes = icon.into_data().to_vec();
        if w == MENU_ICON_SIZE && h == MENU_ICON_SIZE {
            return Some(AppIcon {
                rgba: bytes,
                width: w,
                height: h,
            });
        }
        // Downsample to MENU_ICON_SIZE.
        let img = RgbaImage::from_raw(w, h, bytes)?;
        let resized = DynamicImage::ImageRgba8(img).resize_exact(MENU_ICON_SIZE, MENU_ICON_SIZE, FilterType::Lanczos3);
        let rgba = resized.to_rgba8();
        return Some(AppIcon {
            rgba: rgba.into_raw(),
            width: MENU_ICON_SIZE,
            height: MENU_ICON_SIZE,
        });
    }
    None
}

/// Computes the candidate apps for a (possibly multi-) selection of files, folders, or
/// both. The first entry is the OS default for the first selected row.
///
/// Spawns a single worker thread with an 8 MB stack to absorb deep FileProvider
/// stacks. The caller blocks until results are ready; this should be invoked from
/// a `spawn_blocking` task in Tauri command code.
pub fn compute_open_with_menu(paths: Vec<PathBuf>) -> OpenWithMenu {
    if paths.is_empty() {
        return OpenWithMenu::default();
    }
    let handle = std::thread::Builder::new()
        .stack_size(THREAD_STACK_SIZE)
        .name("open_with_query".into())
        .spawn(move || {
            let kinds: Vec<NameKind> = paths.iter().map(|p| row_kind(p)).collect();
            let lists: Vec<Vec<PathBuf>> = paths
                .iter()
                .zip(&kinds)
                .map(|(p, kind)| candidates_for_path_cached(p, *kind))
                .collect();
            let candidates = intersect_candidate_lists(&lists)
                .into_iter()
                .filter_map(|app_path| {
                    // A listed app always has a bundle id; one without isn't offered.
                    let bundle_id = read_bundle_identifier(&app_path)?;
                    Some(app_candidate(app_path, bundle_id))
                })
                .collect::<Vec<_>>();
            (candidates, rows_hold_a_folder(kinds))
        })
        .expect("spawn open_with worker");
    let (mut candidates, rows_hold_a_folder) = handle.join().unwrap_or_default();
    // LaunchServices lists the default first.
    if let Some(first) = candidates.first_mut() {
        first.is_default = true;
    }
    OpenWithMenu {
        choices: OpenWithChoices { candidates },
        always: None,
        send_to: Vec::new(),
        rows_hold_a_folder,
    }
}

/// The remembered "Send to" apps at these paths as menu candidates, named and drawn like
/// LaunchServices' ones. An app with no bundle id keeps an empty one: its item is named by
/// its place in the list, and it's told apart from a candidate by its path. Blocking (each
/// bundle's `Info.plist` and `.icns`).
fn send_to_candidates(app_paths: Vec<PathBuf>) -> Vec<AppCandidate> {
    app_paths
        .into_iter()
        .map(|app_path| {
            let bundle_id = read_bundle_identifier(&app_path).unwrap_or_default();
            app_candidate(app_path, bundle_id)
        })
        .collect()
}

/// The app at `app_path` as a menu candidate, not marked as the default.
fn app_candidate(app_path: PathBuf, bundle_id: String) -> AppCandidate {
    AppCandidate {
        bundle_id,
        display_name: read_app_display_name(&app_path),
        icon: load_app_icon(&app_path),
        app_path,
        is_default: false,
    }
}

/// Launches the given paths with the chosen application via
/// `openURLs:withApplicationAtURL:configuration:completionHandler:`. Uses a single
/// multi-URL call so apps that aren't running launch once instead of per file.
pub fn open_paths_with(paths: &[PathBuf], app_path: &Path) -> Result<(), OpenWithLaunchError> {
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        // Build NSArray<NSURL> of the paths.
        let urls: Vec<Retained<NSURL>> = paths.iter().filter_map(|p| nsurl_from_path(p)).collect();
        if urls.is_empty() {
            return Err(OpenWithLaunchError::NoPath);
        }
        let url_refs: Vec<&NSURL> = urls.iter().map(|u| u.as_ref()).collect();
        let urls_array = NSArray::from_slice(&url_refs);

        let app_url = nsurl_from_path(app_path).ok_or(OpenWithLaunchError::NotLaunched)?;
        let config = NSWorkspaceOpenConfiguration::configuration();

        // Fire-and-forget launch: pass `None` for completion handler. Failures
        // surface as visual cues (no app launches), and we don't have a UI for
        // post-launch errors yet.
        workspace.openURLs_withApplicationAtURL_configuration_completionHandler(&urls_array, &app_url, &config, None);
        Ok(())
    })
}

/// Shows a native `NSOpenPanel` filtered to `.app` bundles, returning the chosen
/// app's path or `None` if the user cancelled or macOS wouldn't make a panel (the second
/// recorded for `native_picker::take_reason`). `purpose` picks its message ("the selected
/// files" or "the selected items"). Must be called on the main thread.
pub fn pick_app_via_open_panel(purpose: OpenPanelFor) -> Option<PathBuf> {
    use objc2::{ClassType, msg_send};
    use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel};
    autoreleasepool(|_| {
        // Asserts the main thread, which `+openPanel` needs; the typed binding took it as a
        // parameter, and the raw send below doesn't.
        let _mtm = objc2::MainThreadMarker::new().expect("pick_app_via_open_panel must be called from the main thread");
        // ❌ Not `NSOpenPanel::openPanel(mtm)`: that binding panics when AppKit returns nil,
        // and it did in the wild (CRASH-6AUVK, 0.62.0 on macOS 27.0.1, after an update had
        // replaced the app bundle on disk under the running process). Nil reads as a cancel,
        // recorded so the caller can say a restart fixes it (`native_picker.rs`).
        // SAFETY: `+[NSOpenPanel openPanel]` takes no arguments and returns an autoreleased
        // `NSOpenPanel` or nil, which `Option<Retained<NSOpenPanel>>` models; we're on the
        // main thread (asserted above), as AppKit requires.
        let panel: Option<Retained<NSOpenPanel>> = unsafe { msg_send![NSOpenPanel::class(), openPanel] };
        let Some(panel) = panel else {
            log::warn!(target: "open_with", "macOS returned no open panel for \"Other…\", so nothing opens");
            crate::native_picker::note_panel_refused();
            return None;
        };
        let message_key = match purpose {
            OpenPanelFor::Files => "menu.context.openWithPanelMessageFiles",
            OpenPanelFor::Items => "menu.context.openWithPanelMessageItems",
        };
        panel.setTitle(Some(&NSString::from_str(&crate::intl::menu_t(
            "menu.context.openWithPanelTitle",
        ))));
        panel.setMessage(Some(&NSString::from_str(&crate::intl::menu_t(message_key))));
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        panel.setResolvesAliases(true);
        // Filter to app bundles. `setAllowedContentTypes:` is the modern
        // macOS 11+ API but adding it would pull in `objc2-uniform-type-identifiers`.
        // The legacy extension-based filter still works and avoids an extra crate.
        let exts = NSArray::from_retained_slice(&[NSString::from_str("app")]);
        #[allow(
            deprecated,
            reason = "setAllowedContentTypes needs objc2-uniform-type-identifiers; \
                      the legacy extension filter still works and avoids the extra crate"
        )]
        panel.setAllowedFileTypes(Some(&exts));
        // Default location: /Applications, like Finder's "Other..." picker.
        let apps_url = NSURL::fileURLWithPath(&NSString::from_str("/Applications"));
        panel.setDirectoryURL(Some(&apps_url));

        let response: NSModalResponse = panel.runModal();
        if response != NSModalResponseOK {
            return None;
        }
        let url = panel.URL()?;
        let path = url.path()?;
        Some(PathBuf::from(path.to_string()))
    })
}

#[cfg(test)]
#[path = "open_with_macos_test.rs"]
mod tests;
