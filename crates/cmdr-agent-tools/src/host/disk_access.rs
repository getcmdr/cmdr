//! The Full Disk Access facts a read asks of its host before and after it touches a place.
//! macOS's privacy rules (TCC) gate `~/Documents`, `~/Downloads`, a mounted share, and their
//! kin; while the in-app Full Disk Access question is on screen, a stat there stacks a native
//! prompt on top of it. The host knows whether that question is open and whether Cmdr holds the
//! grant; the crate only reads the answers.

use std::path::Path;

/// Where Full Disk Access leaves one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskAccessFact {
    /// Nothing about Full Disk Access stands in the way here: Cmdr holds it, no privacy rule
    /// covers the place, or (after a refusal) the refusal is the folder's own permissions.
    Open,
    /// The Full Disk Access question is on screen and a privacy rule covers this place:
    /// touching it now would raise a native prompt over the question. ❌ Don't touch it.
    Pending,
    /// macOS privacy refused this place: granting Full Disk Access opens it.
    Refused,
}

/// The host's Full Disk Access answers, each a fact. Off macOS there's no such grant, so a
/// host answers [`DiskAccessFact::Open`] and `holds_full_disk_access` true.
pub trait DiskAccess: Send + Sync {
    /// Asked BEFORE anything touches `place` (a native path): [`DiskAccessFact::Pending`]
    /// while the question is on screen and a privacy rule covers it, else
    /// [`DiskAccessFact::Open`]. Touches nothing, so it never raises the prompt it guards.
    fn before_touch(&self, place: &Path) -> DiskAccessFact;

    /// Asked AFTER the OS refused `place`: [`DiskAccessFact::Refused`] when macOS privacy
    /// plausibly refused it (its privacy anchor is shut), else [`DiskAccessFact::Open`], a
    /// refusal no grant would change. May probe the anchor, so it blocks: call it where the
    /// read itself runs.
    fn after_denial(&self, place: &Path) -> DiskAccessFact;

    /// Whether Cmdr holds Full Disk Access right now, so advice to grant it would help only
    /// when this is false. Quiet: it never registers Cmdr in System Settings.
    fn holds_full_disk_access(&self) -> bool;
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::{DiskAccess, DiskAccessFact};
    use crate::Host;
    use crate::test_support::TEST_RESULT_TOKENS;

    /// A host that answers one fact for every place.
    struct Answers(DiskAccessFact);

    impl DiskAccess for Answers {
        fn before_touch(&self, _place: &Path) -> DiskAccessFact {
            self.0
        }
        fn after_denial(&self, _place: &Path) -> DiskAccessFact {
            self.0
        }
        fn holds_full_disk_access(&self) -> bool {
            self.0 == DiskAccessFact::Open
        }
    }

    #[tokio::test]
    async fn a_host_without_the_seam_says_so() {
        let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS).build();
        assert!(host.disk_access().is_none());
    }

    #[tokio::test]
    async fn a_host_hands_on_its_answers_unchanged() {
        for fact in [DiskAccessFact::Open, DiskAccessFact::Pending, DiskAccessFact::Refused] {
            let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
                .disk_access(Arc::new(Answers(fact)))
                .build();
            let seam = host.disk_access().expect("the host supplied it");
            let place = Path::new("/test_dir/a");
            assert_eq!(seam.before_touch(place), fact);
            assert_eq!(seam.after_denial(place), fact);
            assert_eq!(seam.holds_full_disk_access(), fact == DiskAccessFact::Open);
        }
    }
}
