//! What this crate's own cells stand on. The tools hear of an app that holds what a cell registered here and nothing
//! else: no saved server, no index on disk, no route over a volume. A cell that needs more than that needs the running
//! app, and lives there (`apps/desktop/src-tauri/src/tool_cells/`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use cmdr_agent_memory::MemoryStore;
use cmdr_collation::NameCollator;
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathKind};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::platform_capabilities::PlatformCapabilities;
use cmdr_fs::typed_path_host::{AppHost, RESOLVE_DEADLINE};
use cmdr_fs::volume::{ResolvedVolume, Volume, VolumeId, root_volume_id};
use cmdr_operations::Operations;
use cmdr_operations::host::NameOrder;
use cmdr_operations::testing::TestOperations;
use futures_util::future::FutureExt;

pub(crate) use cmdr_fs::testing::{AppTestDir, SlowVolume, TestDir, wait_until_async};

use crate::from_app::{Engines, FromApp, Previews, Volumes, Window, nothing};

/// The app path of a fixture the test made through `std::fs`.
#[track_caller]
pub(crate) fn native_app_path(path: impl AsRef<Path>) -> AppPathBuf {
    AppPathBuf::from_native(path.as_ref()).expect("a fixture path is Unicode")
}

/// Which OS the cells run on, read as a value.
const ON_A_MAC: bool = matches!(std::env::consts::OS.as_bytes(), b"macos");

static VOLUMES: Mutex<BTreeMap<VolumeId, Arc<dyn Volume>>> = Mutex::new(BTreeMap::new());

/// Registers `volume` for this test process.
pub(crate) fn register(volume_id: &VolumeId, volume: Arc<dyn Volume>) {
    VOLUMES.lock_ignore_poison().insert(volume_id.clone(), volume);
}

fn volume(volume_id: &VolumeId) -> Option<Arc<dyn Volume>> {
    VOLUMES.lock_ignore_poison().get(volume_id).cloned()
}

/// The registered volume whose root holds `path`, the longest root winning, else the boot disk for a local path.
fn volume_holding(path: &AppPath) -> Option<Arc<dyn Volume>> {
    let held = VOLUMES
        .lock_ignore_poison()
        .values()
        .filter(|volume| path.is_on_volume(volume.root()))
        .max_by_key(|volume| volume.root().wire().len())
        .cloned();
    held.or_else(|| {
        (path.kind() != PathKind::Scheme)
            .then(|| volume(&root_volume_id()))
            .flatten()
    })
}

/// This process's data folder: the one a test named, else a scratch one.
fn data_dir() -> PathBuf {
    static SCRATCH: LazyLock<PathBuf> =
        // allowed-fixed-temp-dir: one unique name per process, made only when a cell that names no folder writes there
        LazyLock::new(|| std::env::temp_dir().join(cmdr_fs::testing::unique_test_id("cmdr-tools-data")));
    std::env::var_os("CMDR_DATA_DIR").map_or_else(|| SCRATCH.clone(), PathBuf::from)
}

struct Names(Arc<NameCollator>);

impl NameOrder for Names {
    fn collator(&self) -> Arc<NameCollator> {
        Arc::clone(&self.0)
    }
}

fn engine() -> &'static Operations {
    static ENGINE: OnceLock<TestOperations> = OnceLock::new();
    ENGINE.get_or_init(TestOperations::new)
}

