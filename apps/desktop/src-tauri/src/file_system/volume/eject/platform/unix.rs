//! macOS and Linux: the unmount tool is a subprocess (`diskutil`, `umount`), so both read a finished
//! run the same way.

use super::super::EjectError;
use super::super::unmount_tool::ToolOutcome;

/// A share's active root: every mount here has a path of its own, so what serves is what goes.
#[expect(clippy::unused_async, reason = "the Windows arm reads the drive table off-thread")]
pub(crate) async fn share_root_to_unmount(
    _volume_id: &str,
    active: String,
    _shown_root: Option<String>,
) -> Result<String, EjectError> {
    Ok(active)
}

/// Never: the tool names the mount by a path no other share takes over meanwhile.
pub(crate) fn settled_before_the_tool(_volume_id: &str, _mount_path: &str) -> Option<ToolOutcome> {
    None
}

impl ToolOutcome {
    /// How a finished subprocess run of the tool ended.
    pub(super) fn of(output: std::io::Result<std::process::Output>) -> Self {
        match output {
            Err(e) => Self::CouldNotStart { detail: e.to_string() },
            Ok(output) if output.status.success() => Self::Succeeded,
            Ok(output) => Self::Exited {
                code: output.status.code(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            },
        }
    }
}
