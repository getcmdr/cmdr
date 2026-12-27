//! The write cells' host: a [`Host`] over an engine of the test's own, placing paths on the volumes the
//! cell names, with the tag writer and the write-target gate of its choosing. Unix only: the cells
//! place real temp paths under `/`.
#![cfg(unix)] // POSIX paths: the cells place real temp paths under `/`

use crate::Host;
use crate::test_support::TEST_RESULT_TOKENS;
use cmdr_fs::testing::test_volume_id;
use cmdr_operations::host::Grounds;
use cmdr_operations::testing::TestOperations;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::file_identity::{FileId, Follow};

use crate::host::{ContentGate, HostBuilder, PlaceIdentity, Tags, VolumeFactsSource, WriteTargetRefusal};

/// What a gate's async methods return.
type GateFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
use crate::place::{IndexSources, VolumeFact, VolumeFacts, VolumeKind};

/// Fixed volume facts, for a host that places paths without a registry.
struct FixedFacts(VolumeFacts);

impl VolumeFactsSource for FixedFacts {
    fn now(&self) -> Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>> {
        let facts = self.0.clone();
        Box::pin(async move { facts })
    }
}

/// A gate that lets every place through, for the cells that aren't about the gate.
struct Open;

impl ContentGate for Open {
    fn write_target<'a>(&'a self, _path: &'a str) -> GateFuture<'a, Result<(), WriteTargetRefusal>> {
        Box::pin(async { Ok(()) })
    }

    fn write_source<'a>(&'a self, _path: &'a str) -> GateFuture<'a, Result<(), WriteTargetRefusal>> {
        Box::pin(async { Ok(()) })
    }

    fn place_identity<'a>(&'a self, _path: &'a str) -> GateFuture<'a, Result<PlaceIdentity, WriteTargetRefusal>> {
        Box::pin(async { Ok(PlaceIdentity::Named) })
    }

    fn holds_under<'a>(
        &'a self,
        _path: &'a str,
    ) -> GateFuture<'a, Result<Vec<WriteTargetRefusal>, WriteTargetRefusal>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn sits_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
        Grounds::NONE
    }

    fn lands_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
        Grounds::NONE
    }
}

/// A gate with the host's rules in miniature, over the real disk: it follows links (the longest
/// existing part, resolved), refuses by component name, reads a place's identity the way the app
/// does, and records what it was asked. What the cells that ARE about the gate use.
///
/// - `.ssh` anywhere on the real path: credentials, for a source or a target.
/// - `LaunchAgents` on a target's real path: autostart (never a source's).
/// - `hung`: unchecked.
/// - It leaves out an entry named `.ssh`, `secret.key`, or starting `.env`, as a link when it is one.
#[derive(Default)]
pub(crate) struct FsGate {
    pub(crate) targets: std::sync::Mutex<Vec<String>>,
    pub(crate) sources: std::sync::Mutex<Vec<String>>,
    /// Places a cell turned off after its operation ran (a target under the prefix answers the kind):
    /// where a rollback's restore would land.
    pub(crate) deny: std::sync::Mutex<Vec<(String, WriteTargetRefusal)>>,
}

impl FsGate {
    /// The path with every link followed as far as it exists, plus the rest.
    fn real(path: &str) -> Option<(std::path::PathBuf, Option<std::path::PathBuf>)> {
        let mut rest = Vec::new();
        // allowed-native-text: a fake gate over the real disk, for temp paths
        for ancestor in std::path::Path::new(path).ancestors() {
            if let Ok(real) = std::fs::canonicalize(ancestor) {
                let joined = rest.iter().rev().fold(real.clone(), |joined, part| joined.join(part));
                return Some((joined, Some(real)));
            }
            rest.push(ancestor.file_name()?.to_os_string());
        }
        None
    }

    fn judge(path: &str, target: bool) -> Result<(), WriteTargetRefusal> {
        let (real, _) = Self::real(path).ok_or(WriteTargetRefusal::Unchecked)?;
        for text in [path.to_string(), real.to_string_lossy().into_owned()] {
            if text.contains("/hung/") {
                return Err(WriteTargetRefusal::Unchecked);
            }
            if text.split('/').any(|part| part == ".ssh") {
                return Err(WriteTargetRefusal::Credentials);
            }
            if target && text.split('/').any(|part| part == "LaunchAgents") {
                return Err(WriteTargetRefusal::Autostart);
            }
        }
        Ok(())
    }
}

impl ContentGate for FsGate {
    fn write_target<'a>(&'a self, path: &'a str) -> GateFuture<'a, Result<(), WriteTargetRefusal>> {
        self.targets.lock().expect("the log").push(path.to_string());
        let denied = self
            .deny
            .lock()
            .expect("the log")
            .iter()
            .find(|(prefix, _)| path.starts_with(prefix.as_str()))
            .map(|(_, kind)| *kind);
        let answer = match denied {
            Some(kind) => Err(kind),
            None => Self::judge(path, true),
        };
        Box::pin(async move { answer })
    }

