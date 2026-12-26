//! The app's answer to the agent tools' `DiskAccess` seam: the Full Disk Access gate
//! (`fda_gate`), macOS's privacy anchors (`cmdr_fs::tcc_paths`), and the OS's quiet grant check
//! (`permissions`), the same three sources `list_dir`'s live gate and search's refusal note read.

use std::path::Path;

use cmdr_agent_tools::{DiskAccess, DiskAccessFact};

/// The app's Full Disk Access facts. Its sources are plain functions, injected so a cell needs
/// no guarded folder and no grant.
pub(super) struct AppDiskAccess {
    /// The Full Disk Access question is on screen.
    fda_pending: fn() -> bool,
    /// A macOS privacy rule covers this place (no I/O).
    is_protected: fn(&Path) -> bool,
    /// A permission denial here plausibly came from macOS privacy (probes the anchor).
    denial_is_privacy: fn(&Path) -> bool,
    /// Cmdr holds Full Disk Access, asked quietly.
    holds: fn() -> bool,
}

impl AppDiskAccess {
    /// The app's rules as they stand at each call.
    pub(super) fn now() -> Self {
        Self {
            fda_pending: crate::fda_gate::is_fda_pending_runtime,
            is_protected: cmdr_fs::tcc_paths::is_potentially_tcc_restricted,
            denial_is_privacy: cmdr_fs::tcc_paths::tcc_denial_is_plausible,
            holds: || crate::permissions::full_disk_access_quiet().unwrap_or(false),
        }
    }
}

impl DiskAccess for AppDiskAccess {
    fn before_touch(&self, place: &Path) -> DiskAccessFact {
        if (self.fda_pending)() && (self.is_protected)(place) {
            DiskAccessFact::Pending
        } else {
            DiskAccessFact::Open
        }
    }

    fn after_denial(&self, place: &Path) -> DiskAccessFact {
        if (self.denial_is_privacy)(place) {
            DiskAccessFact::Refused
        } else {
            DiskAccessFact::Open
        }
    }

    fn holds_full_disk_access(&self) -> bool {
        (self.holds)()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yes() -> bool {
        true
    }
    fn no() -> bool {
        false
    }
    fn every_place(_: &Path) -> bool {
        true
    }
    fn no_place(_: &Path) -> bool {
        false
    }

    const PLACE: &str = "/test_dir/Documents/a";

    fn access(fda_pending: fn() -> bool, protected: fn(&Path) -> bool, holds: fn() -> bool) -> AppDiskAccess {
        AppDiskAccess {
            fda_pending,
            is_protected: protected,
            denial_is_privacy: protected,
            holds,
        }
    }

    /// The question is on screen and a privacy rule covers the place: don't touch it.
    #[test]
    fn a_guarded_place_waits_while_the_question_is_open() {
        let pending = access(yes, every_place, no);
        assert_eq!(pending.before_touch(Path::new(PLACE)), DiskAccessFact::Pending);
        assert!(!pending.holds_full_disk_access());
        // An unguarded place is open even while the question is.
        assert_eq!(
            access(yes, no_place, no).before_touch(Path::new(PLACE)),
            DiskAccessFact::Open
        );
    }

    /// Granted (the question answered, the grant held): every place is open to touch, and a
    /// refusal is the folder's own.
    #[test]
    fn with_the_grant_held_every_place_is_open() {
        let granted = access(no, no_place, yes);
        assert_eq!(granted.before_touch(Path::new(PLACE)), DiskAccessFact::Open);
        assert_eq!(granted.after_denial(Path::new(PLACE)), DiskAccessFact::Open);
        assert!(granted.holds_full_disk_access());
    }

    /// A refusal under a shut privacy anchor is macOS's, which the grant would open; the
    /// question being answered doesn't make the place pending.
    #[test]
    fn a_refusal_under_a_shut_anchor_is_privacys() {
        let refused = access(no, every_place, no);
        assert_eq!(refused.before_touch(Path::new(PLACE)), DiskAccessFact::Open);
        assert_eq!(refused.after_denial(Path::new(PLACE)), DiskAccessFact::Refused);
        assert!(!refused.holds_full_disk_access());
    }

    /// The live answer reads the app's real sources and never panics on an ordinary place.
    #[test]
    fn the_apps_answer_reads_its_sources() {
        let now = AppDiskAccess::now();
        let dir = crate::test_support::TestDir::new("disk-access-now");
        assert_eq!(
            now.before_touch(&dir),
            DiskAccessFact::Open,
            "a test folder is no privacy place"
        );
    }
}
