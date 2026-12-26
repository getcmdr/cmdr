//! `find_copies`' proof: which candidates are copies, which only share a size, which couldn't be
//! read, and which the budgets left unchecked. Over in-memory volumes (the sync cells' rig) and a
//! real folder for the link rule. The index's half is the search's own, pinned there.

use std::sync::Arc;

use cmdr_agent_tools::IndexVolumeFact;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::{TestDir, test_volume_id};
use cmdr_fs::volume::Volume;
use cmdr_index::Freshness;
use cmdr_local::LocalVolume;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::sync::test_support::{Disk, app};
use cmdr_agent_tools::place::{IndexSources, VolumeFact};
use cmdr_agent_tools::place::{LocationInput, VolumeFacts};
use cmdr_fs::location::Location;
use cmdr_fs::rt::Runtime as FsRuntime;
use cmdr_tools::testing::actions::find_copies::answer::{FileAnswer, Standing, shape};
use cmdr_tools::testing::actions::find_copies::distinct::CopyRow;
use cmdr_tools::testing::actions::find_copies::*;
use cmdr_tools::testing::actions::same_file::Place;
use cmdr_tools::testing::resources::volumes::VolumeKind;
use serde_json::Value;

#[allow(
    clippy::disallowed_methods,
    reason = "a test runs on tokio's runtime; the tool hands the real pass the sync runtime"
)]
fn runtime() -> FsRuntime {
    tokio::runtime::Handle::current()
}

fn original(disk: &Disk, path: &str, size: u64) -> Original {
    Original {
        place: candidate(disk, path),
        size,
    }
}

fn candidate(disk: &Disk, path: &str) -> Place {
    let location = Location {
        volume_id: test_volume_id(&disk.id),
        path: path.to_string(),
    };
    Place::new(location, Arc::clone(&disk.volume) as Arc<dyn Volume>, app(path))
}

/// A copy that's one file at one path.
fn copy_at(location: Location) -> CopyRow {
    CopyRow {
        location,
        same_file: Vec::new(),
        maybe_same_file: Vec::new(),
    }
}

async fn prove(original: &Original, candidates: Vec<Place>, allowance: &mut Allowance) -> Tally {
    prove_among(&VolumeFacts::default(), original, candidates, allowance).await
}

async fn prove_among(
    facts: &VolumeFacts,
    original: &Original,
    candidates: Vec<Place>,
    allowance: &mut Allowance,
) -> Tally {
    confirm(
        facts,
        original,
        candidates,
        allowance,
        &runtime(),
        &CancellationToken::new(),
    )
    .await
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
            copies: vec![copy_at(Location {
                volume_id: test_volume_id(&nas.id),
                path: "/archive/invoice.pdf".to_string(),
            })],
            same_size_different: 1,
            ..Tally::default()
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
        &VolumeFacts::default(),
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
    let at = |path: &std::path::Path| {
        let location = Location {
            volume_id: test_volume_id("local"),
            path: path.to_string_lossy().into_owned(),
        };
        let path = app(&location.path);
        Place::new(location, Arc::clone(&volume), path)
    };
    let original = Original {
        place: at(&file),
        size: INVOICE.len() as u64,
    };
    let link_candidate = at(&link);

    let tally = prove(&original, vec![link_candidate], &mut Allowance::new(BYTE_ALLOWANCE)).await;

    assert_eq!(tally, Tally::default(), "a link is neither a copy nor a count");
}

/// A folder on this machine's disk, registered as a volume of its own.
struct Folder {
    id: String,
    dir: TestDir,
}

impl Folder {
    fn new(tag: &str) -> Self {
        let id = format!("find-copies-{tag}-{}", uuid::Uuid::new_v4());
        let dir = TestDir::new(&id);
        let volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(&*id, &*dir, crate::volume_host::host()));
        crate::volume_registry::get_volume_manager().register(&test_volume_id(&id), volume);
        Self { id, dir }
    }

    /// The app path of `name` in the folder, whether or not it exists.
    fn path(&self, name: &str) -> String {
        let path = AppPathBuf::from_native(&self.dir.join(name)).expect("an app path");
        path.wire().into_owned()
    }

    fn write(&self, name: &str, bytes: &[u8]) -> String {
        std::fs::write(self.dir.join(name), bytes).expect("a file");
        self.path(name)
    }

    fn fact(&self) -> VolumeFact {
        VolumeFact {
            root: self.path("x").trim_end_matches("/x").to_string(),
            ..fact(&self.id, true, IndexSources::none(&test_volume_id(&self.id)))
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        crate::volume_registry::get_volume_manager().unregister(&self.id);
    }
}