    fn write_source<'a>(&'a self, path: &'a str) -> GateFuture<'a, Result<(), WriteTargetRefusal>> {
        self.sources.lock().expect("the log").push(path.to_string());
        let answer = Self::judge(path, false);
        Box::pin(async move { answer })
    }

    fn place_identity<'a>(&'a self, path: &'a str) -> GateFuture<'a, Result<PlaceIdentity, WriteTargetRefusal>> {
        let answer = Self::real(path)
            .map(|(real, existing)| PlaceIdentity::Disk {
                real: real.to_string_lossy().into_owned(),
                node: existing.and_then(|existing| FileId::at(&existing, Follow::Links)),
            })
            .ok_or(WriteTargetRefusal::Unchecked);
        Box::pin(async move { answer })
    }

    fn holds_under<'a>(&'a self, path: &'a str) -> GateFuture<'a, Result<Vec<WriteTargetRefusal>, WriteTargetRefusal>> {
        // The miniature's anchored ground, every kind the real rules name: `Application Support`
        // holds a profile, `Library` holds both a profile and an autostart place (as the real
        // rules' `Library` does), `.git` holds `config` (credentials) and `hooks` (autostart), and
        // `holdscmdr` stands for Cmdr's real data dir.
        let answer = Self::real(path).ok_or(WriteTargetRefusal::Unchecked).map(|(real, _)| {
            [path.to_string(), real.to_string_lossy().into_owned()]
                .iter()
                .map(|text| {
                    // Anchored, as the real rules are: a place is named by what sits above it too.
                    let mut names = text.trim_end_matches('/').rsplit('/');
                    let (last, parent) = (names.next().unwrap_or_default(), names.next().unwrap_or_default());
                    match (parent, last) {
                        ("u", "holdscmdr") => vec![WriteTargetRefusal::CmdrData],
                        ("Library", "Application Support") => vec![WriteTargetRefusal::BrowserData],
                        (_, "Library") => vec![WriteTargetRefusal::BrowserData, WriteTargetRefusal::Autostart],
                        (_, ".git") => vec![WriteTargetRefusal::Credentials, WriteTargetRefusal::Autostart],
                        _ => Vec::new(),
                    }
                })
                .find(|kinds| !kinds.is_empty())
                .unwrap_or_default()
        });
        Box::pin(async move { answer })
    }

    fn sits_in(&self, path: &AppPath, _is_directory: bool) -> Grounds {
        Grounds {
            private: path
                .file_name()
                .is_some_and(|name| matches!(&*name.wire(), ".ssh" | "secret.key") || name.wire().starts_with(".env")),
            ..Grounds::NONE
        }
    }

    /// The target rules by name: a landing under `.ssh` (private) or `LaunchAgents`, or in a
    /// `hooks` folder under `.git` (autostart).
    fn lands_in(&self, path: &AppPath, _is_directory: bool) -> Grounds {
        let text = path.wire();
        let parts: Vec<&str> = text.split('/').collect();
        let hooks = parts.windows(2).any(|pair| pair == [".git", "hooks"]);
        let os = parts.contains(&"LaunchAgents");
        Grounds {
            private: parts.contains(&".ssh"),
            autostart: hooks || os,
            repo_hooks: hooks && !os,
            ..Grounds::NONE
        }
    }
}

/// A local volume's fact: connected or saved, rooted at `root`.
pub(crate) fn local_fact(id: &str, root: &str, live: bool) -> VolumeFact {
    VolumeFact {
        id: test_volume_id(id),
        name: id.to_string(),
        kind: VolumeKind::Local,
        root: root.to_string(),
        live,
        connection_state: None,
        earlier_roots: Vec::new(),
        index: IndexSources::none(&test_volume_id(id)),
        share: None,
    }
}

/// A host over `engine` that places paths on `volumes` (the first holding a bare path wins,
/// so list the boot disk first), with `tags` for a tag cell.
pub(crate) fn write_host(engine: &TestOperations, volumes: Vec<VolumeFact>, tags: Option<Arc<dyn Tags>>) -> Host {
    write_host_gated(engine, volumes, tags, Some(Arc::new(Open)))
}

/// [`write_host`] with the host's write-target gate of the cell's choosing (or none).
pub(crate) fn write_host_gated(
    engine: &TestOperations,
    volumes: Vec<VolumeFact>,
    tags: Option<Arc<dyn Tags>>,
    gate: Option<Arc<dyn ContentGate>>,
) -> Host {
    write_host_builder(engine, volumes, tags, gate).build()
}

/// [`write_host_gated`], for a cell with one more answer to add.
pub(crate) fn write_host_builder(
    engine: &TestOperations,
    volumes: Vec<VolumeFact>,
    tags: Option<Arc<dyn Tags>>,
    gate: Option<Arc<dyn ContentGate>>,
) -> HostBuilder {
    let mut builder = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
        .engine((**engine).clone())
        .volume_facts(Arc::new(FixedFacts(VolumeFacts {
            volumes,
            mount_areas: vec!["/Volumes".to_string()],
        })));
    if let Some(tags) = tags {
        builder = builder.tags(tags);
    }
    if let Some(gate) = gate {
        builder = builder.content_gate(gate);
    }
    builder
}