/// What the tools hear of in a cell here.
pub(crate) fn app() -> FromApp {
    let base = nothing();
    FromApp {
        data_dir: Box::new(|| {
            let dir = data_dir();
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            Ok(dir)
        }),
        data_dir_place: || Some(data_dir()),
        engines: Engines {
            operations: || Some(engine()),
            name_order: || Some(Arc::new(Names((nothing().engines.listings)().collator()))),
            ..base.engines
        },
        volumes: Volumes {
            get: volume,
            holding: |path| {
                let path = AppPathBuf::from_wire(path).ok()?;
                let volumes = VOLUMES.lock_ignore_poison();
                let held = volumes.iter().filter(|(_, volume)| path.is_on_volume(volume.root()));
                held.max_by_key(|(_, volume)| volume.root().wire().len())
                    .map(|(id, _)| id.clone())
            },
            resolve: |volume_id, path| async move { plain(volume_id, path) }.boxed(),
            resolve_to_list: |volume_id, path| async move { plain(volume_id, path) }.boxed(),
            // The lexical half of the app's rule (`crates/cmdr-volumes/src/registry/routing.rs`).
            routes_over_its_parent: |path| {
                cmdr_fs::archive_format::sfx_boundary_candidate_at(path).is_some_and(|(_, inner)| !inner.is_empty())
                    || cmdr_git::portal_route(path).is_some()
            },
            in_git_portal: |path| cmdr_git::portal_route(path).is_some(),
            sent_path: |text| AppPathBuf::from_wire(text).ok(),
            typed_paths: || AppHost::over(volume_holding, RESOLVE_DEADLINE),
            ..base.volumes
        },
        // Every fixture is a file the OS opens where it is.
        previews: Previews {
            pull: |_, _, _| Ok(None),
            pull_routed: |_, _, _| Ok(None),
            ..base.previews
        },
        window: Window {
            is_gone: || false,
            ..base.window
        },
        // The tools this OS has.
        capabilities: || PlatformCapabilities {
            color_tags: ON_A_MAC,
            memory_diagnostics: ON_A_MAC,
            cpu_diagnostics: ON_A_MAC,
            ..PlatformCapabilities::default()
        },
        memory: Box::new(|| Some(MemoryStore::new(cmdr_agent_memory::memory_root(&data_dir())))),
        ..base
    }
}

/// The volume itself, no route over it.
fn plain(volume_id: &VolumeId, path: &AppPath) -> ResolvedVolume {
    ResolvedVolume {
        volume: volume(volume_id),
        path: path.to_owned(),
        routed: None,
        unconfirmed: None,
    }
}

/// A record a test caught.
pub(crate) struct CapturedLog {
    pub(crate) level: log::Level,
    pub(crate) target: String,
}

/// Runs `f` and returns what it returned plus every record THIS thread wrote meanwhile.
pub(crate) fn capture_logs<R>(f: impl FnOnce() -> R) -> (R, Vec<CapturedLog>) {
    use std::cell::RefCell;

    thread_local! {
        static CAPTURED: RefCell<Vec<CapturedLog>> = const { RefCell::new(Vec::new()) };
    }
    struct ThreadCapture;
    impl log::Log for ThreadCapture {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            let caught = CapturedLog {
                level: record.level(),
                target: record.target().to_string(),
            };
            CAPTURED.with(|captured| captured.borrow_mut().push(caught));
        }
        fn flush(&self) {}
    }
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    assert!(
        *INSTALLED.get_or_init(|| {
            log::set_max_level(log::LevelFilter::Trace);
            log::set_logger(&ThreadCapture).is_ok()
        }),
        "another logger owns this test process"
    );
    CAPTURED.with(|captured| captured.borrow_mut().clear());
    let result = f();
    (
        result,
        CAPTURED.with(|captured| std::mem::take(&mut *captured.borrow_mut())),
    )
}

/// A share's identity from the fields the app stores (`location/share_identity.rs` there).
pub(crate) mod share_identity {
    use cmdr_agent_tools::place::{ServerGuidFact, ShareIdentity};

    /// How the server's GUID was learned.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum GuidProof {
        Authenticated,
        Unauthenticated,
    }

    /// Samba copies its NetBIOS name into the GUID, NUL-padded, so one that ends in a zero byte proves a name alone.
    pub(crate) fn from_stored(
        server_guid: Option<(&str, GuidProof)>,
        share_name: &str,
        username: Option<&str>,
    ) -> ShareIdentity {
        let guid = server_guid.map(|(text, proof)| ServerGuidFact {
            canonical: text.to_ascii_lowercase(),
            minted: !text.ends_with("00"),
            signed_in: proof == GuidProof::Authenticated,
        });
        let account = username
            .filter(|name| !name.eq_ignore_ascii_case("guest"))
            .map(str::to_lowercase);
        ShareIdentity::new(guid, share_name, account)
    }
}
