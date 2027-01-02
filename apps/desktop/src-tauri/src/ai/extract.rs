//! Keeps the llama-server runtime (the binary and its libraries) in the AI data directory in step
//! with the one the app carries ([`ensure_runtime`]) or downloads ([`ensure_pinned_runtime`]).
//!
//! One of the two runs before every start. A replacement is written into a staging folder, committed
//! by one rename, and then moved into place by a rename per file. A crash before the commit leaves the old runtime untouched, and one after it
//! gets finished on the next start. `ai/DETAILS.md` § Runtime updates.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use cmdr_fs::durable::{durable_write_json, open_to_sync, sync_to_drive};
use serde::{Deserialize, Serialize};

use super::runtime_files::{LLAMA_SERVER_BINARY, REQUIRED_DYLIB, is_dylib, is_runtime_file};
use super::runtime_pin::{PinnedRuntime, UnpackError};
use tauri::{AppHandle, Manager, Runtime};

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

/// Where this app's llama.cpp runtime comes from.
#[derive(Debug, Clone)]
pub(super) enum RuntimeSource {
    /// It's in the app.
    Bundled(BundledRuntime),
    /// It's downloaded with the model, and pinned to the byte.
    Pinned(&'static PinnedRuntime),
}

impl RuntimeSource {
    /// This app's source, `None` when it has none (off macOS).
    pub(super) fn locate<R: Runtime>(app: &AppHandle<R>) -> Option<Self> {
        match super::runtime_pin::pinned() {
            Some(pin) => Some(Self::Pinned(pin)),
            None => BundledRuntime::locate(app).map(Self::Bundled),
        }
    }
}

/// The llama.cpp runtime inside the app.
#[derive(Debug, Clone)]
pub(super) struct BundledRuntime {
    dir: PathBuf,
    /// The release this process launched with. An update rewrites the bundle under the running app.
    version: String,
}

impl BundledRuntime {
    /// The app's own runtime, `None` when it ships none (off macOS).
    fn locate<R: Runtime>(app: &AppHandle<R>) -> Option<Self> {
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
    #[error("the llama-server runtime isn't downloaded")]
    NotDownloaded,
    #[error("the installed llama-server runtime isn't one of ours, changed since, or couldn't be checked")]
    Untrusted,
    #[error(transparent)]
    Unpack(#[from] UnpackError),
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

/// What [`ensure_pinned_runtime`] found. The runtime may start in both cases.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum PinnedState {
    /// The pinned runtime, every byte of it.
    Current,
    /// Another release of ours, from before an update or after a downgrade. It works until the
    /// pinned one is downloaded.
    Older,
}

/// Checks the runtime in `ai_dir` right before it runs, after moving a downloaded one into place.
///
/// The pinned runtime matches its SHA-256s. Any other was put there by another version of Cmdr, so
/// `is_ours` decides file by file. A runtime that passes neither never runs, but stays: the check
/// itself may have hit a problem, and the download the caller starts replaces it.
///
/// Call it under the `MANAGER` lock with no server running (`server::prepare_runtime`).
pub(super) fn ensure_pinned_runtime(
    pin: &PinnedRuntime,
    ai_dir: &Path,
    is_ours: impl Fn(&Path) -> bool,
) -> Result<PinnedState, RuntimeError> {
    finish_replacement(ai_dir)?;
    if !is_runtime_extracted(ai_dir) {
        return Err(RuntimeError::NotDownloaded);
    }
    let is_pinned = read_record(ai_dir)?.is_some_and(|record| record.version == pin.id());
    if is_pinned && pin.matches(ai_dir) {
        remove_dylibs_except(ai_dir, |name| pin.files.iter().any(|file| file.name == name));
        return Ok(PinnedState::Current);
    }
    // Whatever the record says: a Cmdr from before it existed leaves it beside files of its own.
    if runtime_files(ai_dir)?.iter().all(|file| is_ours(file)) {
        return Ok(PinnedState::Older);
    }
    Err(RuntimeError::Untrusted)
}

/// Unpacks a downloaded runtime beside the one in use. Touches nothing that one uses, and nothing
/// reads the result before [`commit_pinned`].
pub(super) fn stage_pinned(pin: &PinnedRuntime, archive: &[u8], ai_dir: &Path) -> Result<(), RuntimeError> {
    let staging = ai_dir.join(STAGING_DIR);
    let staged = clear_staging(&staging)
        .and_then(|()| pin.unpack(archive, &staging).map_err(RuntimeError::from))
        .and_then(|()| {
            for file in &pin.files {
                make_executable(&staging.join(&file.name)).map_err(during("make the runtime executable"))?;
            }
            let files = pin.files.iter().map(|file| RuntimeFile {
                name: file.name.clone(),
                size: file.size_bytes,
            });
            write_record(&staging, pin.id(), files.collect())
        });
    if staged.is_err() {
        discard_staged(ai_dir); // Gives a full disk its space back.
    }
    staged
}

/// Commits what [`stage_pinned`] unpacked. With no server running it also moves into place; otherwise
/// the next start does that. Call it under the `MANAGER` lock.
pub(super) fn commit_pinned(ai_dir: &Path, server_runs: bool) -> Result<(), RuntimeError> {
    if server_runs {
        // Committed earlier this session and not started since, so it's whole and nothing uses it.
        remove_dir_if_present(&ai_dir.join(READY_DIR)).map_err(during("clear an unused download"))?;
    } else {
        finish_replacement(ai_dir)?;
    }
    fs::rename(ai_dir.join(STAGING_DIR), ai_dir.join(READY_DIR)).map_err(during("commit the new runtime"))?;
    if server_runs {
        Ok(())
    } else {
        finish_replacement(ai_dir)
    }
}

/// Throws a staged download away. Best-effort: the next one clears it too.
pub(super) fn discard_staged(ai_dir: &Path) {
    let _ = remove_dir_if_present(&ai_dir.join(STAGING_DIR));
}

/// Whether a start would find a runtime in `ai_dir`: in place, or committed and about to be. Cheap,
/// and says nothing about its bytes.
pub(super) fn is_runtime_installed(ai_dir: &Path) -> bool {
    is_runtime_extracted(ai_dir) || ai_dir.join(READY_DIR).join(RECORD_FILE).exists()
}

/// Every file of the runtime in `ai_dir`: the binary, and any library beside it, since it could load it.
fn runtime_files(ai_dir: &Path) -> Result<Vec<PathBuf>, RuntimeError> {
    let mut files = Vec::new();
    for entry in cmdr_fs::dir_read::read_dir(ai_dir).map_err(during("list the runtime"))? {
        let entry = entry.map_err(during("list the runtime"))?;
        if is_runtime_file(&entry.file_name().to_string_lossy()) {
            files.push(entry.path());
        }
    }
    Ok(files)
}

/// Removes the runtime and anything staged for it. The model and the AI state stay.
pub(super) fn remove_runtime(ai_dir: &Path) {
    let _ = fs::remove_file(ai_dir.join(LLAMA_SERVER_BINARY));
    let _ = fs::remove_file(ai_dir.join(RECORD_FILE));
    remove_dylibs_except(ai_dir, |_| false);
    for dir in [STAGING_DIR, READY_DIR] {
        let _ = remove_dir_if_present(&ai_dir.join(dir));
    }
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
    clear_staging(&staging)?;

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

    write_record(&staging, version.to_string(), files)?;

    fs::rename(&staging, ai_dir.join(READY_DIR)).map_err(during("commit the new runtime"))
}

/// Makes `staging` an empty folder.
fn clear_staging(staging: &Path) -> Result<(), RuntimeError> {
    remove_dir_if_present(staging).map_err(during("clear an interrupted copy"))?;
    fs::create_dir_all(staging).map_err(during("create the staging folder"))
}

/// Records what `staging` holds, last. Its full sync also covers the files before it, each already
/// handed to the drive.
fn write_record(staging: &Path, version: String, files: Vec<RuntimeFile>) -> Result<(), RuntimeError> {
    let json = serde_json::to_string_pretty(&RuntimeRecord { version, files })
        .map_err(io::Error::other)
        .map_err(during("record the runtime"))?;
    let temp = staging.join(format!("{RECORD_FILE}.tmp"));
    durable_write_json(&staging.join(RECORD_FILE), &temp, &json).map_err(during("record the runtime"))
}

/// Lets everyone run `file`, and only its owner change it.
fn make_executable(file: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(file, fs::Permissions::from_mode(0o755))?;
    }
    let _ = file;
    Ok(())
}

/// Copies one file, makes it executable, and hands it to the drive. Returns its size.
fn copy_runtime_file(from: &Path, to: &Path) -> io::Result<u64> {
    fs::copy(from, to)?;
    make_executable(to)?;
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
        for file in record.files.iter().filter(|file| is_runtime_file(&file.name)) {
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
