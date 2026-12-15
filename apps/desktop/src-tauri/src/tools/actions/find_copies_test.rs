//! `find_copies`' proof: which candidates are copies, which only share a size, which couldn't be
//! read, and which the budgets left unchecked. Over in-memory volumes (the sync cells' rig) and a
//! real folder for the link rule. The index's half is the search's own, pinned there.

use std::sync::Arc;

use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::Volume;
use cmdr_local::LocalVolume;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::location::resolve::{IndexSources, VolumeFact};
use crate::sync::test_support::{Disk, app};

#[allow(
    clippy::disallowed_methods,
    reason = "a test runs on tokio's runtime; the tool hands the real pass the sync runtime"
)]
fn runtime() -> FsRuntime {
    tokio::runtime::Handle::current()
}

fn original(disk: &Disk, path: &str, size: u64) -> Original {
    Original {
        volume: Arc::clone(&disk.volume) as Arc<dyn Volume>,
        path: app(path),
        size,
    }
}

fn candidate(disk: &Disk, path: &str) -> Candidate {
    Candidate {
        location: Location {
            volume_id: disk.id.clone(),
            path: path.to_string(),
        },
        volume: Arc::clone(&disk.volume) as Arc<dyn Volume>,
        path: app(path),
    }
}

async fn prove(original: &Original, candidates: Vec<Candidate>, allowance: &mut Allowance) -> Tally {
    confirm(original, candidates, allowance, &runtime(), &CancellationToken::new()).await
}

const INVOICE: &[u8] = b"invoice 2026-03, total 1,200 SEK";
const NEAR_MISS: &[u8] = b"invoice 2026-03, total 1,300 SEK";

#[tokio::test]
async fn only_the_same_bytes_make_a_copy() {
    let here = Disk::new("here");
    let nas = Disk::new("nas");
    here.file("/dl/invoice.pdf", INVOICE, 1).await;
    nas.file("/archive/invoice.pdf", INVOICE, 2).await;
    nas.file("/archive/invoice-redownload.pdf", NEAR_MISS, 3).await;

    let tally = prove(
        &original(&here, "/dl/invoice.pdf", INVOICE.len() as u64),
        vec![
            candidate(&nas, "/archive/invoice-redownload.pdf"),
            candidate(&nas, "/archive/invoice.pdf"),
        ],
        &mut Allowance::new(BYTE_ALLOWANCE),
    )
    .await;

    assert_eq!(
        tally,
        Tally {
            copies: vec![Location {
                volume_id: nas.id.clone(),
                path: "/archive/invoice.pdf".to_string(),
            }],
            same_size_different: 1,
            unreadable: 0,
            not_checked: 0,
        }
    );
}

#[tokio::test]
async fn a_candidate_that_wont_read_is_unreadable_never_different() {
    let here = Disk::new("here");
    let nas = Disk::new("nas");
    here.file("/dl/invoice.pdf", INVOICE, 1).await;

    // The index listed it, but it's gone since.
    let tally = prove(
        &original(&here, "/dl/invoice.pdf", INVOICE.len() as u64),
        vec![candidate(&nas, "/archive/gone.pdf")],
        &mut Allowance::new(BYTE_ALLOWANCE),
    )
    .await;

    assert_eq!(tally.unreadable, 1);
    assert_eq!(tally.same_size_different, 0);
    assert!(tally.copies.is_empty());
}

#[tokio::test]
async fn past_the_byte_allowance_a_candidate_is_not_checked() {
    let here = Disk::new("here");
    let nas = Disk::new("nas");
    here.file("/dl/invoice.pdf", INVOICE, 1).await;
    nas.file("/a/invoice.pdf", INVOICE, 2).await;
    nas.file("/b/invoice.pdf", INVOICE, 2).await;
    let size = INVOICE.len() as u64;
    // Room for one comparison, and the allowance is shared with the files after this one.
    let mut allowance = Allowance::new(size + size / 2);

    let tally = prove(
        &original(&here, "/dl/invoice.pdf", size),
        vec![candidate(&nas, "/a/invoice.pdf"), candidate(&nas, "/b/invoice.pdf")],
        &mut allowance,
    )
    .await;

    assert_eq!(tally.copies.len(), 1);
    assert_eq!(tally.not_checked, 1);
    assert!(allowance.ran_out);
    assert_eq!(allowance.bytes_left, size / 2);
}

