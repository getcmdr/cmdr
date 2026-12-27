//! The app, as this crate's own tests have it: a registry, listings, and a history of their own.

use std::sync::{Arc, LazyLock, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::Volume;
use cmdr_listing::Listings;
use cmdr_operation_log::OperationLog;
use cmdr_volumes::VolumeManager;

use crate::from_app::{FromApp, Icons, SentPaths, from_app};

static VOLUMES: LazyLock<VolumeManager> = LazyLock::new(cmdr_volumes::testing::test_registry);
static LISTINGS: LazyLock<Listings> = LazyLock::new(Listings::detached);
static OPERATION_LOG: LazyLock<OperationLog> = LazyLock::new(OperationLog::detached);

/// What [`from_app`] answers in a test. ❌ No data folder, so a test never reads or writes the
/// person's own known tags.
pub(crate) fn app() -> FromApp {
    FromApp {
        volumes: || &VOLUMES,
        listings: || &LISTINGS,
        operation_log: || &OPERATION_LOG,
        runtime,
        data_dir: || None,
        offers_open_rules: || crate::open_rules::platform::OFFERED,
        is_fda_pending: || false,
        locale: || "en".to_string(),
        sent_paths: SentPaths {
            native: |text| cmdr_fs::app_path::app_text::parse(text).ok()?.to_native().ok(),
            app_path: |text| cmdr_fs::app_path::app_text::parse(text).ok(),
        },
        icons: Icons {
            data_url: |_, _, _| None,
            of_programs: |programs| vec![None; programs.len()],
            at_location: |_, _, _| None,
        },
        tags_toggled: |_| {},
        tags_may_have_changed: |paths| RETAGGED.lock_ignore_poison().extend(paths),
    }
}

/// Every path [`FromApp::tags_may_have_changed`] was told of, by any test of this binary: a test
/// asks about paths of its own.
pub(crate) static RETAGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A runtime of its own, so work a test starts from a plain thread goes on.
fn runtime() -> tokio::runtime::Handle {
    static RUNTIME: LazyLock<tokio::runtime::Runtime> =
        LazyLock::new(|| tokio::runtime::Runtime::new().expect("a runtime"));
    RUNTIME.handle().clone()
}

/// Registers `volume` under `id`, which a test picks for itself alone.
pub(crate) fn register(id: &str, volume: Arc<dyn Volume>) {
    (from_app().volumes)().register(&test_volume_id(id), volume);
}
