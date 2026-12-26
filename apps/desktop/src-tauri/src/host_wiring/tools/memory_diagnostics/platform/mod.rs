//! Which OS measures it: macOS (`docs/guides/platform-seams.md`).

use futures_util::future::BoxFuture;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "elsewhere.rs")]
#[cfg_attr(target_os = "windows", path = "elsewhere.rs")]
mod imp;

/// Every arm answers with this signature (`docs/guides/platform-seams.md` § The shape).
fn _signature() {
    let _: fn(u32) -> BoxFuture<'static, Result<serde_json::Value, String>> = snapshot;
}

pub(in super::super) use imp::snapshot;
