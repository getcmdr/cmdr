//! "Go to path" (⌘G / Ctrl+G) over the demo's volume: the desktop's own rules
//! (`cmdr_fs::go_to_path`, which `apps/desktop/src-tauri/src/go_to_path/` runs over
//! the local disk), plus the dialog's recent paths, in memory by `cmdr-recents`'
//! rules, as `commands/go_to_path.rs` and `go_to_path/history.rs` answer them.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic, PathFlavor};
use cmdr_fs::go_to_name::{FoundPlace, Known, NamedHere, PlaceKind, Recent, matching_on_screen, rank};
use cmdr_fs::go_to_path::{FoundKind, GoToHost, GoToPathResolution, resolve as resolve_go_to};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_fold::Folding;
use cmdr_fs::path_completion::{Candidate, CompletionAsk, PathCompletion, TypedStart};
use cmdr_fs::typed_path::{TypedBy, resolve_typed_with};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_listing::{ListingId, Listings};
use cmdr_recents::RecentItem;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::invoke::{ok, parse};
use crate::typed_paths::DemoTypedPaths;

/// Every command [`DemoGoTo::invoke`] answers, by its Tauri name.
pub const GO_TO_COMMANDS: &[&str] = &[
    "resolve_go_to_path",
    "find_folders_by_name",
    "complete_typed_path",
    "stop_path_completion",
    "forget_folder_visits",
    "get_recent_paths",
    "add_recent_path",
    "remove_recent_path",
    "clear_recent_paths",
];

/// The dialog's cap, the desktop's `go_to_path::history::MAX_RECENTS`: digit keys 1–9 and 0.
const MAX_RECENTS: usize = 10;

/// The go-to dialog's backend over one in-memory volume.
pub struct DemoGoTo {
    paths: DemoTypedPaths<InMemoryVolume>,
    listings: Listings,
    recents: Mutex<Vec<RecentPathEntry>>,
    minted_ids: AtomicU64,
}

impl DemoGoTo {
    /// The dialog over `store` and the panes' `listings`, expanding `~` to `home`.
    pub fn new(store: Arc<InMemoryVolume>, listings: Listings, home: Option<String>) -> Self {
        Self {
            paths: DemoTypedPaths { volume: store, home },
            listings,
            recents: Mutex::new(Vec::new()),
            minted_ids: AtomicU64::new(0),
        }
    }

    /// Whether [`Self::invoke`] answers `command`.
    pub fn handles(command: &str) -> bool {
        GO_TO_COMMANDS.contains(&command)
    }

    /// Runs `command` with Tauri-style `args` (camelCase keys).
    pub async fn invoke(&self, command: &str, args: Value) -> Result<Value, Value> {
        match command {
            "resolve_go_to_path" => {
                let a: ResolveArgs = parse(command, args)?;
                ok(self.resolve(&a.input, &a.base_dir).await)
            }
            "find_folders_by_name" => {
                let a: FindArgs = parse(command, args)?;
                ok(self.find_by_name(&a))
            }
            "complete_typed_path" => {
                let a: CompleteArgs = parse(command, args)?;
                ok(self.complete(&a).await)
            }
            // The volume is in memory: by now there's no read left to stop, and nothing is kept.
            "stop_path_completion" => Ok(Value::Null),
            // The page counts no visits, so no row ever offers this.
            "forget_folder_visits" => Ok(Value::Bool(true)),
            "get_recent_paths" => ok(&*self.recents.lock_ignore_poison()),
            "add_recent_path" => {
                let a: AddArgs = parse(command, args)?;
                cmdr_recents::add_to(&mut self.recents.lock_ignore_poison(), a.entry, MAX_RECENTS, || {
                    format!("demo-{}", self.minted_ids.fetch_add(1, Ordering::Relaxed))
                });
                Ok(Value::Null)
            }
            "remove_recent_path" => {
                let a: IdArgs = parse(command, args)?;
                cmdr_recents::remove_from(&mut self.recents.lock_ignore_poison(), &a.id);
                Ok(Value::Null)
            }
            "clear_recent_paths" => {
                self.recents.lock_ignore_poison().clear();
                Ok(Value::Null)
            }
            other => Err(Value::String(format!("the browser demo doesn't answer `{other}`"))),
        }
    }

    /// The desktop's resolution over the volume. A pane folder that's no app path reads
    /// a relative input as nothing to go to, as the desktop does.
    async fn resolve(&self, input: &str, base_dir: &str) -> GoToPathResolution {
        let base = self.pane_folder(base_dir);
        resolve_go_to(input, base.as_deref(), &self.paths).await
    }

