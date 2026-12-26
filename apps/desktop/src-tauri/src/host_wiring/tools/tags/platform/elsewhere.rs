//! No Finder tags here: `tag_items` answers "unavailable".

use std::sync::Arc;

use cmdr_agent_tools::Tags;
use cmdr_operations::{TagRenameConfig, WriteOperationError};
use futures_util::future::{BoxFuture, FutureExt};

use crate::tools::from_app::{TagRenameAsk, TagWriteAsk, TagsWritten};

pub(crate) fn tag_writer() -> Option<Arc<dyn Tags>> {
    None
}

pub(crate) fn write(_ask: TagWriteAsk) -> BoxFuture<'static, TagsWritten> {
    async { TagsWritten::unavailable() }.boxed()
}

pub(crate) fn color_of(_name: &str) -> Option<u8> {
    None
}

pub(crate) fn rename_config(ask: TagRenameAsk) -> BoxFuture<'static, Result<TagRenameConfig, WriteOperationError>> {
    async { Err(ask.unavailable()) }.boxed()
}
