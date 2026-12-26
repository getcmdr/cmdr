//! The app's one [`FromApp`]: what the network is handed at every call from the app.
//!
//! This is the handle everyone above `network` reads. Who answers, and the launch step that
//! builds it, is `host_wiring/network.rs`, which knows the rest of the app so this module
//! doesn't. ❌ `network` itself never reads it: what it needs arrives as an argument.

use std::sync::OnceLock;

use cmdr_network::from_app::FromApp;

/// What [`install`] was handed.
static NETWORK: OnceLock<FromApp> = OnceLock::new();

/// Keeps what `host_wiring::network::install` built, the only caller.
pub(crate) fn install(from_app: FromApp) {
    if NETWORK.set(from_app).is_err() {
        log::warn!(target: "volume", "the network was already wired; keeping the first answers");
    }
}

/// What the app hands the network. In a test binary, where nothing installs, the app's real
/// answers minus the window. In the app a read before [`install`] is a bug, and it ends the
/// app: `lib.rs` wires this right after the volume host, before anything can connect.
pub(crate) fn network() -> &'static FromApp {
    NETWORK.get_or_init(uninstalled)
}

#[cfg(test)]
fn uninstalled() -> FromApp {
    crate::host_wiring::network::without_an_app()
}

#[cfg(not(test))]
fn uninstalled() -> FromApp {
    panic!("the network was used before `lib.rs` wired it")
}

#[cfg(test)]
mod tests {
    use crate::test_support::place_in_lib_rs;

    /// A read before the wiring ends the app, so it comes ahead of everything that connects,
    /// probes, or pushes a setting or a policy into a session.
    #[test]
    fn the_app_wires_the_network_before_anything_can_use_it() {
        let wired = place_in_lib_rs("host_wiring::network::install(");
        assert!(place_in_lib_rs("host_wiring::volumes::install(") < wired);
        for user in [
            "host_wiring::tools::connect(",
            "host_wiring::agent::connect(",
            "host_wiring::operations::install(",
            "managed_policy::init(",
            "file_system::init_volume_manager(",
            "cmdr_network::share_list_volume::register(",
        ] {
            assert!(
                wired < place_in_lib_rs(user),
                "`{user}` comes before the network is wired"
            );
        }
    }
}
