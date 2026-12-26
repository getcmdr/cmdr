//! Which OS writes Finder tags: macOS. The others answer none (`docs/guides/platform-seams.md`).

use std::sync::Arc;

use cmdr_agent_tools::Tags;
use cmdr_operations::{TagRenameConfig, WriteOperationError};
use futures_util::future::BoxFuture;

use crate::tools::from_app::{TagRenameAsk, TagWriteAsk, TagsWritten};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "elsewhere.rs")]
#[cfg_attr(target_os = "windows", path = "elsewhere.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn() -> Option<Arc<dyn Tags>> = tag_writer;
    let _: fn(TagWriteAsk) -> BoxFuture<'static, TagsWritten> = write;
    let _: fn(&str) -> Option<u8> = color_of;
    let _: fn(TagRenameAsk) -> BoxFuture<'static, Result<TagRenameConfig, WriteOperationError>> = rename_config;
}

pub(in super::super) use imp::{color_of, rename_config, tag_writer, write};
