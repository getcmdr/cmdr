//! The Mach queries behind the snapshot.

use futures_util::future::{BoxFuture, FutureExt};

pub(crate) fn snapshot(sizes_per_tag: u32) -> BoxFuture<'static, Result<serde_json::Value, String>> {
    async move {
        let snapshot = crate::system_memory::platform::diagnostics::get_memory_diagnostics(sizes_per_tag).await;
        serde_json::to_value(snapshot).map_err(|e| e.to_string())
    }
    .boxed()
}
