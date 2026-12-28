//! Whether a volume's drive keeps streams, where Windows keeps xattrs: NTFS, ReFS, and most shares
//! do, FAT and exFAT don't. Learned once, off to the side, since asking a dead share can take
//! minutes and `Volume::supports_xattrs` and `metadata_caps` answer without touching a path.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// One volume's answer, shared with the thread that learns it.
// DEFAULT-OK: nobody asked yet, which claims nothing about the drive
#[derive(Debug, Clone, Default)]
pub(super) struct DriveStreams {
    keeps: Arc<OnceLock<bool>>,
    asking: Arc<AtomicBool>,
}

impl DriveStreams {
    /// `false` only once the drive said it keeps none.
    pub(super) fn may_be_kept(&self) -> bool {
        self.keeps.get().copied().unwrap_or(true)
    }

    /// Asks the drive holding `root` on the blocking pool, unless it answered or is being asked. A
    /// drive that can't say is asked again next time.
    pub(super) fn learn_in_background(&self, root: impl FnOnce() -> Option<PathBuf>) {
        if self.keeps.get().is_some() || self.asking.swap(true, Ordering::Relaxed) {
            return;
        }
        let Some(root) = root() else {
            self.answer(None);
            return;
        };
        let this = self.clone();
        // Detached: whoever listed the folder has its answer already.
        drop(tokio::task::spawn_blocking(move || {
            this.answer(cmdr_fs::extra_streams::volume_keeps_extra_streams(&root));
        }));
    }

    fn answer(&self, keeps: Option<bool>) {
        if let Some(keeps) = keeps {
            let _ = self.keeps.set(keeps);
        }
        self.asking.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_keeps_streams_until_it_says_otherwise() {
        let drive = DriveStreams::default();
        assert!(drive.may_be_kept());
        drive.answer(None);
        drive.learn_in_background(|| None);
        assert!(
            !drive.asking.load(Ordering::Relaxed),
            "a root with no path is asked again"
        );
        assert!(drive.may_be_kept(), "one that can't say isn't taken to drop them");
        drive.answer(Some(false));
        assert!(!drive.may_be_kept());
    }
}
