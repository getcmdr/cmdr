//! A drive a test can pull: a small virtual disk, formatted NTFS, mounted at a folder of its own,
//! and detached under whatever is open or mapped on it. To the programs using it that's a USB
//! drive coming out: Windows removes the disk without asking them.
//!
//! It takes an administrator's token (`diskpart`'s own rule), which CI's runner has.
//! [`DetachableDisk::attach_or_skip`] answers `None`, with the skip marker, without one, and fails
//! on CI, so a green Windows lane means the drive really was pulled.

use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use windows_sys::Win32::Foundation::ERROR_ELEVATION_REQUIRED;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING;

use crate::testing::{SKIP_MARKER, TestDir};

/// The attached disk. Dropping it detaches it and deletes its image; a test process killed before
/// that leaves a 64 MB disk attached until the next restart.
pub struct DetachableDisk {
    image: PathBuf,
    root: PathBuf,
    attached: bool,
    scratch: TestDir,
}

impl DetachableDisk {
    /// A fresh, empty disk, or `None` when this process may not attach one.
    ///
    /// # Panics
    ///
    /// When `diskpart` runs and refuses, or on CI without the token.
    #[allow(
        clippy::print_stderr,
        reason = "the skip notice belongs in the test's captured output, like `skip_without_symlinks`'s"
    )]
    pub fn attach_or_skip() -> Option<Self> {
        let scratch = TestDir::new("detachable_disk");
        let image = scratch.join("disk.vhdx");
        let root = scratch.join("drive");
        std::fs::create_dir(&root).expect("make the mount folder");
        let mut disk = Self {
            image,
            root,
            attached: false,
            scratch,
        };
        let script = format!(
            "create vdisk file=\"{image}\" maximum=64 type=expandable\r\n\
             attach vdisk\r\n\
             create partition primary\r\n\
             format fs=ntfs quick label=cmdr-test\r\n\
             assign mount=\"{root}\"\r\n",
            image = disk.image.display(),
            root = disk.root.display(),
        );
        let output = match disk.diskpart(&script) {
            Ok(output) => output,
            Err(error) if error.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED as i32) => {
                assert!(
                    std::env::var_os("CI").is_none(),
                    "CI's runner attaches a virtual disk, so a skip there hides these cells"
                );
                eprintln!("{SKIP_MARKER}attaching a virtual disk needs an elevated shell");
                return None;
            }
            Err(error) => panic!("couldn't start diskpart: {error}"),
        };
        // Attached is what the drop undoes, and a script that stopped half-way may be there already.
        disk.attached = true;
        assert!(output.status.success(), "diskpart: {}", said(&output));
        Some(disk)
    }

    /// The disk's root folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Drops what Windows keeps of a file in memory, so the next read of it goes to the disk. Every
    /// file a test wrote is in the cache, and a cached page answers long after its disk left.
    ///
    /// Opening a file unbuffered is what does it, as long as nobody else has it open or mapped.
    ///
    /// # Panics
    ///
    /// When the file doesn't open.
    pub fn forget_cached(&self, path: &Path) {
        std::fs::File::open(path)
            .and_then(|_| {
                std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(FILE_FLAG_NO_BUFFERING)
                    .open(path)
            })
            .expect("open the file unbuffered");
    }

    /// Pulls the disk, whatever is open on it.
    ///
    /// # Panics
    ///
    /// When `diskpart` refuses.
    pub fn pull(&mut self) {
        let output = self.detach();
        assert!(output.status.success(), "diskpart: {}", said(&output));
    }

    fn detach(&mut self) -> Output {
        self.attached = false;
        let script = format!("select vdisk file=\"{}\"\r\ndetach vdisk\r\n", self.image.display());
        self.diskpart(&script).expect("run diskpart")
    }

    fn diskpart(&self, script: &str) -> std::io::Result<Output> {
        let file = self.scratch.join("diskpart.txt");
        std::fs::write(&file, script)?;
        Command::new("diskpart").arg("/s").arg(&file).output()
    }
}

impl Drop for DetachableDisk {
    fn drop(&mut self) {
        if self.attached {
            // allowed-discarded-outcome: best effort, on the way out of a test that has its own verdict
            let _ = self.detach();
        }
        // A mount folder is a link: gone first, so the scratch folder's removal can't walk into it.
        // allowed-discarded-outcome: as above
        let _ = std::fs::remove_dir(&self.root);
    }
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
