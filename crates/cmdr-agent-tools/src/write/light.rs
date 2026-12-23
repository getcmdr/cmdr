//! The plan of a write that needs nobody's yes by itself (a create, a tag), for a host that has to
//! judge it first.
//!
//! These tools plan and start in one call, so a caller nobody limits never needs this. A caller
//! working under a grant does: the host reads where the write lands and whether undo can reverse it,
//! and only then says whether it runs or a person is asked.

use serde_json::Value;

use super::{create, tag};
use crate::ctx::{ToolFailure, WriteIntent};
use crate::host::Host;

/// A write tool with no `ask` plan of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightWrite {
    /// `create_folder`.
    CreateFolder,
    /// `create_file`.
    CreateFile,
    /// `tag_items`.
    Tag,
}

/// Plans `write` from a call's params, reading only: the intent the call would run from. `Ok(None)`
/// is a place that couldn't be found, which the call itself answers.
///
/// # Errors
///
/// What the call itself would refuse (a protected place, a parameter that isn't one).
pub async fn plan_light_write(
    host: &Host,
    write: LightWrite,
    params: &Value,
) -> Result<Option<WriteIntent>, ToolFailure> {
    match write {
        LightWrite::CreateFolder => create::plan_create(host, params, false).await,
        LightWrite::CreateFile => create::plan_create(host, params, true).await,
        LightWrite::Tag => tag::plan_tag(host, params).await,
    }
}
