//! Keeps the llama-server runtime (the binary and its libraries) in the AI data directory in step
//! with the one the app ships.
//!
//! [`ensure_runtime`] runs before every start and replaces the runtime when the app's is another
//! release. A replacement is a copy into a staging folder, one rename that commits it, and then a
//! rename per file. A crash before the commit leaves the old runtime untouched, and one after it
//! gets finished on the next start. `ai/DETAILS.md` § Runtime updates.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use cmdr_fs::durable::{durable_write_json, open_to_sync, sync_to_drive};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime};

/// Binary filename for the llama-server executable.
pub const LLAMA_SERVER_BINARY: &str = "llama-server";

/// A library llama-server can't start without, under the name it loads it by: the bundle holds each
/// library under that name alone (`download-llama-server.go`). Installs from when it held three
/// names per library have this one too.
pub const REQUIRED_DYLIB: &str = "libllama.0.dylib";

/// Bundled resource directory containing pre-extracted llama-server files.
const BUNDLED_AI_DIR: &str = "resources/ai";

/// The bundle's file naming its llama.cpp release and layout (`Marker` in `download-llama-server.go`).
const BUNDLED_VERSION_FILE: &str = ".version";

/// Records which runtime the AI data directory holds ([`RuntimeRecord`]). Installs from before it
/// existed have none, which reads as outdated.
const RECORD_FILE: &str = "llama-runtime.json";

/// A copy in progress. Nothing reads it, so an interrupted one is thrown away.
const STAGING_DIR: &str = ".llama-runtime-staging";

/// A complete copy whose files are moving into place. Existing at all means a replacement was
/// committed and has to be finished; the record moves last.
const READY_DIR: &str = ".llama-runtime-ready";

/// The llama.cpp runtime inside the app.
#[derive(Debug, Clone)]
pub(super) struct BundledRuntime {
    dir: PathBuf,
    /// The release this process launched with. An update rewrites the bundle under the running app.
    version: String,
}

impl BundledRuntime {
    /// The app's own runtime, `None` when it ships none (off macOS).
    pub(super) fn locate<R: Runtime>(app: &AppHandle<R>) -> Option<Self> {
        let dir = app
            .path()
            .resolve(BUNDLED_AI_DIR, tauri::path::BaseDirectory::Resource)
            .ok()?;
        Self::at(dir)
    }

    pub(super) fn at(dir: PathBuf) -> Option<Self> {
        let version = read_bundled_version(&dir)?;
        Some(Self { dir, version })
    }

    /// Whether the files a start needs are in the app.
    pub(super) fn is_complete(&self) -> bool {
        is_runtime_extracted(&self.dir)
    }
}

/// The release in the app right now. The updater takes the version away before it touches the
/// runtime and puts it back once all of it is there (`sync_bundle` in
/// `updater/platform/macos/installer.rs`), so a bundle that has one is whole.
fn read_bundled_version(dir: &Path) -> Option<String> {
    let version = fs::read_to_string(dir.join(BUNDLED_VERSION_FILE)).ok()?;
    let version = version.trim();
    (!version.is_empty()).then(|| version.to_string())
}

/// Which release the AI data directory's runtime is, and the files it's made of.
///
/// The sizes are what notices files that changed behind the record's back: an uninstall, or a Cmdr
/// from before the record existed copying its own runtime over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RuntimeRecord {
    version: String,
    files: Vec<RuntimeFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RuntimeFile {
    name: String,
    size: u64,
}

/// What [`ensure_runtime`] found or did. The runtime can start in every case.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RuntimeState {
    /// It was the app's release already.
    Current,
    /// It was missing or another release, and is the app's now.
    Replaced,
    /// Replacing it didn't work (logged), and the one from before is untouched.
    KeptExisting,
}

