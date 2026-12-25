//! The index with everything outside a grant left out: totals added up from what's inside, entries outside with a
//! name and nothing else, and no answer that moves with what's out there.

use std::collections::BTreeMap;

use cmdr_index::Freshness;
use serde_json::{Value, json};

use super::*;
use crate::host::VolumeFactsSource;
use crate::place::{IndexSources, VolumeFact, VolumeKind};
use crate::test_support::{TEST_RESULT_TOKENS, agent_call};

/// A home without its Documents, and nothing else.
#[derive(Debug)]
struct HomeWithoutDocuments;

const HOME: &str = "/Users/test_user_1";

fn below(path: &str, folder: &str) -> bool {
    path == folder || path.starts_with(&format!("{folder}/"))
}

impl GrantedGround for HomeWithoutDocuments {
    fn holds(&self, path: &str) -> bool {
        below(path, HOME) && !below(path, &format!("{HOME}/Documents")) && !path.contains("/.ssh")
    }

    fn leads_inside(&self, path: &str) -> bool {
        below(HOME, path.trim_end_matches('/')) && path != HOME
    }

    fn roots_on(&self, volume_id: &str) -> Vec<String> {
        (volume_id == "root").then(|| HOME.to_string()).into_iter().collect()
    }

    fn leaves_out_below(&self, path: &str) -> bool {
        below(HOME, path.trim_end_matches('/'))
    }

    fn holding_ground_outside(&self, _: &str) -> Vec<String> {
        vec!["/".into(), "/Users".into(), HOME.into()]
    }
}

