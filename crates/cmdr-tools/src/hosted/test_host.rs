//! A `cmdr-agent-tools` [`Host`] over fixtures, for the integration cells here and in the app that drive a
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

use crate::budget::MAX_TOOL_RESULT_TOKENS;
use crate::from_app::from_app;

/// Facts that never change.
pub struct FixedFacts(pub VolumeFacts);

impl VolumeFactsSource for FixedFacts {
    fn now(&self) -> Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>> {
        let facts = self.0.clone();
        Box::pin(async move { facts })
    }
}

/// A drive index holding nothing: no rows, no status, nothing skipped.
pub struct NoIndex;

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
pub struct Disk {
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
pub enum Route {
    /// The volume serves every path itself.
    Plain,
    /// The resolve couldn't decide whether the path is an archive.
    Undecided,
}

/// Volumes by id, no route over any of them (the app's cells list through a real registry).
pub struct Volumes {
    by_id: HashMap<String, Arc<dyn Volume>>,
    route: Route,
    /// Whether anything asked for a route.
    pub routed: Arc<AtomicBool>,
}

impl Volumes {
    /// One volume, registered under `volume_id`.
    pub fn of(volume_id: &str, volume: Arc<dyn Volume>, route: Route) -> Self {
        Self {
            by_id: HashMap::from([(volume_id.to_string(), volume)]),
            route,
            routed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// No volume registered: every id has left.
    pub fn none() -> Self {
        Self {
            by_id: HashMap::new(),
            route: Route::Plain,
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
            Route::Plain => {
                let volume = self.by_id.get(volume_id).cloned();
                let path = path.to_owned();
                Box::pin(async move {
                    ResolvedVolume {
                        volume,
                        path,
                        routed: None,
                        unconfirmed: None,
                    }
                })
            }
            Route::Undecided => {
                let parent = self.by_id.get(volume_id).cloned();
                Box::pin(async move { ResolvedVolume::undecided(parent, path, RoutedKind::Archive) })
            }
        }
    }
}

/// A host over `facts`, `volumes`, `disk`, and `index`, with the app's calendar and runtime.
pub fn host(facts: VolumeFacts, volumes: impl LiveListing + 'static, disk: Disk, index: Arc<dyn IndexReads>) -> Host {
    let engines = from_app().engines;
    let name_order = (engines.name_order)().expect("a test's app has one");
    Host::builder((engines.volume_host)().runtime(), MAX_TOOL_RESULT_TOKENS)
        .days(Arc::new(cmdr_agent_tools::zone::SystemZone))
        .name_order(name_order)
        .volume_facts(Arc::new(FixedFacts(facts)))
        .disk_access(Arc::new(disk))
        .index_reads(index)
        .live_listing(Arc::new(volumes))
        .build()
}

/// An agent's call nobody can stop.
pub fn call() -> CallCtx {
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
