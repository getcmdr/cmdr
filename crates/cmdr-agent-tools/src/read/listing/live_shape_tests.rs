//! `list_dir`'s answer from a live read: the coverage it voices, the folder sizes it can't
//! state, and the entry cap. Pure over the entries a read returned, so no volume is read; the
//! reads of real folders and archives are the app's cells (`tools/tests/list_dir_host_tests.rs`).

use cmdr_fs::entry::FileEntry;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::live::{LIVE_ENTRY_CAP, build_live_list_dir};
use super::*;
use crate::place::{IndexSources, VolumeFact, VolumeFacts, VolumeKind};
use crate::test_support::{TEST_RESULT_TOKENS, shaping};
use crate::tool::{Failure, WireRefusal};

fn entry(name: &str, is_directory: bool, size: Option<u64>) -> FileEntry {
    FileEntry {
        size,
        modified_at: Some(1_700_000_000),
        ..FileEntry::test_row(name, format!("/x/{name}"), is_directory, false)
    }
}

/// An unindexed share, as `list_volumes` would call it: `off`.
fn unindexed() -> VolumeView {
    VolumeView {
        enabled: false,
        freshness: None,
        missed: None,
        block: VolumeBlock::new("lan".to_string(), None),
        walked_roots: Vec::new(),
        reach: IndexReach::Connected,
    }
}

fn at(path: &str) -> Location {
    Location {
        volume_id: "lan".to_string(),
        path: path.to_string(),
    }
}

fn wire(result: &ListDirResult) -> Value {
    serde_json::to_value(result).expect("serializes")
}

#[test]
fn a_live_answer_says_where_it_came_from_and_states_no_folder_size() {
    let entries = vec![
        entry("2024", true, Some(4_096)),
        entry("receipt.pdf", false, Some(52_000)),
    ];
    let result = build_live_list_dir(
        &at("/Volumes/testshare-1/documents"),
        entries,
        &unindexed(),
        &ListOptions::default(),
        false,
        &shaping(),
    );
    let wire = wire(&result);

    assert_eq!(wire["coverage"]["source"], "live");
    assert_eq!(wire["coverage"]["indexStatus"], "off");
    assert_eq!(
        wire["coverage"]["authoritative"], true,
        "a complete readdir is the folder now"
    );
    assert!(
        wire["coverage"]["note"]
            .as_str()
            .is_some_and(|n| n.contains("Folder sizes"))
    );
    // The folder's own recursive total, and every child folder's, are unknown: absent,
    // never the inode's 4 KB and never a "0 B".
    assert!(wire.get("size").is_none());
    let children = wire["children"].as_array().expect("children");
    assert_eq!(children[0]["name"], "2024");
    assert!(children[0].get("size").is_none() && children[0].get("sizeHuman").is_none());
    assert_eq!(children[1]["size"], 52_000);
    assert_eq!(wire["total"], 2);
    assert!(wire.get("remainder").is_none() && wire.get("totalIsLowerBound").is_none());
}

#[test]
fn a_folder_past_the_cap_keeps_the_first_ten_thousand_and_says_the_total_is_a_floor() {
    let entries: Vec<FileEntry> = (0..=LIVE_ENTRY_CAP)
        .map(|i| entry(&format!("f{i:05}"), false, Some(1)))
        .collect();
    let opts = ListOptions {
        sort_by: SortBy::Name,
        order: Order::Desc,
        ..ListOptions::default()
    };
    let result = build_live_list_dir(
        &at("/Volumes/testshare-1/scans"),
        entries,
        &unindexed(),
        &opts,
        false,
        &shaping(),
    );
    let wire = wire(&result);

    assert_eq!(wire["total"], LIVE_ENTRY_CAP);
    assert_eq!(wire["totalIsLowerBound"], true);
    assert_eq!(wire["truncated"], true);
    assert_eq!(wire["coverage"]["authoritative"], false);
    // Sorted within the cap: the 10,001st entry the provider listed is gone, so the
    // name-descending page starts at the last one kept.
    assert_eq!(wire["children"][0]["name"], format!("f{:05}", LIVE_ENTRY_CAP - 1));
}

fn facts_for(root: &str) -> VolumeFacts {
    VolumeFacts {
        volumes: vec![VolumeFact {
            id: "lan".to_string(),
            name: "testshare on testnas".to_string(),
            kind: VolumeKind::Smb,
            root: root.to_string(),
            live: true,
            connection_state: None,
            earlier_roots: Vec::new(),
            index: IndexSources::none("lan"),
            share: None,
        }],
        mount_areas: Vec::new(),
    }
}

#[tokio::test]
async fn an_offset_past_the_cap_is_refused_before_anything_is_read() {
    let facts = facts_for("/Volumes/testshare-1");
    let resolved = resolve(
        &facts,
        &LocationInput {
            volume_id: Some("lan".to_string()),
            path: "/Volumes/testshare-1/scans".to_string(),
        },
    )
    .expect("resolves");
    let opts = ListOptions {
        offset: LIVE_ENTRY_CAP,
        ..ListOptions::default()
    };
    // A host with no volumes to read: a read reaching one would fail differently.
    let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS).build();
    let problem = answer_live(LiveAsk {
        host: &host,
        resolved: &resolved,
        facts: &facts,
        opts: &opts,
        view: &unindexed(),
        cancel: &CancellationToken::new(),
        walked: &crate::WalkedPlaces::default(),
        links: LinkRows::Followed,
        cfg: LIVE_READ,
    })
    .await
    .expect_err("refused");
    let Failure::Tool(refusal) = problem else {
        panic!("a refusal of the tool's own, got {problem:?}");
    };
    assert_eq!(
        refusal,
        ListDirRefusal::OffsetPastLiveCap {
            offset: LIVE_ENTRY_CAP,
            cap: LIVE_ENTRY_CAP
        }
    );
    assert!(
        refusal.message().contains("subfolder"),
        "the refusal names the next move"
    );
}

/// A caller with a scope reads that a row is a link, and ❌ never whether a folder is behind it: a link in
/// its own folder can lead anywhere. A dead link and one to a folder outside are one row.
#[test]
fn an_unfollowed_link_row_doesnt_say_whether_a_folder_is_behind_it() {
    let link = |target_is_dir: bool| {
        let entries = vec![
            entry("zebra.txt", false, Some(1)),
            FileEntry {
                modified_at: Some(1_700_000_000),
                ..FileEntry::test_row("link", "/x/link", target_is_dir, true)
            },
        ];
        let by = |links| {
            wire(&build_live_list_dir(
                &at("/x"),
                entries.clone(),
                &unindexed(),
                &ListOptions::default(),
                false,
                &Shaping { links, ..shaping() },
            ))
        };
        (by(LinkRows::Unfollowed), by(LinkRows::Followed))
    };
    let ((to_folder, followed), (dead, _)) = (link(true), link(false));
    assert_eq!(to_folder, dead);
    assert_eq!(to_folder["children"][0]["isSymlink"], true);
    assert_eq!(
        followed["children"][0]["isDirectory"], true,
        "a caller no scope limits still reads it"
    );
}
