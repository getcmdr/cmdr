// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! Who may do what in Cmdr, as pure data and pure rules: an agent's identity, what a grant says, the scope
//! that grant resolves to, the pending-request state machine, and the store's seam.
//!
//! No `tauri`, no I/O, no clock of its own: the app hands it facts (the mounted volumes, the lent folders'
//! physical paths, "now") and gets answers back. Read `CLAUDE.md` before changing a rule here.

mod defaults;
#[cfg(test)]
mod fixtures;
mod grant;
mod identity;
mod limits;
mod path;
mod places;
mod requests;
mod scope;
mod store;
mod time;

pub use defaults::defaults;
pub use grant::{
    AgentRecord, Grant, GrantSet, GrantSetError, InsertRefused, MAX_ALLOWED, MAX_DENIALS, MAX_WEAK_DENIALS,
    STORE_VERSION, Standing, Until,
};
pub use identity::{
    AgentId, AgentIdParseError, AgentKey, AgentLabel, AgentRef, ClientName, IdentityClass, IdentityLevel, KeyBy,
    NameSource, SignerFact,
};
pub use limits::GrantLimits;
pub use path::{PathRefused, PhysicalPath};
pub use places::{
    Allowance, BroadPlaces, GrantPlaces, HomeRow, LentClass, LentFolder, LentPlace, PickedFolder, RowToken,
};
pub use requests::{
    AUTO_OPEN_GAP, AUTO_OPEN_PER_HOUR, AnnounceRefused, Answer, AnswerRefused, CLASS_PENDING_CAP, DISCONNECT_GRACE,
    PendingRequest, RaiseOutcome, RaiseRefused, RequestId, Requests, WEAK_PAUSE,
};
pub use scope::{
    BootVolume, Containment, HostFactsRefused, HostPlaces, LentAnchors, MountedClass, MountedVolume, NeverGrantable,
    NeverKind, PlaceFacts, ResolvedScope, lands_within_lent,
};
pub use store::{GrantStore, MemoryStore, StoreFault, StorePromise};
pub use time::UnixMillis;
