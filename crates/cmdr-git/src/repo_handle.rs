//! An open repo, and the moment it was opened at. A leaf: `repo.rs` opens them, and the guard a
//! read takes (`fault_guard.rs`) asks one how old it is, so neither can be its home.

use std::sync::Arc;

use cmdr_fs::mapped_file_faults;

/// Thread-safe repo handle suitable for short-lived calls.
///
/// A clone shares the one open `gix::ThreadSafeRepository`; per call site we
/// turn it into a `gix::Repository` via `.to_thread_local()`. This matches
/// gix's recommended pattern for repos shared across tasks.
///
/// It knows which mapped-file recovery generation it was opened under, since the
/// zeros a recovery leaves in its mappings stay as long as it does: anything read
/// through it after one is refused (`FaultWatch::over`).
#[derive(Debug, Clone)]
pub struct RepoHandle {
    repo: Arc<gix::ThreadSafeRepository>,
    opened_at_fault_generation: u64,
}

impl RepoHandle {
    /// Wraps `repo`, whose files were all mapped after `opened_at_fault_generation` was read.
    pub(crate) fn new(repo: gix::ThreadSafeRepository, opened_at_fault_generation: u64) -> Self {
        Self {
            repo: Arc::new(repo),
            opened_at_fault_generation,
        }
    }

    /// The recovery generation from before the first of this repo's files was mapped.
    pub(crate) fn opened_at_fault_generation(&self) -> u64 {
        self.opened_at_fault_generation
    }

    /// Whether a recovery since the open may have put zeros in this repo's mappings.
    pub(crate) fn may_hold_zeros(&self) -> bool {
        self.opened_at_fault_generation != mapped_file_faults::generation()
    }

    /// Whether both share one open repository, mappings included.
    #[cfg(test)]
    pub(crate) fn is_same_open_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.repo, &other.repo)
    }
}

impl std::ops::Deref for RepoHandle {
    type Target = gix::ThreadSafeRepository;

    fn deref(&self) -> &Self::Target {
        &self.repo
    }
}