/// The tool's answer for `asked`, with `rows` standing in for what the index search found.
async fn answer_for(volumes: Vec<VolumeFact>, asked: &str, rows: Vec<String>) -> Value {
    let facts = VolumeFacts {
        volumes,
        mount_areas: Vec::new(),
    };
    let (runtime, stop) = (runtime(), CancellationToken::new());
    let mut run = Run {
        facts: &facts,
        areas: &[],
        runtime: &runtime,
        stop: &stop,
        allowance: Allowance::new(BYTE_ALLOWANCE),
        skipped: Vec::new(),
        standings: Vec::new(),
    };
    let input = LocationInput {
        volume_id: None,
        path: asked.to_string(),
    };
    let answer = match place_original(&facts, &input).await {
        Ok(original) => run.prove(&input, &original, rows, 0).await,
        Err(answer) => *answer,
    };
    serde_json::to_value(answer).expect("an answer")
}

#[cfg(target_os = "macos")]
const COMPOSED: &str = "caf\u{e9}.jpg";
#[cfg(target_os = "macos")]
const DECOMPOSED: &str = "cafe\u{301}.jpg";

/// Observed 2026-12-21: 8 of 88 files, every one with an accented name, came back as their own
/// copy. The disk's listing held one Unicode form and the question the other.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_file_asked_in_another_unicode_form_is_not_its_own_copy() {
    let disk = Folder::new("form");
    let stored = disk.write(DECOMPOSED, INVOICE);
    let asked = disk.path(COMPOSED);
    assert_ne!(stored, asked, "two spellings");

    let answer = answer_for(vec![disk.fact()], &asked, vec![stored]).await;

    assert_eq!(answer["status"], "checked");
    assert_eq!(answer["copies"], json!([]), "{answer}");
}

#[tokio::test]
async fn the_original_among_the_rows_is_no_copy_and_no_count() {
    let disk = Folder::new("itself");
    let asked = disk.write("invoice.pdf", INVOICE);
    let copy = disk.write("invoice (1).pdf", INVOICE);

    let answer = answer_for(vec![disk.fact()], &asked, vec![asked.clone(), copy.clone()]).await;

    assert_eq!(answer["copies"], json!([{ "volumeId": disk.id, "path": copy }]));
    assert!(answer.get("sameFile").is_none(), "{answer}");
}

/// Two names of one node hold one set of bytes: trashing either backs nothing up.
#[tokio::test]
async fn a_hard_link_is_the_same_file_and_never_a_copy() {
    let disk = Folder::new("hard-link");
    let asked = disk.write("invoice.pdf", INVOICE);
    std::fs::hard_link(disk.dir.join("invoice.pdf"), disk.dir.join("linked.pdf")).expect("a hard link");
    let linked = disk.path("linked.pdf");

    let answer = answer_for(vec![disk.fact()], &asked, vec![linked.clone()]).await;

    assert_eq!(answer["copies"], json!([]));
    assert_eq!(answer["sameFile"], json!([{ "volumeId": disk.id, "path": linked }]));
}

/// A real zip holding one entry, `notes.txt`.
fn zip_bytes() -> Vec<u8> {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("notes.txt", zip::write::SimpleFileOptions::default())
        .expect("an entry");
    zip.write_all(INVOICE).expect("its bytes");
    zip.finish().expect("a zip").into_inner()
}

