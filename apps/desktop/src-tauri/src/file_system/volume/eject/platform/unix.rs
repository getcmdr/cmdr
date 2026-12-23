//! macOS and Linux: the unmount tool is a subprocess (`diskutil`, `umount`), so both read a finished
//! run the same way.

use super::super::unmount_tool::ToolOutcome;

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
