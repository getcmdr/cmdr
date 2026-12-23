//! A `cmdr-agent-tools` [`Host`] over fixtures, for the app's integration cells that drive a
//! crate handler with facts and volumes of their own: facts that stand in for a NAS, a scratch
//! folder standing in for its mount, a registry that flags routing, a privacy rule that guards a
//! folder, and an index that holds nothing (or the app's real one).

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_agent_tools::place::VolumeFacts;
use cmdr_agent_tools::{
    CallCtx, DiskAccess, DiskAccessFact, Host, IndexReads, IndexVolumeFact, LiveListing, VolumeFactsSource,
};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{ResolvedVolume, RoutedKind, Volume};
use cmdr_index::store::{DirStats, EntryRow};
use cmdr_operation_log::types::Initiator;
use tokio_util::sync::CancellationToken;

use crate::agent::chat::budget::MAX_TOOL_RESULT_TOKENS;
use crate::file_system::volume::manager::VolumeManager;

/// Facts that never change.
pub(crate) struct FixedFacts(pub VolumeFacts);

impl VolumeFactsSource for FixedFacts {
    fn now(&self) -> Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>> {
        let facts = self.0.clone();
        Box::pin(async move { facts })
    }
}

/// A drive index holding nothing: no rows, no status, nothing skipped.
pub(crate) struct NoIndex;

impl IndexReads for NoIndex {
    fn list_children(&self, _volume_id: &str, _path: &str) -> Result<Option<Vec<EntryRow>>, String> {
        Ok(None)
    }

    fn entry(&self, _volume_id: &str, _path: &str) -> Result<Option<EntryRow>, String> {
        Ok(None)
    }

    fn dir_stats(&self, _volume_id: &str, _path: &str) -> Result<Option<DirStats>, String> {
        Ok(None)
    }

    fn dir_stats_batch(&self, _volume_id: &str, paths: &[String]) -> Result<Vec<Option<DirStats>>, String> {
        Ok(paths.iter().map(|_| None).collect())
    }

    fn volume_status(&self, _volume_id: &str) -> IndexVolumeFact {
        IndexVolumeFact {
            enabled: false,
            freshness: None,
            signals_lost: false,
            rescans_due: Vec::new(),
        }
    }

    fn walked_roots(&self, _volume_id: &str) -> Vec<String> {
        Vec::new()
    }

    fn scan_skips(&self, _volume_id: &str, _path: &str) -> bool {
        false
    }
}

/// Full Disk Access facts: open everywhere, or a question on screen that guards any folder
/// named `guarded`.
pub(crate) struct Disk {
    pub question_open: bool,
}

impl DiskAccess for Disk {
    fn before_touch(&self, place: &Path) -> DiskAccessFact {
        if self.question_open && place.ends_with("guarded") {
            DiskAccessFact::Pending
        } else {
            DiskAccessFact::Open
        }
    }

    fn after_denial(&self, _place: &Path) -> DiskAccessFact {
        DiskAccessFact::Open
    }

    fn holds_full_disk_access(&self) -> bool {
        !self.question_open
    }
}

/// How the fake registry answers a route.
pub(crate) enum Route {
    /// Through a registry of its own holding the volume, as a pane resolves.
    Registry,
    /// The resolve couldn't decide whether the path is an archive.
    Undecided,
}

/// Volumes by id, plus a registry of their own for the archive route.
pub(crate) struct Volumes {
    by_id: HashMap<String, Arc<dyn Volume>>,
    manager: Arc<VolumeManager>,
    route: Route,
    /// Whether anything asked for a route.
    pub routed: Arc<AtomicBool>,
}

impl Volumes {
    /// One volume, registered under `volume_id`.
    pub(crate) fn of(volume_id: &str, volume: Arc<dyn Volume>, route: Route) -> Self {
        let manager = Arc::new(VolumeManager::new());
        manager.register(&cmdr_fs::testing::test_volume_id(volume_id), Arc::clone(&volume));
        Self {
            by_id: HashMap::from([(volume_id.to_string(), volume)]),
            manager,
            route,
            routed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// No volume registered: every id has left.
    pub(crate) fn none() -> Self {
        Self {
            by_id: HashMap::new(),
            manager: Arc::new(VolumeManager::new()),
            route: Route::Registry,
            routed: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl LiveListing for Volumes {
    fn volume(&self, volume_id: &str) -> Option<Arc<dyn Volume>> {
        self.by_id.get(volume_id).cloned()
    }

    fn resolve_for_listing<'a>(
        &'a self,
        volume_id: &'a str,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = ResolvedVolume> + Send + 'a>> {
        self.routed.store(true, Ordering::SeqCst);
        match self.route {
            Route::Registry => Box::pin(self.manager.resolve_to_list(volume_id, path)),
            Route::Undecided => {
                let parent = self.by_id.get(volume_id).cloned();
                Box::pin(async move { ResolvedVolume::undecided(parent, path, RoutedKind::Archive) })
            }
        }
    }
}

/// A host over `facts`, `volumes`, `disk`, and `index`, with the app's calendar and runtime.
pub(crate) fn host(facts: VolumeFacts, volumes: Volumes, disk: Disk, index: Arc<dyn IndexReads>) -> Host {
    Host::builder(crate::volume_host::host().runtime(), MAX_TOOL_RESULT_TOKENS)
        .days(Arc::new(crate::search::zone::SystemZone))
        .name_order(Arc::new(crate::operations_host::name_order::AppNameOrder))
        .volume_facts(Arc::new(FixedFacts(facts)))
        .disk_access(Arc::new(disk))
        .index_reads(index)
        .live_listing(Arc::new(volumes))
        .build()
}

/// An agent's call nobody can stop.
pub(crate) fn call() -> CallCtx {
    CallCtx {
        initiator: Initiator::Agent,
        cancel: CancellationToken::new(),
        started: true,
        consent: cmdr_agent_tools::Consent::NobodyToAsk,
        agent: None,
        scope: None,
        walked: cmdr_agent_tools::WalkedPlaces::default(),
    }
}