/// A zip (and an Office file is one) is browsed like a folder, but on its disk it's one file
/// with bytes like any other.
#[tokio::test]
async fn an_archive_file_is_proved_by_its_own_bytes() {
    let disk = Folder::new("archive");
    let bytes = zip_bytes();
    let mut near_miss = bytes.clone();
    *near_miss.last_mut().expect("bytes") ^= 1;
    for extension in ["zip", "xlsx"] {
        let asked = disk.write(&format!("export.{extension}"), &bytes);
        let copy = disk.write(&format!("export (1).{extension}"), &bytes);
        let other = disk.write(&format!("other.{extension}"), &near_miss);

        let answer = answer_for(vec![disk.fact()], &asked, vec![copy.clone(), other]).await;

        assert_eq!(answer["status"], "checked", "{answer}");
        assert_eq!(answer["size"], bytes.len());
        assert_eq!(answer["copies"], json!([{ "volumeId": disk.id, "path": copy }]));
        assert_eq!(answer["sameSizeDifferent"], 1);
    }
}

/// A place inside an archive still reads through the archive, and a folder that only looks like
/// one is still a folder.
#[tokio::test]
async fn an_entry_inside_an_archive_is_still_a_file_of_its_own() {
    let disk = Folder::new("inside-archive");
    disk.write("export.zip", &zip_bytes());
    let extracted = disk.write("notes.txt", INVOICE);
    let entry = disk.path("export.zip/notes.txt");

    let answer = answer_for(vec![disk.fact()], &entry, vec![extracted.clone()]).await;
    assert_eq!(
        answer["copies"],
        json!([{ "volumeId": disk.id, "path": extracted }]),
        "{answer}"
    );

    std::fs::create_dir(disk.dir.join("photos.zip")).expect("a folder");
    let folder = answer_for(vec![disk.fact()], &disk.path("photos.zip"), Vec::new()).await;
    assert_eq!(folder["status"], "notAFile");
}

/// A volume that tells names apart by their bytes can hold both forms as two files, and then
/// each is a real copy of the other.
#[tokio::test]
async fn two_files_whose_names_differ_only_in_form_or_case_stay_two_files() {
    let disk = Disk::new("exact-names");
    let volume = || fact_at(&disk.id, "/", IndexSources::none(&test_volume_id(&disk.id)));
    for (asked, other) in [
        ("/form/caf\u{e9}.jpg", "/form/cafe\u{301}.jpg"),
        ("/case/Photo.jpg", "/case/photo.jpg"),
        ("/Album/photo.jpg", "/album/photo.jpg"),
    ] {
        disk.file(asked, INVOICE, 1).await;
        disk.file(other, INVOICE, 1).await;

        let answer = answer_for(vec![volume()], asked, vec![asked.to_string(), other.to_string()]).await;

        assert_eq!(
            answer["copies"],
            json!([{ "volumeId": disk.id, "path": other }]),
            "{asked} and {other}"
        );
    }
}

/// One share mounted at its LAN address and at its VPN address is two volumes with two indexes.
/// The file's own row in the other index proves nothing.
#[tokio::test]
async fn the_same_share_at_another_address_holds_no_copy() {
    let (lan, vpn) = (Disk::new("lan"), Disk::new("vpn"));
    lan.file("/scans/invoice.pdf", INVOICE, 1).await;
    vpn.file("/scans/invoice.pdf", INVOICE, 1).await;
    vpn.file("/backup/invoice.pdf", INVOICE, 1).await;
    let facts = |lan_guid, vpn_guid| VolumeFacts {
        volumes: vec![share_fact(&lan, "/", lan_guid), share_fact(&vpn, "/", vpn_guid)],
        mount_areas: Vec::new(),
    };
    let tally_for = async |facts: VolumeFacts| {
        let rows = ["/scans/invoice.pdf", "/backup/invoice.pdf"].map(|path| candidate(&vpn, path));
        prove_among(
            &facts,
            &original(&lan, "/scans/invoice.pdf", INVOICE.len() as u64),
            rows.into(),
            &mut Allowance::new(BYTE_ALLOWANCE),
        )
        .await
    };
    let row = |path: &str| Location {
        volume_id: test_volume_id(&vpn.id),
        path: path.to_string(),
    };

    let proven = tally_for(facts(Some(BOX), Some(BOX))).await;
    assert_eq!(proven.same_file, [row("/scans/invoice.pdf")]);
    assert_eq!(proven.copies, [copy_at(row("/backup/invoice.pdf"))]);

    let unproven = tally_for(facts(None, None)).await;
    assert_eq!(unproven.maybe_same_file, [row("/scans/invoice.pdf")]);
    assert_eq!(unproven.copies, [copy_at(row("/backup/invoice.pdf"))]);

    let two_boxes = tally_for(facts(Some(BOX), Some(OTHER_BOX))).await;
    assert_eq!(two_boxes.copies.len(), 2, "a mirror on another server is a backup");
}

