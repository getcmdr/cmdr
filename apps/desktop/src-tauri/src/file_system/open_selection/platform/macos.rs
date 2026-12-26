//! macOS: LaunchServices' app for each file, and one `open -a` per app.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::super::plan::{AtPath, DefaultApp, Desktop};
use super::super::programs;
use crate::file_system::from_app::SentPaths;
use crate::file_system::open_rules::RuleOpen;
use crate::file_system::open_with::{alias_target, default_app_for_file, read_bundle_identifier};

/// LaunchServices descends into FileProvider XPC for a file that lives in the cloud
/// (`file_system/CLAUDE.md`).
const THREAD_STACK_SIZE: usize = 8 * 1024 * 1024;

// DEFAULT-OK: an empty cache of answers asked for so far, which claims nothing.
#[derive(Default)]
struct LaunchServices {
    /// Whether the app at each path runs what it's handed: one `Info.plist` read per app.
    runners: RefCell<HashMap<String, bool>>,
}

pub(super) fn with_desktop<T: Send + 'static>(
    _sent: SentPaths,
    ask: impl FnOnce(&dyn Desktop) -> T + Send + 'static,
) -> Option<T> {
    std::thread::Builder::new()
        .name("open-selection".into())
        .stack_size(THREAD_STACK_SIZE)
        .spawn(|| ask(&LaunchServices::default()))
        .ok()?
        .join()
        .ok()
}

impl Desktop for LaunchServices {
    fn at(&self, _path_text: &str, path: &Path) -> AtPath {
        super::stat(path)
    }

    fn rule(&self, path_text: &str) -> RuleOpen {
        super::rule(path_text)
    }

    /// Asked per file, ❌ never per extension: Get Info's "Open with" can give one file an app of
    /// its own, and Enter alone follows that.
    fn default_app(&self, path: &Path) -> DefaultApp {
        default_app_for_file(path).map_or(DefaultApp::NoApp, |app| {
            DefaultApp::App(app.to_string_lossy().into_owned())
        })
    }

    fn runs(&self, extension: Option<&str>, _path: &Path, app: Option<&str>) -> bool {
        let app_runs_files = app.is_some_and(|app| {
            *self.runners.borrow_mut().entry(app.to_string()).or_insert_with(|| {
                read_bundle_identifier(Path::new(app)).is_some_and(|id| {
                    !id.is_empty()
                        && (programs::macos_app_runs_its_files(&id)
                            || crate::file_system::terminal::choice_display_name(&id).is_some())
                })
            })
        });
        programs::runs_on_macos(extension, app_runs_files)
    }

    /// A Finder alias counts too: Finder is its default app, and opens what it leads to, an app
    /// included.
    fn link_target(&self, path: &Path) -> Option<PathBuf> {
        let end = super::symlink_target(path);
        alias_target(end.as_deref().unwrap_or(path)).or(end)
    }
}

/// The most bytes of paths one `open` is handed: macOS takes 1 MB of arguments and environment
/// together. Past it a second `open` brings the rest to the app the first one started.
#[cfg(not(feature = "playwright-e2e"))]
const MAX_PATH_BYTES: usize = 512 * 1024;

#[cfg(not(feature = "playwright-e2e"))]
pub(super) async fn launch_together(
    app: String,
    files: Vec<String>,
    _sent: SentPaths,
) -> Result<(), crate::file_system::default_app::OpenPathError> {
    let mut rest = files.as_slice();
    while !rest.is_empty() {
        let mut bytes = 0;
        let fits = rest
            .iter()
            .take_while(|file| {
                bytes += file.len();
                bytes <= MAX_PATH_BYTES
            })
            .count()
            .max(1);
        let (now, later) = rest.split_at(fits);
        crate::file_system::default_app::run_opener("open", vec!["-a".into(), app.clone().into()], now).await?;
        rest = later;
    }
    Ok(())
}