    /// The desktop's Tab over the volume, which tells `Docs` from `docs`.
    async fn complete(&self, asked: &CompleteArgs) -> PathCompletion {
        let Some(typed) = TypedStart::of(&asked.input, PathFlavor::Posix) else {
            return PathCompletion::Nothing;
        };
        if let Some(answer) = typed.place(asked.ask) {
            return answer;
        }
        let base = self.pane_folder(&asked.base_dir);
        let folder = resolve_typed_with(typed.folder(), base.as_deref(), TypedBy::Person, &self.paths).await;
        let Ok(folder) = folder.map(|typed| typed.path) else {
            return PathCompletion::Nothing;
        };
        // Through a link, as the desktop's disk lists one.
        let Some(target) = self.paths.volume.canonical_app_path(&folder) else {
            return PathCompletion::Nothing;
        };
        let Ok(entries) = self.paths.volume.list_directory(&target, None).await else {
            return PathCompletion::Nothing;
        };
        let is_folder = async |path: &AppPath| matches!(self.paths.found(path).await, Ok(Some(FoundKind::Directory)));
        let mut folders = Vec::new();
        for entry in &entries {
            let Some(path) = entry.path.file_name().and_then(|name| folder.join(name).ok()) else {
                continue;
            };
            if entry.is_directory || (entry.is_symlink && is_folder(&path).await) {
                let name = entry.name.shown().into_owned();
                folders.push(Candidate { name, path });
            }
        }
        let collator = self.listings.collator();
        typed.complete(asked.ask, &folders, Folding::Exact, |a, b| collator.compare(a, b))
    }
}

impl DemoGoTo {
    /// The folder a pane's path names. The page's left pane starts on `~` as such.
    fn pane_folder(&self, base_dir: &str) -> Option<AppPathBuf> {
        let expanded = cmdr_fs::tilde::expand_tilde_with(base_dir, self.paths.home.as_deref(), PathFlavor::Posix);
        AppPathBuf::parse(&expanded, PathFlavor::Posix).ok()
    }

    /// The desktop's ranking (`cmdr_fs::go_to_name`) without visits: the recents, what the text names in the pane's folder, the folders the pane shows, and the
    /// pane's own.
    fn find_by_name(&self, asked: &FindArgs) -> FoundPlaces {
        let parse = |text: &str| AppPathBuf::parse(text, PathFlavor::Posix).ok();
        let here = self.pane_folder(&asked.base_dir);
        let home = self.paths.home.as_deref().and_then(parse);
        let recents: Vec<Recent> = self
            .recents
            .lock_ignore_poison()
            .iter()
            .map_while(|recent| {
                let is_file = recent.is_file;
                parse(&recent.path).map(|path| Recent { path, is_file })
            })
            .collect();
        let named_here = match &asked.named_here {
            Some(GoToPathResolution::Directory { path, .. }) => parse(path).map(|path| (path, PlaceKind::Folder)),
            Some(GoToPathResolution::File { path, .. }) => parse(path).map(|path| (path, PlaceKind::File)),
            _ => None,
        }
        .map(|(path, kind)| NamedHere { path, kind });
        let known = Known {
            home: home.as_deref(),
            ..Known::default()
        };
        let on_screen = asked.pane.as_ref().map(|pane| {
            let id = ListingId::from_wire(pane.listing_id.as_str());
            let found = self.listings.with_rows(&id, pane.include_hidden, |rows| {
                let folders = rows.iter().filter(|entry| entry.is_directory);
                let named = folders.map(|entry| (entry.name.shown(), &*entry.path));
                matching_on_screen(&asked.input, named, &known, |folder| Some(folder.to_owned()))
            });
            found.unwrap_or_default()
        });
        let known = Known {
            here: here.as_deref(),
            named_here: named_here.as_ref(),
            recents: &recents,
            on_screen: on_screen.as_deref().unwrap_or_default(),
            ..known
        };
        let ranked = rank(&asked.input, &known, |_| false);
        FoundPlaces {
            rows: ranked.rows,
            more: ranked.more,
            visits_pending: false,
        }
    }
}

impl GoToHost for DemoTypedPaths<InMemoryVolume> {
    /// What's at `path`, following links as the desktop's `metadata` does. An in-memory
    /// volume always answers, so this is never "couldn't check".
    async fn found(&self, path: &AppPath) -> Result<Option<FoundKind>, VolumeError> {
        let Some(target) = self.volume.canonical_app_path(path) else {
            return Ok(None);
        };
        Ok(self.volume.get_metadata(&target).await.ok().map(|entry| {
            if entry.is_directory {
                FoundKind::Directory
            } else {
                FoundKind::File
            }
        }))
    }
}

/// `RecentPathEntry` in the app (`go_to_path/history.rs`, which lives in the app crate).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecentPathEntry {
    pub(crate) id: String,
    /// Unix epoch milliseconds.
    pub(crate) timestamp: i64,
    /// The resolved target the dialog jumped to.
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) is_file: bool,
}

impl RecentItem for RecentPathEntry {
    fn id(&self) -> &str {
        &self.id
    }

    fn set_id(&mut self, id: String) {
        self.id = id;
    }

    fn dedupe_key(&self) -> String {
        self.path.clone()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveArgs {
    input: String,
    /// The pane's folder, as an app path.
    base_dir: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompleteArgs {
    input: String,
    base_dir: String,
    ask: CompletionAsk,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FindArgs {
    input: String,
    base_dir: String,
    named_here: Option<GoToPathResolution>,
    pane: Option<PaneRows>,
}

/// `PaneRows` in the app (`go_to_path/by_name.rs`, which lives in the app crate).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaneRows {
    listing_id: String,
    include_hidden: bool,
}

/// `FoundPlaces` in the app (`go_to_path/by_name.rs`, which lives in the app crate).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FoundPlaces {
    rows: Vec<FoundPlace>,
    more: bool,
    visits_pending: bool,
}

#[derive(Deserialize)]
struct AddArgs {
    entry: RecentPathEntry,
}

#[derive(Deserialize)]
struct IdArgs {
    id: String,
}
