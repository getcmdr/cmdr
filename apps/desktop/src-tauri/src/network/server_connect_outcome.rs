//! How a connect ended, in the one vocabulary every caller branches on: the
//! frontend's sign-in flow, the servers facade (`commands::servers`), and Ask
//! Cmdr's `connect_volume`. Plus each wiring's own outcome, widened into it.

use crate::network::nfs_volume_wiring::NfsConnection;
use crate::network::s3_volume_wiring::S3Connection;
use crate::network::sftp_volume_wiring::SftpConnection;
use crate::network::webdav_volume_wiring::WebdavConnection;
use cmdr_fs::volume::SignInShape;
pub use cmdr_saved_servers::{SavedPlaceRefusal, ServerConnectOutcome, SftpHostKeyIdentity};

/// The SFTP wiring's outcome, widened into the superset.
pub(crate) fn outcome_from_sftp(connection: SftpConnection) -> ServerConnectOutcome {
    match connection {
        // The rung is dropped here: it is a fact about THIS dial, and the
        // superset's consumers ask `get_sftp_unattended_reconnect` when a banner
        // renders rather than deriving one from a stale rung.
        SftpConnection::Connected { volume_id, .. } => ServerConnectOutcome::Connected {
            volume_id: volume_id.into_unswept(),
        },
        SftpConnection::NeedsHostKeyApproval(prompt) => ServerConnectOutcome::NeedsHostKeyApproval(prompt),
        SftpConnection::HostKeyRevoked { algorithm, fingerprint } => {
            ServerConnectOutcome::HostKeyRevoked(SftpHostKeyIdentity { algorithm, fingerprint })
        }
        SftpConnection::SignInRefused(refusal) => match refusal.shape() {
            // It takes nothing Cmdr speaks, so there is nothing to ask a person for.
            SignInShape::Nothing => ServerConnectOutcome::AuthMethodUnsupported,
            shape => ServerConnectOutcome::NeedsSshSignIn {
                shape,
                reason: refusal.reason,
            },
        },
        SftpConnection::TimedOut => ServerConnectOutcome::TimedOut,
        SftpConnection::Unreachable => ServerConnectOutcome::Unreachable,
        SftpConnection::Cancelled => ServerConnectOutcome::Cancelled,
    }
}

/// The WebDAV wiring's outcome, widened into the superset.
pub(crate) fn outcome_from_webdav(connection: WebdavConnection) -> ServerConnectOutcome {
    match connection {
        WebdavConnection::Connected { volume_id } => ServerConnectOutcome::Connected {
            volume_id: volume_id.into_unswept(),
        },
        WebdavConnection::AuthenticationRejected => ServerConnectOutcome::AuthenticationRejected,
        WebdavConnection::NeedsCredentials => ServerConnectOutcome::NeedsCredentials,
        // ❗ Its own variant, ❌ never folded into `AuthenticationRejected`: an
        // NTLM-only server never judged the password.
        WebdavConnection::AuthMethodUnsupported => ServerConnectOutcome::AuthMethodUnsupported,
        WebdavConnection::NeedsCertificateApproval(prompt) => ServerConnectOutcome::NeedsCertificateApproval(prompt),
        WebdavConnection::CertificateRejected => ServerConnectOutcome::CertificateRejected,
        WebdavConnection::NotAWebdavServer => ServerConnectOutcome::NotAWebdavServer,
        WebdavConnection::TimedOut => ServerConnectOutcome::TimedOut,
        WebdavConnection::Unreachable => ServerConnectOutcome::Unreachable,
        WebdavConnection::Cancelled => ServerConnectOutcome::Cancelled,
    }
}

/// The S3 wiring's outcome, widened into the superset.
pub(crate) fn outcome_from_s3(connection: S3Connection) -> ServerConnectOutcome {
    match connection {
        S3Connection::Connected { volume_id } => ServerConnectOutcome::Connected {
            volume_id: volume_id.into_unswept(),
        },
        // The keys were offered and named wrong: the same "check what you typed"
        // the other protocols' refusals ask for.
        S3Connection::KeysRejected => ServerConnectOutcome::AuthenticationRejected,
        S3Connection::AccessDenied => ServerConnectOutcome::AccessDenied,
        S3Connection::BucketListRefused => ServerConnectOutcome::BucketListRefused,
        S3Connection::BucketNotFound => ServerConnectOutcome::BucketNotFound,
        S3Connection::RegionMismatch { region } => ServerConnectOutcome::RegionMismatch { region },
        S3Connection::ClockSkewed => ServerConnectOutcome::ClockSkewed,
        S3Connection::NeedsCredentials => ServerConnectOutcome::NeedsCredentials,
        S3Connection::CertificateUntrusted => ServerConnectOutcome::CertificateUntrusted,
        S3Connection::CertificateRejected => ServerConnectOutcome::CertificateRejected,
        S3Connection::NotAnS3Endpoint => ServerConnectOutcome::NotAnS3Endpoint,
        S3Connection::InvalidProvider => ServerConnectOutcome::InvalidUrl,
        S3Connection::TimedOut => ServerConnectOutcome::TimedOut,
        S3Connection::Unreachable => ServerConnectOutcome::Unreachable,
        S3Connection::Cancelled => ServerConnectOutcome::Cancelled,
    }
}

/// The NFS wiring's outcome, widened into the superset.
pub(crate) fn outcome_from_nfs(connection: NfsConnection) -> ServerConnectOutcome {
    match connection {
        NfsConnection::Connected { volume_id } => ServerConnectOutcome::Connected {
            volume_id: volume_id.into_unswept(),
        },
        NfsConnection::ExportNotFound => ServerConnectOutcome::ExportNotFound,
        NfsConnection::ExportRefused => ServerConnectOutcome::ExportRefused,
        NfsConnection::ReservedPortRequired => ServerConnectOutcome::ReservedPortRequired,
        NfsConnection::NoNfsV3 => ServerConnectOutcome::NoNfsV3,
        NfsConnection::TimedOut => ServerConnectOutcome::TimedOut,
        NfsConnection::Unreachable => ServerConnectOutcome::Unreachable,
        NfsConnection::Cancelled => ServerConnectOutcome::Cancelled,
    }
}

#[cfg(test)]
#[path = "server_connect_outcome_test.rs"]
mod server_connect_outcome_test;