/// An index of a small tree: each folder's rows, and each folder's total as the real one keeps it, over everything
/// below. `documents` is how much is in the folder outside.
struct Tree {
    folders: BTreeMap<String, Vec<(&'static str, Option<u64>)>>,
    documents: u64,
    documents_are_moving: bool,
}

impl Tree {
    fn with(documents: u64) -> Self {
        let folder = |path: &str, rows: &[(&'static str, Option<u64>)]| (format!("{HOME}{path}"), rows.to_vec());
        Self {
            folders: BTreeMap::from([
                folder(
                    "",
                    &[
                        ("Documents", None),
                        ("Work", None),
                        (".ssh", None),
                        ("notes.txt", Some(10)),
                    ],
                ),
                folder("/Work", &[("plan.txt", Some(100)), ("old", None)]),
                folder("/Work/old", &[("draft.txt", Some(1_000))]),
                folder("/.ssh", &[("id_ed25519", Some(7))]),
            ]),
            documents,
            documents_are_moving: false,
        }
    }

    fn row(&self, name: &str, size: Option<u64>) -> EntryRow {
        EntryRow {
            id: 1,
            parent_id: 0,
            name: name.into(),
            is_directory: size.is_none(),
            is_symlink: false,
            logical_size: size,
            physical_size: size,
            // The folder outside changed whenever something in it did.
            modified_at: Some(if name == "Documents" { self.documents } else { 5 }),
            inode: Some(9),
            tags: Vec::new(),
        }
    }

    fn total(&self, path: &str) -> (u64, u64, u64) {
        if path.ends_with("/Documents") {
            return (self.documents, 3, 1);
        }
        self.folders[path]
            .iter()
            .fold((0, 0, 0), |(size, files, dirs), (name, own)| match own {
                Some(own) => (size + own, files + 1, dirs),
                None => {
                    let sub = self.total(&format!("{path}/{name}"));
                    (size + sub.0, files + sub.1, dirs + sub.2 + 1)
                }
            })
    }
}

impl IndexReads for Tree {
    fn list_children(&self, _: &str, path: &str) -> Result<Option<Vec<EntryRow>>, String> {
        let rows = self.folders.get(path);
        Ok(rows.map(|rows| rows.iter().map(|(name, size)| self.row(name, *size)).collect()))
    }

    fn entry(&self, _: &str, path: &str) -> Result<Option<EntryRow>, String> {
        Ok(Some(self.row(path.rsplit('/').next().unwrap_or_default(), None)))
    }

    fn dir_stats(&self, _: &str, path: &str) -> Result<Option<DirStats>, String> {
        let (size, files, dirs) = self.total(path);
        let holds_documents = below(&format!("{HOME}/Documents"), path);
        Ok(Some(DirStats {
            path: path.into(),
            recursive_size: size,
            recursive_physical_size: size,
            recursive_file_count: files,
            recursive_dir_count: dirs,
            recursive_has_symlinks: false,
            recursive_size_pending: holds_documents && self.documents_are_moving,
            recursive_size_pending_changes_in: None,
            recursive_size_complete: !(holds_documents && self.documents_are_moving),
            recursive_size_stale: holds_documents && self.documents_are_moving,
            shown_size: Default::default(),
        }))
    }

    fn dir_stats_batch(&self, volume_id: &str, paths: &[String]) -> Result<Vec<Option<DirStats>>, String> {
        paths.iter().map(|path| self.dir_stats(volume_id, path)).collect()
    }

    fn volume_status(&self, _: &str) -> IndexVolumeFact {
        IndexVolumeFact {
            enabled: true,
            freshness: Some(Freshness::Fresh),
            signals_lost: false,
            rescans_due: self.moving(),
        }
    }

    fn walked_roots(&self, _: &str) -> Vec<String> {
        self.moving()
    }

    fn scan_skips(&self, _: &str, _: &str) -> bool {
        false
    }
}

impl Tree {
    fn moving(&self) -> Vec<String> {
        let documents = self.documents_are_moving.then(|| format!("{HOME}/Documents"));
        documents.into_iter().collect()
    }
}

/// The boot disk, and a drive outside the grant that an address book calls the same place.
struct TwoVolumes;

impl VolumeFactsSource for TwoVolumes {
    fn now(&self) -> std::pin::Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>> {
        let volume = |id: &str, root: &str| VolumeFact {
            id: id.into(),
            name: format!("Test {id}"),
            kind: VolumeKind::Local,
            root: root.into(),
            live: true,
            connection_state: None,
            earlier_roots: Vec::new(),
            index: IndexSources::none(id),
            share: None,
        };
        let volumes = vec![volume("root", "/"), volume("usb", "/Volumes/usb")];
        Box::pin(async move {
            VolumeFacts {
                volumes,
                mount_areas: vec!["/Volumes".into()],
            }
        })
    }
}

struct FullDisk;

impl crate::host::Space for FullDisk {
    fn space(&self, _: &str) -> Option<cmdr_fs::volume::SpaceInfo> {
        Some(cmdr_fs::volume::SpaceInfo::Bounded {
            total_bytes: 1_000,
            available_bytes: 1,
            used_bytes: 999,
        })
    }
}

fn host(tree: Tree) -> Host {
    Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
        .volume_facts(Arc::new(TwoVolumes))
        .index_reads(Arc::new(tree))
        .space(Arc::new(FullDisk))
        .build()
}

fn granted() -> CallCtx {
    CallCtx {
        scope: Some(Arc::new(HomeWithoutDocuments)),
        ..agent_call()
    }
}

async fn list(tree: Tree, call: &CallCtx, params: Value) -> Value {
    super::super::list_dir(&host(tree), call, &params)
        .await
        .expect("a listing")
}

async fn sizes(tree: Tree, call: &CallCtx) -> Value {
    let params = json!({ "paths": [HOME, format!("{HOME}/Work")] });
    super::super::folder_sizes(&host(tree), call, &params)
        .await
        .expect("the sizes")
}

/// The plan's own line: a home's total without its Documents, whose marks are its own parts' too.
#[tokio::test]
async fn a_folders_total_counts_what_is_inside_and_nothing_else() {
    let answer = sizes(Tree::with(500_000), &granted()).await;
    let home = &answer["rows"][0];
    assert_eq!(home["size"], 1_110, "{answer}");
    assert_eq!(
        (&home["fileCount"], &home["folderCount"]),
        (&json!(3), &json!(2)),
        "{answer}"
    );
    assert_eq!(answer["rows"][1]["size"], 1_100, "{answer}");
    assert_eq!(answer["keptToGrant"], true);

    let mut moving = Tree::with(9_999_999);
    moving.documents_are_moving = true;
    assert_eq!(
        sizes(moving, &granted()).await,
        answer,
        "what's outside moves no number and no mark"
    );

    let everyone = sizes(Tree::with(500_000), &agent_call()).await;
    assert_eq!(
        everyone["rows"][0]["size"], 501_117,
        "a caller with no grant gets the index's own: {everyone}"
    );
    assert_eq!(everyone.get("keptToGrant"), None);
}

/// A listing under a grant, in every order there is: the entry outside keeps its name and its kind alone.
#[tokio::test]
async fn a_listing_says_nothing_of_an_entry_outside_but_its_name() {
    for sort_by in ["name", "size", "modified"] {
        for limit in [50, 1] {
            let ask = json!({ "path": HOME, "sortBy": sort_by, "limit": limit });
            let mut moving = Tree::with(9_999_999);
            moving.documents_are_moving = true;
            let small = list(Tree::with(1), &granted(), ask.clone()).await;
            assert_eq!(list(moving, &granted(), ask.clone()).await, small, "{sort_by}");
            assert_eq!(small["keptToGrant"], true);
            assert_eq!(small["size"]["recursiveSize"], 1_110, "{small}");
            assert_eq!(
                small["volume"],
                json!({ "id": "root" }),
                "no space: it counts everything there"
            );
            assert_eq!(small.get("remainder"), None, "{small}");
        }
    }
    let ask = json!({ "path": HOME, "sortBy": "size" });
    let listed = list(Tree::with(500_000), &granted(), ask.clone()).await;
    let row = |name: &str| {
        let rows = listed["children"].as_array().expect("rows");
        rows.iter().find(|row| row["name"] == name).cloned().expect("the row")
    };
    assert_eq!(row("Documents"), json!({ "name": "Documents", "isDirectory": true }));
    assert_eq!(row("Work")["size"], 1_100);

    let everyone = list(Tree::with(500_000), &agent_call(), ask).await;
    assert_eq!(everyone["children"][0]["name"], "Documents", "the biggest: {everyone}");
    assert_eq!(everyone["volume"]["totalBytes"], 1_000);
}

/// Where a caller's facts come from: a volume it wasn't given isn't among them, so nothing it's told names one.
#[tokio::test]
async fn a_granted_call_knows_only_the_volumes_it_was_given() {
    let ids = |facts: VolumeFacts| facts.volumes.into_iter().map(|volume| volume.id).collect::<Vec<_>>();
    let host = host(Tree::with(1));
    assert_eq!(ids(volume_facts(&host, &granted()).await.expect("facts")), ["root"]);
    assert_eq!(
        ids(volume_facts(&host, &agent_call()).await.expect("facts")),
        ["root", "usb"]
    );
    let named = |id: &str| json!({ "path": "/Volumes/nowhere/x", "volumeId": id });
    let there = super::super::list_dir(&host, &granted(), &named("usb"))
        .await
        .expect("a miss");
    let nowhere = super::super::list_dir(&host, &granted(), &named("nobody"))
        .await
        .expect("a miss");
    assert_eq!(there.to_string().replace("usb", "nobody"), nowhere.to_string());
}