/// Why there's no runtime to start.
#[derive(Debug, thiserror::Error)]
pub(super) enum RuntimeError {
    #[error("this app holds no complete llama-server runtime")]
    NotInApp,
    #[error("an update changed the app's llama-server runtime while Cmdr ran")]
    AppChanged,
    #[error("couldn't {step}: {source}")]
    Io { step: &'static str, source: io::Error },
}

/// Names the step an I/O call was for.
fn during(step: &'static str) -> impl FnOnce(io::Error) -> RuntimeError {
    move |source| RuntimeError::Io { step, source }
}

/// Whether `ai_dir` holds an extracted runtime: the binary and the library it can't start without.
pub(super) fn is_runtime_extracted(ai_dir: &Path) -> bool {
    ai_dir.join(LLAMA_SERVER_BINARY).exists() && ai_dir.join(REQUIRED_DYLIB).exists()
}

/// Makes `ai_dir` hold the runtime the app ships, replacing another release, older or newer.
///
/// Call it under the `MANAGER` lock with no server running (`server::prepare_runtime`). When
/// nothing changed it costs one small read and a `stat` per file.
pub(super) fn ensure_runtime(bundled: Option<&BundledRuntime>, ai_dir: &Path) -> Result<RuntimeState, RuntimeError> {
    // First, and whatever the app ships now: until it's done, the files are of two releases.
    finish_replacement(ai_dir)?;

    if let Some(bundled) = bundled
        && is_current(ai_dir, &bundled.version)
    {
        return Ok(RuntimeState::Current);
    }

    let can_keep = is_runtime_extracted(ai_dir);
    let staged = match bundled {
        None => Err(RuntimeError::NotInApp),
        Some(bundled) => match read_bundled_version(&bundled.dir) {
            // The next app's runtime, maybe with other flags: it waits for the relaunch, unless
            // there's no other.
            Some(now) if now == bundled.version || !can_keep => stage(&bundled.dir, &now, ai_dir),
            _ => Err(RuntimeError::AppChanged),
        },
    };
    if let Err(problem) = staged {
        // Gives a full disk its space back. Best-effort: the next copy clears it too.
        let _ = remove_dir_if_present(&ai_dir.join(STAGING_DIR));
        if !can_keep {
            return Err(problem);
        }
        log::warn!("AI: keeping the llama-server runtime from before, {problem}");
        return Ok(RuntimeState::KeptExisting);
    }

    finish_replacement(ai_dir)?;
    log::info!("AI: put the app's llama-server runtime in place");
    Ok(RuntimeState::Replaced)
}

/// Whether `ai_dir` holds `version`, whole.
fn is_current(ai_dir: &Path, version: &str) -> bool {
    let Ok(Some(record)) = read_record(ai_dir) else {
        return false;
    };
    record.version == version
        && record
            .files
            .iter()
            .all(|file| fs::metadata(ai_dir.join(&file.name)).is_ok_and(|m| m.len() == file.size))
}

/// The record in `dir`, `None` when there's none or it doesn't parse.
fn read_record(dir: &Path) -> Result<Option<RuntimeRecord>, RuntimeError> {
    match fs::read(dir.join(RECORD_FILE)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(during("read the runtime's record")(e)),
    }
}

/// Copies the app's runtime beside the one in use, and commits to it once it's whole and on the
/// drive. Touches nothing the current runtime uses.
fn stage(bundle_dir: &Path, version: &str, ai_dir: &Path) -> Result<(), RuntimeError> {
    let staging = ai_dir.join(STAGING_DIR);
    remove_dir_if_present(&staging).map_err(during("clear an interrupted copy"))?;
    fs::create_dir_all(&staging).map_err(during("create the staging folder"))?;

    let mut files = Vec::new();
    for entry in cmdr_fs::dir_read::read_dir(bundle_dir).map_err(during("list the app's runtime"))? {
        let entry = entry.map_err(during("list the app's runtime"))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !is_runtime_file(&name) || !entry.path().is_file() {
            continue;
        }
        let size = copy_runtime_file(&entry.path(), &staging.join(&name)).map_err(during("copy the app's runtime"))?;
        files.push(RuntimeFile { name, size });
    }
    if !is_runtime_extracted(&staging) {
        return Err(RuntimeError::NotInApp);
    }
    if read_bundled_version(bundle_dir).as_deref() != Some(version) {
        // An update ran during the copy, which may hold files of both.
        return Err(RuntimeError::AppChanged);
    }

    let record = RuntimeRecord {
        version: version.to_string(),
        files,
    };
    let json = serde_json::to_string_pretty(&record)
        .map_err(io::Error::other)
        .map_err(during("record the runtime"))?;
    // Its full sync also covers the files before it, each already handed to the drive.
    let temp = staging.join(format!("{RECORD_FILE}.tmp"));
    durable_write_json(&staging.join(RECORD_FILE), &temp, &json).map_err(during("record the runtime"))?;

    fs::rename(&staging, ai_dir.join(READY_DIR)).map_err(during("commit the new runtime"))
}

/// Copies one file, makes it executable, and hands it to the drive. Returns its size.
fn copy_runtime_file(from: &Path, to: &Path) -> io::Result<u64> {
    fs::copy(from, to)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(to, fs::Permissions::from_mode(0o755))?;
    }
    let file = open_to_sync(to)?;
    sync_to_drive(&file)?;
    Ok(file.metadata()?.len())
}

/// Moves a committed runtime into place: this run's, or one a crash interrupted. Does nothing when
/// there's none. Every step can be repeated, and needs no free space.
///
/// Renames, never copies over: a file macOS ran before keeps its signature cached by inode, and a
/// server still exiting keeps the files it opened.
fn finish_replacement(ai_dir: &Path) -> Result<(), RuntimeError> {
    let ready = ai_dir.join(READY_DIR);
    // No record means it already moved, and it moves last.
    if let Some(record) = read_record(&ready)? {
        for file in &record.files {
            match fs::rename(ready.join(&file.name), ai_dir.join(&file.name)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {} // moved before the interruption
                Err(e) => return Err(during("move the new runtime into place")(e)),
            }
        }
        // Libraries under names this release doesn't use: another release's, or the extra names
        // bundles once held each library under.
        remove_dylibs_except(ai_dir, |name| record.files.iter().any(|file| file.name == name));
        fs::rename(ready.join(RECORD_FILE), ai_dir.join(RECORD_FILE)).map_err(during("record the new runtime"))?;
    }
    remove_dir_if_present(&ready).map_err(during("clear the finished copy"))
}

fn remove_dir_if_present(dir: &Path) -> io::Result<()> {
    match cmdr_fs::dir_read::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Whether the bundle's file `name` belongs to the runtime. Keeps a stray file there from ever
/// landing on a model or the AI state.
fn is_runtime_file(name: &str) -> bool {
    name == LLAMA_SERVER_BINARY || is_dylib(name)
}

fn is_dylib(name: &str) -> bool {
    name.ends_with(".dylib")
}

/// Removes every extracted library from `ai_dir`, whatever it's named.
pub(super) fn remove_dylibs(ai_dir: &Path) {
    remove_dylibs_except(ai_dir, |_| false);
}

fn remove_dylibs_except(ai_dir: &Path, keep: impl Fn(&str) -> bool) {
    let Ok(entries) = cmdr_fs::dir_read::read_dir(ai_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if is_dylib(&name) && !keep(&name) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
#[path = "extract_test.rs"]
mod tests;
