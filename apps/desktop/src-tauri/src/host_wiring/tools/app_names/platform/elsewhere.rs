//! No app names off macOS: a question then shows the raw value alone.

use futures_util::future::{BoxFuture, FutureExt};

pub(crate) fn default_for(_path: String) -> BoxFuture<'static, Option<String>> {
    async { None }.boxed()
}

pub(crate) fn display_name(_choice: &str) -> Option<String> {
    None
}
