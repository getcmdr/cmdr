//! No Mach queries here, so nothing to say.

use futures_util::future::{BoxFuture, FutureExt};

pub(crate) fn snapshot(_sizes_per_tag: u32) -> BoxFuture<'static, Result<serde_json::Value, String>> {
    async { Err("only macOS measures it".to_string()) }.boxed()
}