#[tokio::test]
async fn a_stopped_call_checks_nothing_and_says_so() {
    let here = Disk::new("here");
    let nas = Disk::new("nas");
    here.file("/dl/invoice.pdf", INVOICE, 1).await;
    nas.file("/a/invoice.pdf", INVOICE, 2).await;
    let stop = CancellationToken::new();
    stop.cancel();

    let tally = confirm(
        &original(&here, "/dl/invoice.pdf", INVOICE.len() as u64),
        vec![candidate(&nas, "/a/invoice.pdf")],
        &mut Allowance::new(BYTE_ALLOWANCE),
        &runtime(),
        &stop,
    )
    .await;

    assert_eq!(tally.not_checked, 1, "a stop is unproven, never a verdict");
    assert!(tally.copies.is_empty());
}

#[tokio::test]
async fn past_the_per_file_cap_a_candidate_is_not_checked() {
    let here = Disk::new("here");
    let nas = Disk::new("nas");
    here.file("/dl/invoice.pdf", INVOICE, 1).await;
    let mut candidates = Vec::new();
    for n in 0..=COMPARES_PER_FILE {
        let path = format!("/a/{n}.pdf");
        nas.file(&path, INVOICE, 2).await;
        candidates.push(candidate(&nas, &path));
    }

    let tally = prove(
        &original(&here, "/dl/invoice.pdf", INVOICE.len() as u64),
        candidates,
        &mut Allowance::new(BYTE_ALLOWANCE),
    )
    .await;

    assert_eq!(tally.copies.len(), COMPARES_PER_FILE);
    assert_eq!(tally.not_checked, 1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_the_file_is_no_copy() {
    let dir = TestDir::new("find-copies-link");
    let file = dir.join("invoice.pdf");
    let link = dir.join("invoice-link.pdf");
    std::fs::write(&file, INVOICE).expect("the file");
    std::os::unix::fs::symlink(&file, &link).expect("the link");
    let volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder("Local", &*dir, crate::volume_host::host()));
    let at = |path: &std::path::Path| app(&path.to_string_lossy());
    let original = Original {
        volume: Arc::clone(&volume),
        path: at(&file),
        size: INVOICE.len() as u64,
    };
    let link_candidate = Candidate {
        location: Location {
            volume_id: "local".to_string(),
            path: link.to_string_lossy().into_owned(),
        },
        volume,
        path: at(&link),
    };

    let tally = prove(&original, vec![link_candidate], &mut Allowance::new(BYTE_ALLOWANCE)).await;

    assert_eq!(tally, Tally::default(), "a link is neither a copy nor a count");
}

fn fact(id: &str, live: bool, index: IndexSources) -> VolumeFact {
    VolumeFact {
        id: id.to_string(),
        name: format!("{id} name"),
        kind: crate::tools::resources::volumes::VolumeKind::Local,
        root: format!("/{id}"),
        live,
        connection_state: None,
        earlier_roots: Vec::new(),
        index,
        share: None,
    }
}

#[test]
fn everywhere_is_each_connected_index_once_and_names_every_volume_it_skips() {
    let indexed = |id: &str| IndexSources {
        live: true,
        stored: true,
        ..IndexSources::none(id)
    };
    let facts = VolumeFacts {
        volumes: vec![
            fact("root", true, indexed("root")),
            // A cloud drive lives in the boot disk's index: searched once, with it.
            fact("cloud", true, indexed("root")),
            fact("nas", true, indexed("nas")),
            fact("phone", true, IndexSources::none("phone")),
            fact("usb", false, indexed("usb")),
        ],
        mount_areas: Vec::new(),
    };

    let (areas, skipped) = areas_everywhere(&facts);

    let searched: Vec<&str> = areas.iter().map(|a| a.index_volume_id.as_str()).collect();
    assert_eq!(searched, ["root", "nas"]);
    assert_eq!(areas[0].name, "root name");
    let skipped: Vec<(&str, &str)> = skipped.iter().map(|s| (s.volume_id.as_str(), s.reason)).collect();
    assert_eq!(skipped, [("phone", "notIndexed"), ("usb", "notConnected")]);
}

#[test]
fn the_size_search_asks_for_files_of_exactly_that_size_outside_recycle_folders() {
    let area = Area {
        index_volume_id: "nas".to_string(),
        name: "NAS".to_string(),
        include_paths: Some(vec!["/Volumes/nas/archive".to_string()]),
    };

    let query = size_query(1234, &area);

    assert_eq!((query.min_size, query.max_size), (Some(1234), Some(1234)));
    assert_eq!(query.is_directory, Some(false));
    assert_eq!(query.exclude_system_dirs, Some(true), "the system tier holds .Trash");
    let excluded = query.exclude_dir_names.expect("recycle folders");
    assert!(excluded.iter().any(|name| name == "@Recycle"));
    assert_eq!(query.include_paths, area.include_paths);
}