/// Two hard links to each other are one backup, whichever of its names a row spells.
#[tokio::test]
async fn two_hard_links_of_one_copy_are_one_copy() {
    let disk = Folder::new("linked-copies");
    let asked = disk.write("invoice.pdf", INVOICE);
    let copy = disk.write("copy-a.pdf", INVOICE);
    std::fs::hard_link(disk.dir.join("copy-a.pdf"), disk.dir.join("copy-b.pdf")).expect("a hard link");
    let linked = disk.path("copy-b.pdf");
    let apart = disk.write("copy-c.pdf", INVOICE);

    let rows = vec![linked.clone(), apart.clone(), copy.clone()];
    let answer = answer_for(vec![disk.fact()], &asked, rows).await;

    assert_eq!(
        answer["copies"],
        json!([
            { "volumeId": disk.id, "path": copy, "sameFile": [{ "volumeId": disk.id, "path": linked }] },
            { "volumeId": disk.id, "path": apart },
        ])
    );
    assert_eq!(answer["copyCount"], 2);
}

/// One backup on a NAS reached at two addresses is in two indexes. Counted twice, one of the two
/// reads as spare, and trashing it takes the only backup.
#[tokio::test]
async fn one_backup_at_two_addresses_is_one_copy() {
    let share_disk = |tag: &str, root: &str| {
        let volume = cmdr_fs::volume::InMemoryVolume::new(tag).with_root(root);
        Disk::of(tag, volume.with_held_folders_only())
    };
    let here = Disk::new("here");
    let lan = share_disk("lan", "/Volumes/testshare");
    let vpn = share_disk("vpn", "/Volumes/testshare-1");
    let (on_lan, on_vpn) = ("/Volumes/testshare/a/invoice.pdf", "/Volumes/testshare-1/a/invoice.pdf");
    here.file("/dl/invoice.pdf", INVOICE, 1).await;
    lan.file(on_lan, INVOICE, 1).await;
    vpn.file(on_vpn, INVOICE, 1).await;
    let answer = async |lan_guid, vpn_guid| {
        let facts = vec![
            fact_at(&here.id, "/", IndexSources::none(&test_volume_id(&here.id))),
            share_fact(&lan, "/Volumes/testshare", lan_guid),
            share_fact(&vpn, "/Volumes/testshare-1", vpn_guid),
        ];
        answer_for(facts, "/dl/invoice.pdf", vec![on_vpn.to_string(), on_lan.to_string()]).await
    };
    let other_place = json!([{ "volumeId": vpn.id, "path": on_vpn }]);

    let proven = answer(Some(BOX), Some(BOX)).await;
    assert_eq!(
        proven["copies"],
        json!([{ "volumeId": lan.id, "path": on_lan, "sameFile": other_place }])
    );
    assert_eq!(proven["copyCount"], 1);

    let unproven = answer(None, None).await;
    assert_eq!(
        unproven["copies"],
        json!([{ "volumeId": lan.id, "path": on_lan, "maybeSameFile": other_place }])
    );
    assert_eq!(unproven["copyCount"], 1, "a doubt is no second copy");

    let two_boxes = answer(Some(BOX), Some(OTHER_BOX)).await;
    assert_eq!(two_boxes["copyCount"], 2);
}

/// The NAS lists the asked file at its other address, and a hard link beside it. An OS mount may
/// number files its own way, so only the pair on the second address shows the link is the asked
/// file too.
#[tokio::test]
async fn a_hard_link_to_the_files_other_address_is_no_copy_either() {
    let (lan, vpn) = (Folder::new("lan-mount"), Folder::new("vpn-mount"));
    let asked = lan.write("invoice.pdf", INVOICE);
    let there = vpn.write("invoice.pdf", INVOICE);
    std::fs::hard_link(vpn.dir.join("invoice.pdf"), vpn.dir.join("linked.pdf")).expect("a hard link");
    let linked = vpn.path("linked.pdf");
    let places = json!([
        { "volumeId": vpn.id, "path": there },
        { "volumeId": vpn.id, "path": linked },
    ]);
    for (guid, field) in [(Some(BOX), "sameFile"), (None, "maybeSameFile")] {
        let mount = |folder: &Folder| VolumeFact {
            kind: VolumeKind::Smb,
            share: Some(testshare(guid)),
            ..folder.fact()
        };

        let rows = vec![there.clone(), linked.clone()];
        let answer = answer_for(vec![mount(&lan), mount(&vpn)], &asked, rows).await;

        assert_eq!(answer["copyCount"], 0, "{answer}");
        assert_eq!(answer[field], places, "{answer}");
    }
}

