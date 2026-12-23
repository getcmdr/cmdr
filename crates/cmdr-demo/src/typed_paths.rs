//! What the typed-path rules (`cmdr_fs::typed_path`, `cmdr_fs::typed_destination`) ask of the demo:
//! the POSIX grammar, the visitor's home, and one volume's answer to a `..`. A leaf, shared by the
//! go-to dialog (`go_to.rs`) and the transfer dialog's destination box (`operations_host/commands/`).

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor};
use cmdr_fs::tilde::expand_tilde_with;
use cmdr_fs::typed_path::TypedPathHost;
use cmdr_fs::volume::{Volume, VolumeError};

/// Text a visitor typed, read over one volume.
pub(crate) struct DemoTypedPaths<V: ?Sized> {
    pub(crate) volume: Arc<V>,
    /// What `~` names.
    pub(crate) home: Option<String>,
}

impl<V: Volume + ?Sized> TypedPathHost for DemoTypedPaths<V> {
    /// The demo's volume is POSIX on every host, the native tests' Windows included.
    fn flavor(&self) -> PathFlavor {
        PathFlavor::Posix
    }

    fn expand_tilde(&self, text: &str) -> String {
        expand_tilde_with(text, self.home.as_deref(), PathFlavor::Posix)
    }

    /// The in-memory volume's own answer: its default, the lexical parent.
    async fn parent_for_dot_dot(&self, path: &AppPath) -> Result<AppPathBuf, VolumeError> {
        self.volume.parent_for_dot_dot(path).await
    }
}
