//! Taking down one GVFS share with `gio mount -u`.
//!
//! ❗ **Its exit status is not enough, in either direction.**
//!
//! - `gio` unmounts a share people are using. GVFS calls a share busy only while a request to the
//!   server is running, so an app with a file open between two writes, or a `cp` between two
//!   blocks, is cut off and `gio` exits 0 (verified on gvfs 1.54.4 with Samba 4.19, a held writer
//!   and a running `cp`, both of which then got `EIO`, 2026-12-23). So Cmdr looks for holders
//!   itself first, and refuses the way `umount` would.
//! - Success counts only once the share's folder is gone.
//!
//! The path goes to `gio`, ❌ never an `smb://` URL: a share mounted as a guest and with an account
//! is two mounts, and only the path names one of them.

use std::time::Duration;

use super::super::super::unmount_tool::{TOOL_TIMEOUT, ToolOutcome};
use super::open_files::{self, ShareUse};
use cmdr_os_shell::subprocess::{SubprocessError, output_within};

/// How often, and how far apart, the folder is looked at after `gio` said the share is unmounted.
/// `gvfsd-fuse` hears of it on its own, so its folder can lag.
const GONE_CHECKS: u32 = 8;
const GONE_CHECK_PAUSE: Duration = Duration::from_millis(250);

/// How long the session bus gets to say which process serves the share. It answers from memory, so
/// a healthy one is only this slow on a machine that hardly moves, and a frozen `gvfsd` can't
/// unmount anything either.
const BUS_LIMIT: Duration = Duration::from_secs(5);

/// Unmounts the share at `share_root`. Blocks, for up to [`TOOL_TIMEOUT`] on a server that doesn't
/// answer (GVFS itself gives up on one after 20 s and unmounts anyway).
///
/// `force` skips the look for holders and tells GVFS to do the same: for a share whose server is
/// gone, where nobody holding it can save anything.
pub(super) fn unmount(share_root: &str, force: bool) -> ToolOutcome {
    let outcome = unmount_with(
        force,
        || open_files::share_use(crate::volumes::os_mount_path(share_root), BUS_LIMIT),
        || run_gio(share_root, force),
        || crate::volumes::gvfs_shares::is_mounted(share_root),
        std::thread::sleep,
    );
    if outcome == ToolOutcome::Succeeded {
        crate::volumes::gvfs_shares::note_unmounted(share_root);
    }
    outcome
}

/// [`unmount`] with everything it asks the OS as a parameter.
fn unmount_with(
    force: bool,
    who_uses_it: impl FnOnce() -> Option<ShareUse>,
    gio: impl FnOnce() -> ToolOutcome,
    is_mounted: impl Fn() -> Option<bool>,
    pause: impl Fn(Duration),
) -> ToolOutcome {
    if !force
        && let Some(found) = who_uses_it()
        && found.is_in_use()
    {
        // Names nobody here: the scan after the last attempt does (`name_the_holders`).
        return ToolOutcome::Exited {
            code: Some(libc::EBUSY),
            stderr: format!("not asked, since it's in use: {found:?}"),
        };
    }
    let outcome = gio();
    if outcome != ToolOutcome::Succeeded {
        return outcome;
    }
    for check in 0..GONE_CHECKS {
        if check > 0 {
            pause(GONE_CHECK_PAUSE);
        }
        // A folder nobody can read leaves `gio`'s word, which is `gvfsd`'s own.
        if is_mounted() != Some(true) {
            return ToolOutcome::Succeeded;
        }
    }
    ToolOutcome::Exited {
        code: Some(0),
        stderr: "gio said it's unmounted, but GVFS still lists it".to_string(),
    }
}

/// Runs `gio mount -u`, killing it at the limit. ❗ That doesn't cancel the unmount, which
/// `gvfsd` carries on with; it only stops a frozen `gvfsd` from keeping a thread and a process of
/// ours for good.
fn run_gio(share_root: &str, force: bool) -> ToolOutcome {
    let mut command = tokio::process::Command::new("gio");
    // English in the log, whatever the desktop speaks.
    command.env("LC_ALL", "C").args(["mount", "-u"]);
    if force {
        command.arg("-f");
    }
    // No stdin, so it can't wait for an answer to a question.
    command.arg(share_root).stdin(std::process::Stdio::null());
    let run = output_within("gio mount -u", TOOL_TIMEOUT, &mut command);
    match tauri::async_runtime::block_on(run) {
        Ok(output) => ToolOutcome::of(Ok(output)),
        Err(SubprocessError::Spawn(e)) => ToolOutcome::of(Err(e)),
        Err(SubprocessError::TimedOut { .. }) => ToolOutcome::TimedOut,
    }
}

#[cfg(test)]
#[path = "gvfs_unmount_test.rs"]
mod tests;
