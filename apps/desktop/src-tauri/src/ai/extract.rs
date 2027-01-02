//! Copies bundled llama-server binary and shared libraries to the AI data directory.

use std::fs;
use std::path::Path;

use cmdr_fs::log_private::LogPrivate;
use tauri::{AppHandle, Manager, Runtime};

use crate::pluralize::pluralize;

/// Binary filename for the llama-server executable.
pub const LLAMA_SERVER_BINARY: &str = "llama-server";

/// A library llama-server can't start without, under the name it loads it by: the bundle holds each
/// library under that name alone (`download-llama-server.go`). Installs from when it held three
/// names per library have this one too.
pub const REQUIRED_DYLIB: &str = "libllama.0.dylib";

/// Bundled resource directory containing pre-extracted llama-server files.
const BUNDLED_AI_DIR: &str = "resources/ai";

/// Copies llama-server and its dylibs from the bundled resources to the AI data directory.
pub fn extract_bundled_llama_server<R: Runtime>(app: &AppHandle<R>, ai_dir: &Path) -> Result<(), String> {
    log::debug!(
        "AI: copying bundled llama-server runtime to {:?}...",
        LogPrivate::dir_path(ai_dir)
    );

    let resource_dir = app
        .path()
        .resolve(BUNDLED_AI_DIR, tauri::path::BaseDirectory::Resource)
        .map_err(|e| format!("Failed to resolve bundled AI resource path: {e}"))?;
    copy_runtime(&resource_dir, ai_dir)
}

/// Whether `ai_dir` holds an extracted runtime: the binary and the library it can't start without.
pub(super) fn is_runtime_extracted(ai_dir: &Path) -> bool {
    ai_dir.join(LLAMA_SERVER_BINARY).exists() && ai_dir.join(REQUIRED_DYLIB).exists()
}

/// Replaces the runtime in `ai_dir` with the one in `resource_dir`.
fn copy_runtime(resource_dir: &Path, ai_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(ai_dir).map_err(|e| format!("Failed to create AI directory: {e}"))?;

    if !resource_dir.exists() {
        return Err(format!("Bundled AI resource directory not found at: {resource_dir:?}"));
    }

    let entries =
        cmdr_fs::dir_read::read_dir(resource_dir).map_err(|e| format!("Failed to read bundled AI directory: {e}"))?;

    // An earlier install may have left libraries under names the bundle no longer holds.
    remove_dylibs(ai_dir);

    let mut copied_count: usize = 0;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to read directory entry: {e}"))?;
        let src_path = entry.path();

        // Skip non-files (directories, the .version marker, etc.)
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }

        let dest_path = ai_dir.join(&*name);

        // Copy regular file
        if !src_path.is_file() {
            continue;
        }

        fs::copy(&src_path, &dest_path).map_err(|e| format!("Failed to copy {name}: {e}"))?;

        // Ensure executable permissions
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::Permissions::from_mode(0o755);
            fs::set_permissions(&dest_path, perms).map_err(|e| format!("Failed to set permissions on {name}: {e}"))?;
        }

        copied_count += 1;
    }

    if copied_count == 0 {
        return Err(String::from("No files found in bundled AI resource directory"));
    }

    // Verify the binary was copied
    let binary_path = ai_dir.join(LLAMA_SERVER_BINARY);
    if !binary_path.exists() {
        return Err(String::from("llama-server binary not found in bundled resources"));
    }

    log::debug!(
        "AI: copied {} from bundled resources",
        pluralize(copied_count as u64, "file")
    );
    Ok(())
}

/// Removes every extracted library from `ai_dir`, whatever it's named.
pub(super) fn remove_dylibs(ai_dir: &Path) {
    let Ok(entries) = cmdr_fs::dir_read::read_dir(ai_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.path().extension().is_some_and(|ext| ext == "dylib") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uninstalling the model leaves the libraries, and older bundles held each one under three
    /// names, so a reinstall would otherwise keep the two nothing loads.
    #[test]
    fn extracting_over_an_older_install_leaves_each_library_once() {
        let bundle = tempfile::tempdir().expect("create a bundle folder");
        let ai_dir = tempfile::tempdir().expect("create an AI folder");
        for name in [LLAMA_SERVER_BINARY, REQUIRED_DYLIB, ".version"] {
            fs::write(bundle.path().join(name), "new").expect("write a bundled file");
        }
        for name in [
            "libllama.0.0.7815.dylib",
            REQUIRED_DYLIB,
            "libllama.dylib",
            "model.gguf",
        ] {
            fs::write(ai_dir.path().join(name), "old").expect("write an installed file");
        }

        copy_runtime(bundle.path(), ai_dir.path()).expect("extract");

        let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(ai_dir.path())
            .expect("list the AI folder")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, [REQUIRED_DYLIB, LLAMA_SERVER_BINARY, "model.gguf"]);
        assert_eq!(fs::read(ai_dir.path().join(REQUIRED_DYLIB)).expect("read it"), b"new");
        assert!(is_runtime_extracted(ai_dir.path()));
    }

    /// `is_fully_installed` asks for `REQUIRED_DYLIB`, so a llama.cpp bump that renames the library
    /// would make every finished install look incomplete.
    #[cfg(target_os = "macos")] // Only a macOS build fetches the real files; elsewhere `resources/ai` holds a placeholder.
    #[test]
    fn the_bundle_holds_the_required_library_as_a_real_file() {
        let bundled = Path::new(env!("CARGO_MANIFEST_DIR")).join(BUNDLED_AI_DIR);
        for name in [LLAMA_SERVER_BINARY, REQUIRED_DYLIB] {
            let metadata = fs::symlink_metadata(bundled.join(name)).expect("the build fetches it");
            assert!(metadata.is_file(), "{name} is a real file");
        }
    }
}
