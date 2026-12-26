//! The id a [`ServerTarget`] names, through the same id funnel the servers
//! listing uses (`cmdr_fs::volume::ids`). Behind `saved_server_id`.

use crate::listing::ServerTarget;
use crate::s3_place::s3_place;
use cmdr_fs::volume::VolumeId;
use cmdr_nfs::NfsServer;
use cmdr_webdav::WebdavConnectionParams;

/// The place id `server` names, or `None` for a WebDAV address that isn't an
/// `http`/`https` URL (and an S3 target whose provider makes no endpoint).
pub fn place_id(server: ServerTarget) -> Option<VolumeId> {
    match server {
        ServerTarget::Sftp {
            host, port, username, ..
        } => Some(cmdr_fs::volume::sftp_volume_id(&host, port, &username)),
        ServerTarget::Webdav { url, username, .. } => {
            let params = webdav_params(&url, &username, "/")?;
            Some(cmdr_fs::volume::webdav_volume_id(
                params.host(),
                params.port(),
                &username,
            ))
        }
        ServerTarget::S3 {
            provider,
            access_key_id,
            bucket,
            ..
        } => s3_place(provider, access_key_id, bucket, true).volume_id(),
        ServerTarget::Nfs {
            host,
            port,
            export,
            uid,
            gid,
            ..
        } => {
            let server = NfsServer::new(&host, port);
            Some(cmdr_nfs::NfsConnectionParams::new(server, &export, cmdr_nfs::NfsIdentity::new(uid, gid)).volume_id())
        }
    }
}

/// Connection params for a saved WebDAV entry, or `None` when its address isn't
/// an `http`/`https` URL.
pub fn webdav_params(url: &str, username: &str, remote_root: &str) -> Option<WebdavConnectionParams> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| WebdavConnectionParams::new(parsed, username, remote_root))
}

/// The id a SERVER is listed under: the place id of its root export (`/`), which
/// folds the host and the port exactly the way every place id under it does,
/// whether or not that export is saved. The S3 store's account id, for the same
/// reason.
pub fn nfs_server_id(server: &NfsServer) -> VolumeId {
    cmdr_fs::volume::nfs_volume_id(&server.host, server.identity_port(), "/")
}