/// Two rows spelling one copy in two Unicode forms.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn one_copy_under_two_spellings_is_one_copy() {
    let disk = Folder::new("spelled-copies");
    let asked = disk.write("invoice.pdf", INVOICE);
    let stored = disk.write(DECOMPOSED, INVOICE);

    let answer = answer_for(vec![disk.fact()], &asked, vec![stored, disk.path(COMPOSED)]).await;

    assert_eq!(answer["copyCount"], 1, "{answer}");
}

const BOX: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
const OTHER_BOX: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

/// A share named `testshare`, its server's GUID learned by a signed-in session.
fn testshare(guid: Option<&str>) -> crate::location::share_identity::ShareIdentity {
    crate::location::share_identity::from_stored(
        guid.map(|guid| (guid, cmdr_network::server_guid::GuidProof::Authenticated)),
        "testshare",
        Some("test_user_1"),
    )
}

/// `disk` as a share named `testshare` at `root`.
fn share_fact(disk: &Disk, root: &str, guid: Option<&str>) -> VolumeFact {
    VolumeFact {
        kind: VolumeKind::Smb,
        share: Some(testshare(guid)),
        ..fact_at(&disk.id, root, IndexSources::none(&test_volume_id(&disk.id)))
    }
}

fn fact_at(id: &str, root: &str, index: IndexSources) -> VolumeFact {
    VolumeFact {
        root: root.to_string(),
        ..fact(id, true, index)
    }
}

