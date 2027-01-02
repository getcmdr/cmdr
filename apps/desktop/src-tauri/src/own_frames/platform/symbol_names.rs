//! The symbol file that ships beside a stripped app (`Contents/Resources/symbols/<arch>.cmdrsym`),
//! opened at launch and read at a panic, or at the next launch for macOS's own crash report.
//! `own_frames/DETAILS.md`.
//!
//! ❌ Nothing here may panic: the panic hook calls it.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// This build's symbol file, held open from launch. An update replaces the whole bundle while the
/// app runs; the open handle keeps reading the old file, which is the one that matches this image.
/// `None` in a build that isn't stripped, so it has none (dev, test, E2E).
static SYMBOLS: OnceLock<Option<File>> = OnceLock::new();

/// Opens the symbol file. One `open` call; nothing is read until something crashed.
pub(crate) fn open() {
    let _ = SYMBOLS.get_or_init(|| File::open(path_beside(&std::env::current_exe().ok()?)).ok());
}

/// The open file, if [`open`] ran and there is one.
pub(crate) fn opened() -> Option<&'static File> {
    SYMBOLS.get()?.as_ref()
}

/// A universal app carries a file for each CPU, as it carries an executable for each.
fn path_beside(exe: &Path) -> PathBuf {
    let contents = exe.parent().and_then(Path::parent).unwrap_or(Path::new("/"));
    contents
        .join("Resources/symbols")
        .join(format!("{}.cmdrsym", std::env::consts::ARCH))
}

/// The whole file, when it holds the symbols of the image `uuid`. Positioned reads, so two threads
/// panicking at once don't move each other's place.
pub(crate) fn read_for(file: &File, uuid: [u8; 16]) -> Option<Vec<u8>> {
    let mut head = [0u8; cmdr_symbols::HEAD_LEN];
    file.read_exact_at(&mut head, 0).ok()?;
    (cmdr_symbols::file_uuid(&head)? == uuid).then_some(())?;
    let mut whole = vec![0u8; usize::try_from(cmdr_symbols::file_len(&head)?).ok()?];
    file.read_exact_at(&mut whole, 0).ok()?;
    Some(whole)
}

/// The functions at `offsets` into the image `uuid`, from the open symbol file, or from the one an
/// earlier build kept in `data_dir` when the app has been updated since.
pub(crate) fn names_in_image(
    data_dir: &Path,
    uuid: [u8; 16],
    offsets: &[u64],
) -> Option<Vec<Option<cmdr_symbols::Name>>> {
    let shipped = opened().and_then(|file| read_for(file, uuid));
    let whole = shipped.or_else(|| read_for(&File::open(kept_path(data_dir, uuid)).ok()?, uuid))?;
    cmdr_symbols::names_at(&whole, uuid, offsets)
}

const KEPT_DIR: &str = "crash-symbols";

fn kept_path(data_dir: &Path, uuid: [u8; 16]) -> PathBuf {
    let name: String = uuid.iter().map(|byte| format!("{byte:02x}")).collect();
    data_dir.join(KEPT_DIR).join(format!("{name}.cmdrsym"))
}

/// Copies the open symbol file to `data_dir` unless it's there, then drops the other builds'. An
/// unstripped build has none to keep, and leaves what's there alone.
pub(super) fn keep_in(data_dir: &Path, uuid: [u8; 16]) {
    if let Some(symbols) = opened().and_then(|file| read_for(file, uuid)) {
        keep(data_dir, uuid, &symbols);
    }
}

fn keep(data_dir: &Path, uuid: [u8; 16], symbols: &[u8]) {
    let kept = kept_path(data_dir, uuid);
    if !kept.exists() {
        let written = std::fs::create_dir_all(data_dir.join(KEPT_DIR))
            .and_then(|()| cmdr_fs::private_file::write_atomically(&kept, symbols));
        if let Err(e) = written {
            log::debug!("Crash reporter: couldn't keep this build's symbol file: {e}");
            return;
        }
    }
    let Ok(entries) = cmdr_fs::dir_read::read_dir(data_dir.join(KEPT_DIR)) else {
        return;
    };
    for other in entries.flatten().map(|entry| entry.path()).filter(|path| *path != kept) {
        let _ = std::fs::remove_file(other);
    }
}

#[cfg(test)]
mod tests {
    use super::{keep, kept_path, names_in_image, path_beside};

    #[test]
    fn the_symbol_file_is_in_the_bundles_resources() {
        let path = path_beside(std::path::Path::new("/Applications/Cmdr.app/Contents/MacOS/Cmdr"));
        let expected = format!(
            "/Applications/Cmdr.app/Contents/Resources/symbols/{}.cmdrsym",
            std::env::consts::ARCH
        );
        assert_eq!(path, std::path::Path::new(&expected));
    }

    /// A native crash, then an update, then the launch that reads the crash: the bundle's symbol file
    /// is the new build's, and the old build's names come from the copy it kept.
    #[test]
    fn a_crash_of_the_build_before_the_update_still_gets_its_names() {
        let data = crate::test_support::TestDir::new("kept-symbols");
        let old = [1; 16];
        let symbols = cmdr_symbols::encode(old, 0x100, &[(0, "cmdr_lib::before".to_string())]).expect("encodes");
        keep(&data, old, &symbols);

        let names = names_in_image(&data, old, &[0x10]).expect("the kept file");
        assert_eq!(
            names[0].as_ref().map(|name| name.name.as_str()),
            Some("cmdr_lib::before")
        );
        assert_eq!(names_in_image(&data, [9; 16], &[0x10]), None, "a build nobody kept");

        // The updated build keeps its own instead, once the launch has read the crash.
        let new = [2; 16];
        let symbols = cmdr_symbols::encode(new, 0x100, &[(0, "cmdr_lib::after".to_string())]).expect("encodes");
        keep(&data, new, &symbols);
        assert!(kept_path(&data, new).exists());
        assert!(!kept_path(&data, old).exists());
    }
}
