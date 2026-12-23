//! A volume with no client behind it, for the cells that exercise the path
//! translation and the state machine without a server.

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::remote_paths::RemoteRoot;
use url::Url;

use super::new_file::OverwriteGuards;
use super::unknown_length::UnknownLengths;
use super::{WebdavVolume, WebdavVolumeInner};
use crate::params::WebdavConnectionParams;
use cmdr_fs::volume::http_session::HttpSession;

/// `text` as the app path it already is, for a cell that builds one with `format!`
/// (`app_path!` takes literals only). Panics on text that isn't canonical, so a cell can't
/// silently address a different path.
pub(super) fn typed(text: &str) -> &AppPath {
    AppPath::from_normalized(text).unwrap_or_else(|why| panic!("{text:?} is no canonical app path: {why}"))
}

pub(super) fn make_test_volume(root: &str) -> WebdavVolume {
    make_test_volume_with(root, VolumeHost::detached())
}

pub(super) fn make_test_volume_with(root: &str, host: VolumeHost) -> WebdavVolume {
    let params = WebdavConnectionParams::new(
        Url::parse("http://127.0.0.1:1/dav/").expect("a valid test URL"),
        "test_user_1",
        root,
    );
    WebdavVolume {
        name: "test".to_string(),
        root: RemoteRoot::new(
            cmdr_fs::volume::webdav_app_root(params.host(), params.port(), &params.username),
            &params.remote_root,
        ),
        inner: Arc::new_cyclic(|me| WebdavVolumeInner {
            session: HttpSession::new(me, &test_volume_id("webdav-test"), &host, None, true),
            volume_id: test_volume_id("webdav-test"),
            params: std::sync::RwLock::new(params),
            keeps_dates: AtomicBool::new(false),
            last_sign_in: crate::transport::LastSignIn::default(),
            unknown_lengths: UnknownLengths::new(),
            overwrite_guards: OverwriteGuards::default(),
            upload_chunk: AtomicU64::new(crate::chunking::CHUNK_SIZE),
            upload_chunk_limit: AtomicU32::new(crate::chunking::MAX_CHUNKS),
            upload_read_ahead: AtomicU64::new(super::read_ahead::READ_AHEAD),
            host,
        }),
    }
}
