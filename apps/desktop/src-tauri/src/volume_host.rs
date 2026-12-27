//! The app's one [`VolumeHost`]: what a storage backend asks its questions of.
//!
//! This is the handle everyone calls. Who answers which question, and the launch
//! step that builds the host, is `host_wiring/volumes.rs`, which knows the rest of
//! the app so this module doesn't.
//!
//! ## The host is a value
//!
//! `VolumeHost` is cheaply cloned (eleven `Arc` bumps), and a backend takes one in
//! its constructor and keeps it. The `OnceLock` here is just where the app parks
//! the one it was handed, so a connect path reached from an IPC command can pick it
//! up; ❌ it is NOT how a backend finds its host. A test that wants FAKES builds
//! its own and passes it in, which is why nothing here needs an
//! install-and-restore guard and no test has to be serialized against the rest of
//! the binary.
//!
//! ## In a test binary
//!
//! Nothing installs there, so [`host`] hands out the app's REAL wiring minus the
//! frontend event channel, the runtime, and the state directory
//! (`host_wiring::volumes::without_an_app`).

use std::sync::OnceLock;

use cmdr_fs::volume::host::VolumeHost;

/// The host [`install`] was handed. Backend construction paths reach it through
/// [`host`].
static HOST: OnceLock<VolumeHost> = OnceLock::new();

/// Keeps the host `host_wiring::volumes::install` built, the only caller.
pub(crate) fn install(host: VolumeHost) {
    if HOST.set(host).is_err() {
        log::warn!(target: "volume", "the volume host was already installed; keeping the first one");
    }
}

/// The host to hand a backend being constructed.
///
/// Nothing fails and nothing is an `Option`. In a test binary a backend built here
/// still updates the real panes and reads the real settings, it just has no
/// frontend to tell about a session coming and going. In the app a read before
/// [`install`] is a bug, so it's loud, and that one backend is on its own.
pub fn host() -> VolumeHost {
    HOST.get().cloned().unwrap_or_else(uninstalled)
}

#[cfg(test)]
fn uninstalled() -> VolumeHost {
    crate::host_wiring::volumes::without_an_app()
}

#[cfg(not(test))]
fn uninstalled() -> VolumeHost {
    crate::log_error!(target: "volume", "the volume host was read before it was installed; answering detached");
    VolumeHost::detached()
}

#[cfg(test)]
mod tests {
    use cmdr_fs::testing::test_volume_id;
    use cmdr_fs::volume::host::settings::BackendSettings;

    use super::*;

    /// Nothing installs a host in a test binary, so every backend built there
    /// gets one without a frontend behind it. If this ever panicked or hung,
    /// every backend test in the app would inherit the problem.
    #[test]
    fn an_uninstalled_host_answers_everything_without_a_backend_noticing() {
        // The host's real `credentials()` seam reaches the secret store below.
        let _secrets = crate::test_support::isolate_secrets();
        let host = host();
        host.listings().directory_changed(
            &test_volume_id("test://volume-host/detached"),
            cmdr_fs::app_path::AppPath::from_normalized("/nowhere").expect("canonical"),
            cmdr_fs::volume::DirectoryChange::FullRefresh,
        );
        assert!(
            host.listings()
                .authoritative_listing(
                    &test_volume_id("test://volume-host/detached"),
                    cmdr_fs::app_path::AppPath::from_normalized("/nowhere").expect("canonical"),
                )
                .is_none()
        );
        assert!(
            host.credentials()
                .credentials("volume-host-detached.local", None)
                .is_none()
        );
        assert!(cmdr_fs::volume::host::activity::volume_idle_for(
            host.activity(),
            &test_volume_id("test://volume-host/detached"),
            std::time::Duration::from_millis(1)
        ));
        assert!(host.settings().max_concurrent_operations("ftp") >= 1);
    }

    /// The reason the fallback isn't `VolumeHost::detached()`: an app-side
    /// backend test drives a real volume and then asserts on the real listing
    /// cache. A detached fallback would leave every one of those assertions
    /// looking at a cache nothing ever wrote to.
    ///
    /// Pinned on the one answer the two wirings give differently: the app's table
    /// hands an unregistered namespace its own cautious 2, while the seam's
    /// built-in default is 4.
    #[test]
    fn a_backend_built_without_an_app_still_reaches_the_real_settings_table() {
        assert_eq!(
            host().settings().max_concurrent_operations("a-namespace-nobody-wired"),
            crate::file_system::backend_settings::AppBackendSettings
                .max_concurrent_operations("a-namespace-nobody-wired"),
            "the uninstalled host has to be the app's real wiring, not a no-op stand-in"
        );
        assert_ne!(
            host().settings().max_concurrent_operations("a-namespace-nobody-wired"),
            VolumeHost::detached()
                .settings()
                .max_concurrent_operations("a-namespace-nobody-wired"),
        );
    }
}
