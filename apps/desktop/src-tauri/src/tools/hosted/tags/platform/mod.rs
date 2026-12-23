//! Which OS writes Finder tags: macOS. The others answer none (`docs/guides/platform-seams.md`).

use std::sync::Arc;

use cmdr_agent_tools::Tags;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn() -> Option<Arc<dyn Tags>> = tag_writer;
}

/// This OS's Finder tag writer, or `None` where there are no Finder tags.
pub(in super::super) use imp::tag_writer;
