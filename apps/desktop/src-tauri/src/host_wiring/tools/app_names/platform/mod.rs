//! Which OS names an app for a person: macOS (`docs/guides/platform-seams.md`).

use futures_util::future::BoxFuture;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "elsewhere.rs")]
#[cfg_attr(target_os = "windows", path = "elsewhere.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(String) -> BoxFuture<'static, Option<String>> = default_for;
    let _: fn(&str) -> Option<String> = display_name;
}

pub(in super::super) use imp::{default_for, display_name};
