// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]
// `clippy.toml` refuses an ambient spawn and a direct clock read in a handler; a
// test drives the handlers from a runtime of its own, as a host does.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests drive the handlers from their own runtime, as a host would"
    )
)]

//! Path-addressed agent tools: explicit places in, typed results out, no pane. The
//! handlers and their JSON schemas live here, Tauri-free, so the desktop app and a
//! core-only binary host the same tools. A host hands each call a [`Host`] (the
//! values and seams the app answers) and a [`CallCtx`] (who asked, and how to stop);
//! the table entry, the admission rule, the path door, and the human gate stay the
//! host's. Why it's shaped this way: `DETAILS.md`.

mod budget;
mod content_log;
mod ctx;
pub mod granted;
mod host;
mod index_status;
pub mod jobs;
mod json;
mod params;
mod path_fields;
pub mod place;
pub mod read;
pub mod schemas;
mod shown;
mod tool;
pub mod write;
/// This machine's calendar: every date a person or the model reads is on it.
pub mod zone;

pub use budget::{
    CHARS_PER_TOKEN_ESTIMATE, FittedItems, estimate_serialized_tokens, estimate_tokens_str, fit_to_result_budget,
};
pub use content_log::{ContentTool, ProtectedContent};
pub use ctx::{CallCtx, Caution, Consent, ToolAnswer, ToolFailure, WalkedPlaces, WriteIntent};
pub use host::{
    About, AboutLookup, ContentGate, DiskAccess, DiskAccessFact, GrantedGround, Host, HostBuilder, IndexReads,
    IndexVolumeFact, LiveListing, LiveSearch, LiveSearchError, OperationCredit, OperationLogReads, PlaceIdentity,
    SettledEnding, SettledOp, SettledOps, SkipList, Space, TagAction, TagChange, TagColor, TagSkip, TagSkipReason,
    Tags, TagsWritten, VolumeFactsSource, WriteTargetRefusal, leave_out_hook,
};
pub use index_status::{freshness_token, status_token};
pub use json::refusal_tokens;
pub use params::string_list_param;
pub use path_fields::{PathField, PathUse, path_fields};
pub use shown::{holds_escape, is_false, shown, shown_location, shown_opt};

#[cfg(test)]
mod test_support;
