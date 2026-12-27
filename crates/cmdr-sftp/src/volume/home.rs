//! Where the account's home folder is: what a server with no start folder opens at,
//! the way `ssh` and `sftp` do.
//!
//! The server is ASKED (the realpath of `.`), ❌ never guessed from the account's
//! name. ❗ It's a courtesy to the connect: every way it can go wrong answers "no
//! home", so it neither fails a connect nor holds one up past [`HOME_BUDGET`].

use std::path::Path;
use std::time::Duration;

use cmdr_fs::volume::VolumeError;
use tokio_util::sync::CancellationToken;

use crate::errors::{SftpConnectError, map_sftp_error};
use crate::transport::SshConnection;

/// How long a connect waits for the home folder: two round trips on a server that
/// answers, and no longer than this on one that doesn't.
const HOME_BUDGET: Duration = Duration::from_secs(1);

/// What asking for the home folder came to.
pub(super) enum HomeAnswer {
    /// The server's absolute path of an existing folder.
    At(String),
    /// Refused, missing, not a folder, not a path Cmdr can spell, or too slow.
    Unsaid,
    /// Asking cost the session: the server hung up, or (on Windows) the home's name isn't
    /// UTF-8, which ends the client's read task (`DETAILS.md` § "Crate hazards", 4).
    SessionLost,
}

/// Asks the server on `connection` for the account's home folder.
///
/// Giving up drops the question mid-request, which `openssh-sftp-client` documents as
/// safe (0.15.12): the late answer is read and thrown away.
pub(super) async fn ask_home(
    connection: &SshConnection,
    cancel: &CancellationToken,
) -> Result<HomeAnswer, SftpConnectError> {
    let answer = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(SftpConnectError::Cancelled),
        answer = tokio::time::timeout(HOME_BUDGET, home_of(connection)) => answer,
    };
    Ok(match answer {
        Ok(Ok(Some(home))) => HomeAnswer::At(home),
        Ok(Err(VolumeError::DeviceDisconnected(_))) => HomeAnswer::SessionLost,
        Ok(Ok(None) | Err(_)) => HomeAnswer::Unsaid,
        Err(_elapsed) => {
            log::info!(target: "volume", "an sftp server took too long to say where the home folder is");
            HomeAnswer::Unsaid
        }
    })
}

async fn home_of(connection: &SshConnection) -> Result<Option<String>, VolumeError> {
    let mut fs = connection.sftp().fs();
    let home = fs.canonicalize(".").await.map_err(|e| map_sftp_error(&e, "."))?;
    let Some(home) = home.to_str().filter(|home| home.starts_with('/')) else {
        return Ok(None);
    };
    // OpenSSH answers `/` for an account whose home is missing, others name the folder
    // that isn't there.
    let meta = fs
        .metadata(Path::new(home))
        .await
        .map_err(|e| map_sftp_error(&e, home))?;
    Ok(meta
        .file_type()
        .is_some_and(|kind| kind.is_dir())
        .then(|| home.to_string()))
}

#[cfg(test)]
#[path = "home_test.rs"]
mod home_test;
