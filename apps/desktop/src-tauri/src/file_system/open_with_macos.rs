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
use objc2_foundation::{NSArray, NSBundle, NSString, NSURL};
use plist::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use cmdr_fs::file_extension::NameKind;

use crate::file_system::open_rules::platform as rules_platform;
use crate::file_system::send_to::SEND_TO;
use crate::file_system::send_to::lookup::Lookup;
use crate::file_system::send_to::remember::rows_hold_a_folder;

/// How long a right-click's "Open with" waits for the remembered apps to be found and drawn.
/// Each is a LaunchServices lookup, or a `stat` of a saved path that can hang on a dead mount;
/// past this the submenu goes on without them, and the answer, once it lands, serves the next
/// right-click (`send_to/lookup.rs`).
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
    /// most [`SEND_TO_BUDGET`]: finding each app and reading its bundle.
    pub fn with_send_to(mut self) -> Self {
        let (revision, entries) = SEND_TO.snapshot();
        let key = (revision, apps_changed_generation());
        let found = SEND_TO_APPS.get(key, SEND_TO_BUDGET, move || {
            send_to_candidates(
                entries
                    .iter()
                    .filter_map(|entry| rules_platform::find_app(&entry.app))
                    .collect(),
            )
        });
        if found.is_none() {
            log::debug!(target: "send_to", "The remembered apps weren't found in {SEND_TO_BUDGET:?}; this menu goes without them");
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
        choices: OpenWithChoices {
            candidates,
            ..OpenWithChoices::default()
        },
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
/// app's path or `None` if the user cancelled or macOS wouldn't make a panel. `purpose`
/// picks its message ("the selected files" or "the selected items"). Must be called on the
/// main thread.
pub fn pick_app_via_open_panel(purpose: OpenPanelFor) -> Option<PathBuf> {
    use objc2::{ClassType, msg_send};
    use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel};
    autoreleasepool(|_| {
        // Asserts the main thread, which `+openPanel` needs; the typed binding took it as a
        // parameter, and the raw send below doesn't.
        let _mtm = objc2::MainThreadMarker::new().expect("pick_app_via_open_panel must be called from the main thread");
        // ❌ Not `NSOpenPanel::openPanel(mtm)`: that binding panics when AppKit returns nil,
        // and it did in the wild (CRASH-6AUVK, 0.62.0 on macOS 27.0.1, after an update had
        // replaced the app bundle on disk under the running process). Nil reads as a cancel.
        // SAFETY: `+[NSOpenPanel openPanel]` takes no arguments and returns an autoreleased
        // `NSOpenPanel` or nil, which `Option<Retained<NSOpenPanel>>` models; we're on the
        // main thread (asserted above), as AppKit requires.
        let panel: Option<Retained<NSOpenPanel>> = unsafe { msg_send![NSOpenPanel::class(), openPanel] };
        let Some(panel) = panel else {
            log::warn!(target: "open_with", "macOS returned no open panel for \"Other…\", so nothing opens");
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
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    /// Every plain folder shares one list, whatever its name says; a package opens like a file
    /// of its type, so it keeps its extension (`Notes.rtfd` asks what `.rtfd` files open in).
    #[test]
    fn a_folder_is_keyed_as_a_folder_and_a_package_by_its_extension() {
        assert_eq!(
            cache_key(Path::new("/Users/test_user_1/Photos"), NameKind::Folder),
            Some(CacheKey::Folder)
        );
        assert_eq!(
            cache_key(Path::new("/Users/test_user_1/backup.2024"), NameKind::Folder),
            Some(CacheKey::Folder)
        );
        assert_eq!(
            cache_key(Path::new("/Users/test_user_1/Notes.RTFD"), NameKind::Package),
            Some(CacheKey::Ext("rtfd".to_string()))
        );
        assert_eq!(
            cache_key(Path::new("/Users/test_user_1/photo.JPG"), NameKind::File),
            Some(CacheKey::Ext("jpg".to_string()))
        );
        assert_eq!(
            cache_key(Path::new("/Users/test_user_1/Makefile"), NameKind::File),
            None
        );
    }

    fn app(bundle_id: &str, bundle: &str, is_default: bool) -> AppCandidate {
        AppCandidate {
            bundle_id: bundle_id.to_string(),
            display_name: bundle.trim_start_matches('/').trim_end_matches(".app").to_string(),
            app_path: PathBuf::from(bundle),
            icon: None,
            is_default,
        }
    }

    fn menu_of(candidates: Vec<AppCandidate>) -> OpenWithMenu {
        OpenWithMenu {
            choices: OpenWithChoices {
                candidates,
                ..OpenWithChoices::default()
            },
            ..OpenWithMenu::default()
        }
    }

    fn paths<'a>(apps: impl IntoIterator<Item = &'a AppCandidate>) -> Vec<&'a Path> {
        apps.into_iter().map(|app| app.app_path.as_path()).collect()
    }

    /// A remembered app shows once, in "Send to", whether the candidates list it by the same id
    /// in another case or (for a bundle without one) by the same path.
    #[test]
    fn a_remembered_app_leaves_the_candidates() {
        let mut menu = menu_of(vec![
            app("com.example.finder", "/Finder.app", true),
            app("com.example.editor", "/Editor.app", false),
            app("com.example.viewer", "/Viewer.app", false),
        ]);
        menu.add_send_to(vec![
            app("COM.EXAMPLE.EDITOR", "/Applications/Editor.app", false),
            app("", "/Viewer.app", false),
            app("com.example.other", "/Other.app", false),
        ]);
        assert_eq!(paths(menu.listed()), vec![Path::new("/Finder.app")]);
        assert_eq!(
            menu.choices.candidates.len(),
            3,
            "the rule submenu still offers every app"
        );
        assert_eq!(
            paths(&menu.send_to),
            vec![
                Path::new("/Applications/Editor.app"),
                Path::new("/Viewer.app"),
                Path::new("/Other.app")
            ]
        );
    }

    /// The OS default moved up into "Send to" keeps its "(default)" mark, and nothing else
    /// gains one.
    #[test]
    fn the_default_keeps_its_mark_in_send_to() {
        let mut menu = menu_of(vec![
            app("com.example.finder", "/Finder.app", true),
            app("com.example.editor", "/Editor.app", false),
        ]);
        menu.add_send_to(vec![
            app("com.example.editor", "/Editor.app", false),
            app("com.example.finder", "/Finder.app", false),
        ]);
        let marks: Vec<bool> = menu.send_to.iter().map(|app| app.is_default).collect();
        assert_eq!(marks, vec![false, true]);
        assert!(menu.listed().is_empty());
    }

    /// Two bundles with no id are the same app only at the same path.
    #[test]
    fn apps_without_a_bundle_id_compare_by_path() {
        assert!(same_app(
            &app("", "/A.app", false),
            &app("com.example.a", "/A.app", false)
        ));
        assert!(!same_app(&app("", "/A.app", false), &app("", "/B.app", false)));
        assert!(!same_app(
            &app("com.example.a", "/A.app", false),
            &app("com.example.b", "/A.app", false)
        ));
    }

    /// An `.app` folder whose `Info.plist` names the app `plist_name`.
    fn fake_bundle(dir: &Path, folder: &str, plist_name: &str) -> PathBuf {
        let app = dir.join(folder);
        std::fs::create_dir_all(app.join("Contents")).expect("create the bundle's Contents folder");
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleDisplayName</key><string>{plist_name}</string>
<key>CFBundleName</key><string>{plist_name}</string>
</dict></plist>"#
        );
        std::fs::write(app.join("Contents/Info.plist"), plist).expect("write the bundle's Info.plist");
        app
    }

    /// VS Code's plist says `Code`, while Finder, Spotlight, and the Dock all say
    /// `Visual Studio Code`. A menu row or a settings row reads like the latter.
    #[test]
    fn an_app_is_named_the_way_finder_shows_it() {
        let dir = TestDir::new("app_display_name");
        let app = fake_bundle(&dir, "Visual Studio Code.app", "Code");
        assert_eq!(read_app_display_name(&app), "Visual Studio Code");
    }

    /// TextEdit ships with macOS, so LaunchServices always knows where it is.
    #[test]
    fn launchservices_finds_textedit_by_bundle_id() {
        assert!(installed_app_path("com.apple.TextEdit").is_some_and(|path| path.is_dir()));
    }

    #[test]
    fn a_bundle_that_is_gone_is_named_by_its_folder() {
        assert_eq!(
            read_app_display_name(Path::new("/nonexistent/Gone Editor.app")),
            "Gone Editor"
        );
    }

    #[test]
    fn an_app_on_another_volume_or_in_the_trash_isnt_on_this_disk() {
        assert!(counts_as_on_this_disk(Path::new(
            "/Library/Application Support/X/Helper.app"
        )));
        assert!(!counts_as_on_this_disk(Path::new(
            "/Volumes/Backup/Applications/Tool.app"
        )));
        assert!(!counts_as_on_this_disk(Path::new("/Users/test_user_1/.Trash/Tool.app")));
    }

    /// Finder's "Show all filename extensions" makes the display name keep `.app`.
    #[test]
    fn a_trailing_app_extension_is_trimmed() {
        assert_eq!(trim_app_extension("Visual Studio Code.app"), "Visual Studio Code");
        assert_eq!(trim_app_extension("Notes.APP"), "Notes");
        assert_eq!(trim_app_extension("Sublime Text"), "Sublime Text");
        assert_eq!(trim_app_extension(".app"), ".app");
    }
}
