//! What `retry_open_with` refuses with.
//!
//! Types and nothing else: test builds on the other OSes compile this file too, for the
//! `bindings.ts` export (`ipc_stand_ins_test.rs`), so it can't name anything only macOS and Windows have.

/// Why `retry_open_with` launched nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RetryOpenWithError {
    /// No launch is parked under that id: it was retried already, or newer refusals
    /// pushed it out.
    Expired,
}
