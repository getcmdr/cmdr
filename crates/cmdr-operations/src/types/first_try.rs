//! What a try at a job brought, as the app holds it for the next one and the start takes it.
//! `../first_try.rs` says what it's for, makes it, and decides whether it still counts.

use std::sync::{Arc, Weak};

use cmdr_fs::volume::{Volume, VolumeId};

use super::LandedBefore;

/// What one try brought, and between which places. Opaque to the app, which keeps it as long as it knows
/// that the next start is the same job.
#[derive(Clone)]
pub struct FirstTry(pub(crate) Arc<Tried>);

pub(crate) struct Tried {
    pub(crate) ends: Ends,
    pub(crate) served: Served,
    pub(crate) landed: LandedBefore,
}

/// Between which places a job runs, as its start names them once each path is at its share's root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ends {
    pub(crate) source: VolumeId,
    pub(crate) destination: VolumeId,
    /// The folder it lands in. ❗ By its text: another spelling is another folder until somebody proves
    /// otherwise, and then the person is asked.
    pub(crate) folder: String,
}

/// The two volumes that served a job. ❗ A drive that was pulled out and came back has a new one under the
/// same id, and may have lost what it had only in its cache.
// DEFAULT-OK: nobody served it, which is no volume of now either.
#[derive(Clone, Default)]
pub(crate) struct Served(pub(crate) Option<(Weak<dyn Volume>, Weak<dyn Volume>)>);

/// The very same record, ❌ not an equal one.
impl PartialEq for FirstTry {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for FirstTry {}

impl std::fmt::Debug for FirstTry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FirstTry").finish_non_exhaustive()
    }
}
