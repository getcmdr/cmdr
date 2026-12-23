//! Which app each file of a selection goes to, and which files stay closed. Pure: the OS answers
//! through [`Desktop`], so every rule here is tested on every OS.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::StayedClosed;
use crate::file_system::open_rules::RuleOpen;
use crate::file_system::open_rules::rules::extension_key;

/// What's at a file's path right now, never followed into: a `stat`, so a file that only lives in
/// the cloud isn't downloaded for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AtPath {
    File,
    /// A folder, or anything else that's no plain file.
    Other,
    Nothing,
    /// Windows: a file whose path has no plain spelling another app reads. Known up front, or it
    /// would hold back every other file of its app.
    #[cfg_attr(
        not(target_os = "windows"),
        allow(dead_code, reason = "only Windows apps need the plain spelling")
    )]
    NoPlainPath,
}

/// The app the OS opens a file in by default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DefaultApp {
    /// An app that can be handed files, by the OS's own name for it: the bundle's path on macOS,
    /// the Shell handler's id on Windows, the desktop-file id on Linux.
    App(String),
    /// The OS has a way to open it, but none that takes several files from us, so each file is
    /// opened as Enter opens it alone.
    #[cfg_attr(
        target_os = "macos",
        allow(dead_code, reason = "every macOS app takes its files in one launch")
    )]
    OneByOne,
    /// No app opens it.
    #[cfg_attr(
        target_os = "linux",
        allow(dead_code, reason = "on Linux `xdg-open` has the last word, and refuses by itself")
    )]
    NoApp,
}

/// What the plan asks of the OS.
pub(super) trait Desktop {
    fn at(&self, path: &Path) -> AtPath;
    /// The open rule for the file at this path text (`open_rules::host::rule_open_for`).
    fn rule(&self, path_text: &str) -> RuleOpen;
    fn default_app(&self, path: &Path) -> DefaultApp;
    /// Whether opening a file with this extension key in `app` runs it
    /// (`programs.rs`).
    fn runs(&self, extension: Option<&str>, path: &Path, app: Option<&str>) -> bool;
}

/// How one group of files starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Launch {
    /// The app takes all of the group's files at once.
    Together { app: String },
    /// The file opens as Enter opens it alone. Always one file.
    Alone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Group {
    pub(super) launch: Launch,
    /// Indices into the selection, in its order.
    pub(super) files: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Plan {
    /// In the order the pane shows each app's first file.
    pub(super) launches: Vec<Group>,
    /// One slot per file of the selection: why it stays closed, `None` when a launch has it.
    pub(super) closed: Vec<Option<StayedClosed>>,
}

/// Plans `paths`, the selection's path texts in the pane's order. Blocking: a `stat` and an app
/// lookup per file.
pub(super) fn plan(paths: &[String], desktop: &dyn Desktop) -> Plan {
    let mut launches: Vec<Group> = Vec::new();
    let mut group_of: HashMap<String, usize> = HashMap::new();
    let mut rules: HashMap<Option<String>, RuleOpen> = HashMap::new();
    let mut closed = Vec::with_capacity(paths.len());
    for (at, text) in paths.iter().enumerate() {
        let route = route(text, desktop, &mut rules);
        closed.push(route.as_ref().err().cloned());
        let Ok(launch) = route else { continue };
        if let Launch::Together { app } = &launch {
            // Windows compares handler ids and paths ignoring case, and macOS bundles live on a
            // case-insensitive disk; two Linux ids that differ by case alone don't exist.
            let next = launches.len();
            let group = *group_of.entry(app.to_lowercase()).or_insert(next);
            if group < next {
                launches[group].files.push(at);
                continue;
            }
        }
        launches.push(Group {
            launch,
            files: vec![at],
        });
    }
    Plan { launches, closed }
}

/// Where one file goes, or why it stays closed. The order matters: a file that's gone is gone
/// whatever rule names its type, and a rule's missing app never falls back to the default (#729).
fn route(
    text: &str,
    desktop: &dyn Desktop,
    rules: &mut HashMap<Option<String>, RuleOpen>,
) -> Result<Launch, StayedClosed> {
    let path: PathBuf = crate::commands::wire_path::native(text).map_err(|_| StayedClosed::NotOnThisMac)?;
    match desktop.at(&path) {
        AtPath::File => {}
        AtPath::Nothing => return Err(StayedClosed::Gone),
        AtPath::NoPlainPath => return Err(StayedClosed::NoPlainPath),
        // It was a file when the pane listed it.
        AtPath::Other => return Err(StayedClosed::NotOpened),
    }
    let extension = extension_key(text);
    let rule = rules
        .entry(extension.clone())
        .or_insert_with(|| desktop.rule(text))
        .clone();
    let app = match rule {
        RuleOpen::Missing { extension, app_name } => return Err(StayedClosed::RuleAppMissing { extension, app_name }),
        RuleOpen::App(app) => {
            let app = app.to_string_lossy().into_owned();
            // The rule is the person's own word for this type, so only an app that runs what it's
            // handed counts: a `.command` with a rule for a text editor is text.
            if desktop.runs(None, &path, Some(&app)) {
                return Err(StayedClosed::RunsWhenOpened);
            }
            return Ok(Launch::Together { app });
        }
        RuleOpen::NoRule => desktop.default_app(&path),
    };
    let app_id = match &app {
        DefaultApp::App(id) => Some(id.as_str()),
        DefaultApp::OneByOne | DefaultApp::NoApp => None,
    };
    if desktop.runs(extension.as_deref(), &path, app_id) {
        return Err(StayedClosed::RunsWhenOpened);
    }
    match app {
        DefaultApp::App(app) => Ok(Launch::Together { app }),
        DefaultApp::OneByOne => Ok(Launch::Alone),
        DefaultApp::NoApp => Err(StayedClosed::NoApp),
    }
}