fn fact(id: &str, live: bool, index: IndexSources) -> VolumeFact {
    VolumeFact {
        id: test_volume_id(id),
        name: format!("{id} name"),
        kind: VolumeKind::Local,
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
        ..IndexSources::none(&test_volume_id(id))
    };
    let facts = VolumeFacts {
        volumes: vec![
            fact("root", true, indexed("root")),
            // A cloud drive lives in the boot disk's index: searched once, with it.
            fact("cloud", true, indexed("root")),
            fact("nas", true, indexed("nas")),
            fact("phone", true, IndexSources::none(&test_volume_id("phone"))),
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
        index_volume_id: test_volume_id("nas"),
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

/// One checked file with `copies` copies, answered over a boot disk and a NAS whose index stands
/// as given.
fn answer_over(nas: Standing, copies: usize) -> Value {
    let place = |n: usize| {
        copy_at(Location {
            volume_id: test_volume_id("nas"),
            path: format!("/Volumes/testshare/{n}.pdf"),
        })
    };
    let input = LocationInput {
        volume_id: None,
        path: "/dl/invoice.pdf".to_string(),
    };
    let row = FileAnswer {
        copies: Some((0..copies).map(place).collect()),
        copy_count: Some(copies),
        ..FileAnswer::with_status(&input, "checked")
    };
    let area = |id: &str| Area {
        index_volume_id: test_volume_id(id),
        name: format!("{id} name"),
        include_paths: None,
    };
    shape(
        vec![row],
        &[area("root"), area("nas")],
        &[standing(Freshness::Fresh), nas],
        &[],
        Vec::new(),
        None,
    )
    .expect("an answer")
}

fn standing(freshness: Freshness) -> Standing {
    Standing {
        index: IndexVolumeFact {
            enabled: true,
            freshness: Some(freshness),
            signals_lost: false,
            rescans_due: Vec::new(),
        },
        unresolved: Vec::new(),
    }
}

/// Observed 2026-12-21: a copy had sat on a NAS for six days, in a folder its stale index didn't
/// hold. The answer said `copies: []` over a "searched" NAS, and the file was proposed again.
#[test]
fn no_copies_over_a_stale_index_says_it_proves_nothing() {
    let answer = answer_over(standing(Freshness::Stale), 0);

    let coverage = |at: usize| &answer["searched"][at]["coverage"];
    assert_eq!(coverage(0)["indexStatus"], "fresh");
    assert_eq!(coverage(0)["authoritative"], true);
    // `list_dir`'s own block, word for word.
    assert_eq!(
        coverage(1),
        &json!({
            "source": "index",
            "indexStatus": "stale",
            "authoritative": false,
            "note": "The index may have drifted since the last full scan, so treat this as best-effort.",
        })
    );
    let caveat = answer["caveat"].as_str().expect("a caveat");
    assert!(caveat.contains("nas name") && !caveat.contains("root name"), "{caveat}");
}

#[test]
fn the_caveat_is_only_for_an_empty_answer_an_index_cant_vouch_for() {
    let has_caveat = |answer: Value| answer.get("caveat").is_some();
    assert!(!has_caveat(answer_over(standing(Freshness::Fresh), 0)));
    assert!(!has_caveat(answer_over(standing(Freshness::Stale), 1)));
    assert!(has_caveat(answer_over(standing(Freshness::Scanning), 0)));
}

/// A scope folder the index doesn't hold was never looked in, however fresh the volume.
#[test]
fn a_scope_folder_the_index_lacks_is_named_and_vouches_for_nothing() {
    let answer = answer_over(
        Standing {
            unresolved: vec!["/Volumes/testshare/new".to_string()],
            ..standing(Freshness::Fresh)
        },
        0,
    );

    let nas = &answer["searched"][1];
    assert_eq!(nas["unresolvedScopes"], json!(["/Volumes/testshare/new"]));
    assert_eq!(nas["coverage"]["authoritative"], false);
    assert!(answer.get("caveat").is_some());
}

#[test]
fn a_rescan_that_ends_mid_call_doesnt_vouch_for_the_searches_before_it() {
    let status = |freshness| standing(freshness).index;
    let area = whole_nas();
    let mut nas = standing(Freshness::Fresh);
    nas.before_a_search(&area, status(Freshness::Stale));
    nas.before_a_search(&area, status(Freshness::Fresh));
    assert_eq!(nas.index, status(Freshness::Stale));
}

fn whole_nas() -> Area {
    Area {
        index_volume_id: test_volume_id("nas"),
        name: "nas name".to_string(),
        include_paths: None,
    }
}

fn rescan_due(path: &str) -> IndexVolumeFact {
    IndexVolumeFact {
        rescans_due: vec![path.to_string()],
        ..standing(Freshness::Fresh).index
    }
}

/// A fresh index that lost changes can lack the copy made since, so no copies over it proves
/// nothing either (#2152).
#[test]
fn no_copies_over_an_index_that_missed_changes_says_it_proves_nothing() {
    let lost = IndexVolumeFact {
        signals_lost: true,
        ..standing(Freshness::Fresh).index
    };
    for index in [lost, rescan_due("/Volumes/testshare/new")] {
        let answer = answer_over(
            Standing {
                index,
                ..standing(Freshness::Fresh)
            },
            0,
        );
        let coverage = &answer["searched"][1]["coverage"];
        assert_eq!(coverage["authoritative"], false, "{coverage}");
        assert!(coverage["note"].is_string(), "{coverage}");
        assert!(answer.get("caveat").is_some());
    }
}

/// The rescan ended between two searches: the first one still ran over the rows without it. One
/// waiting outside the scope touches neither.
#[test]
fn a_missed_change_stays_with_the_call_only_where_it_looked() {
    let clean = || standing(Freshness::Fresh).index;
    let scoped = Area {
        include_paths: Some(vec!["/Volumes/testshare/invoices".to_string()]),
        ..whole_nas()
    };
    for (waiting, stays) in [
        ("/Volumes/testshare/invoices/2026", true),
        ("/Volumes/testshare/music", false),
    ] {
        let mut nas = standing(Freshness::Fresh);
        nas.before_a_search(&scoped, rescan_due(waiting));
        nas.before_a_search(&scoped, clean());
        assert_eq!(nas.index != clean(), stays, "{waiting}");
    }
}
