//! Holds the RAR reader to the goldens: every RAR 5 and RAR 4 fixture lists exactly like
//! its golden (paths after sanitizing, kinds, sizes, mtimes, modes, encryption),
//! every entry this reader can serve reads byte-identical to the golden's
//! SHA-256, and every entry it can't refuses typed.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use jiff::tz::TimeZone;

use super::super::error::ArchiveError;
use super::super::format::ArchiveFormat;
use super::super::index::ArchiveIndex;
use super::super::links::LinkPointsAt;
use super::super::name::{SanitizedName, sanitize_entry_name};
use super::super::source::ArchiveByteSource;
use super::golden::{
    FixtureFile, Golden, GoldenEntry, GoldenSize, all_goldens, error_kind, fixture_source, sha256_hex,
};

/// Header-encrypted archives, which need the password just to list: without it
/// they refuse `Encrypted` (the browse prompt), with a wrong one
/// `WrongPassword`, and with the golden's they list like any other.
const HEADER_ENCRYPTED: &[&str] = &[
    "cmdr4_header_encrypted.rar",
    "cmdr4_volumes_header_encrypted.part1.rar",
    "cmdr5_header_encrypted.rar",
    "cmdr5_volumes_header_encrypted.part1.rar",
    "rar4_encrypted_filenames.rar",
    "rar5_encrypted_filenames.rar",
    "rar_encryption_header.rar",
];

/// Opens a golden's fixture the way the app would, with the golden's password,
/// reading RAR 4's DOS times in UTC, the zone the goldens record them in.
fn parse(golden: &Golden) -> (Result<ArchiveIndex, ArchiveError>, Arc<dyn ArchiveByteSource>) {
    parse_with(golden, golden.password.as_deref())
}

fn parse_with(
    golden: &Golden,
    password: Option<&str>,
) -> (Result<ArchiveIndex, ArchiveError>, Arc<dyn ArchiveByteSource>) {
    let source = fixture_source(&golden.fixture);
    let parsed =
        super::parse_in(source.as_ref(), &golden.fixture, &TimeZone::UTC, password).and_then(ArchiveIndex::from_rar);
    (parsed, source)
}

/// The app's own entry point agrees with the zone-injected one above, apart from
/// the zone.
#[test]
fn the_app_entry_point_parses_like_the_test_one() {
    for name in ["cmdr5_basic.rar", "cmdr4_stored.rar"] {
        let source = fixture_source(name);
        let app = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Rar, None).expect("parse");
        let test = parse(&golden_named(name)).0.expect("parse");
        assert_eq!(index_paths(&app), index_paths(&test), "{name}");
    }
}

/// The golden's entries keyed by sanitized path, the later of two duplicates
/// winning (as the tree keeps it), plus the raw names the sanitizer refuses.
fn expected_tree(golden: &Golden) -> (BTreeMap<String, GoldenEntry>, BTreeSet<String>) {
    let mut kept = BTreeMap::new();
    let mut quarantined = BTreeSet::new();
    for entry in &golden.entries {
        match sanitize_entry_name(&entry.path) {
            SanitizedName::Accepted(path) => {
                kept.insert(path, entry.clone());
            }
            SanitizedName::Quarantined(_) => {
                quarantined.insert(entry.path.clone());
            }
        }
    }
    (kept, quarantined)
}

/// Every node the index holds, by path.
fn index_paths(index: &ArchiveIndex) -> Vec<String> {
    let mut out = Vec::new();
    let mut pending = vec![String::new()];
    while let Some(dir) = pending.pop() {
        for node in index.list(&dir).unwrap_or_default() {
            if node.is_dir {
                pending.push(node.path.clone());
            }
            out.push(node.path);
        }
    }
    out
}

async fn read_all(
    index: &ArchiveIndex,
    source: Arc<dyn ArchiveByteSource>,
    path: &str,
    password: Option<&str>,
) -> Result<Vec<u8>, ArchiveError> {
    let mut reader = index.open_read(path, source, password, &Runtime::current())?;
    let mut out = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

#[test]
fn every_rar_fixture_lists_exactly_like_its_golden() {
    let mut listed = BTreeMap::<String, usize>::new();
    let mut failures = Vec::new();
    for golden in all_goldens() {
        let checked = std::panic::catch_unwind(|| check_listing(&golden));
        match checked {
            Ok(true) => *listed.entry(golden.format.clone()).or_default() += 1,
            Ok(false) => {}
            Err(panic) => failures.push(
                panic
                    .downcast_ref::<String>()
                    .cloned()
                    .unwrap_or_else(|| golden.fixture.clone()),
            ),
        }
    }
    assert!(
        failures.is_empty(),
        "{} fixtures differ from their goldens:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // 69 RAR 5 sets: 54 list (three header-encrypted, five multi-volume) and 15
    // must fail as a whole. 35 RAR 4 sets: 30 list (four header-encrypted, three
    // multi-volume) and five must fail as a whole.
    let count = |format: &str| listed.get(format).copied().unwrap_or(0);
    assert_eq!(count("rar5"), 54, "RAR 5 fixtures listed exactly like their golden");
    assert_eq!(count("rar4"), 30, "RAR 4 fixtures listed exactly like their golden");
}

/// Checks one golden's listing; `false` when the archive is meant to refuse.
fn check_listing(golden: &Golden) -> bool {
    {
        let (parsed, _) = parse(golden);
        let fixture = &golden.fixture;
        if let Some(want) = &golden.error {
            let err = parsed.expect_err(fixture);
            assert_eq!(error_kind(&err), want, "{fixture}: {err}");
            return false;
        }
        if HEADER_ENCRYPTED.contains(&fixture.as_str()) {
            let locked = parse_with(golden, None).0.err();
            assert!(matches!(locked, Some(ArchiveError::Encrypted)), "{fixture}: {locked:?}");
            let wrong = parse_with(golden, Some("not_the_password")).0.err();
            assert!(
                matches!(wrong, Some(ArchiveError::WrongPassword)),
                "{fixture}: {wrong:?}"
            );
        }
        let index = parsed.unwrap_or_else(|e| panic!("{fixture}: {e}"));
        // libarchive's hostile `rar_invalid1` has no end.
        assert_eq!(index.ends_early(), fixture == "rar_invalid1.rar", "{fixture} is whole");
        let (expected, quarantined) = expected_tree(golden);

        for path in index_paths(&index) {
            let node = index.get(&path).expect("listed node");
            let Some(want) = expected.get(&path) else {
                // A directory the tree synthesized from deeper paths.
                assert!(node.is_dir, "{fixture}: {path} isn't in the golden");
                continue;
            };
            assert_eq!(node.is_dir, want.is_dir, "{fixture}: {path} is_dir");
            assert_eq!(node.is_symlink, want.is_symlink, "{fixture}: {path} is_symlink");
            assert_eq!(node.encrypted, want.encrypted, "{fixture}: {path} encrypted");
            assert_eq!(node.modified, want.mtime, "{fixture}: {path} mtime");
            if !want.is_dir {
                // Directory modes aren't carried by the tree (it synthesizes
                // most of its directories).
                // A recorded `0o000` reads as "no mode", as tar and 7z read
                // it: no one means to extract a file nobody can open.
                let want_mode = want.mode.filter(|bits| *bits != 0);
                assert_eq!(node.mode, want_mode, "{fixture}: {path} mode");
            }
            match want.size {
                // A symlink lists its target's length where that's its data (RAR 4).
                GoldenSize::Known(size) if want.is_symlink => {
                    assert!(
                        [Some(0), Some(size)].contains(&node.size),
                        "{fixture}: {path} size {:?}",
                        node.size
                    );
                }
                _ if want.is_symlink => assert_eq!(node.size, Some(0), "{fixture}: {path} size"),
                GoldenSize::Known(size) => assert_eq!(node.size, Some(size), "{fixture}: {path} size"),
                // Unknown lists as unknown, ❌ never a made-up zero.
                GoldenSize::Unknown => assert_eq!(node.size, None, "{fixture}: {path} size"),
                GoldenSize::Absent => assert_eq!(node.size, None, "{fixture}: {path} size"),
            }
        }
        // Every golden entry is in the tree, a multi-volume set's later parts'
        // included.
        for (path, want) in &expected {
            assert!(
                index.get(path).is_some_and(|n| n.is_dir == want.is_dir),
                "{fixture}: {path}"
            );
        }
        // Without any one of its later parts, a set refuses whole, naming it.
        for missing in golden.volumes.iter().skip(1) {
            let source = FixtureFile::new(fixture, &[missing]);
            let err = super::parse_in(&source, fixture, &TimeZone::UTC, golden.password.as_deref()).err();
            assert_eq!(
                err,
                Some(ArchiveError::MissingVolume(missing.clone())),
                "{fixture} without {missing}"
            );
        }
        let refused: BTreeSet<String> = index.quarantined().iter().map(|(name, _)| name.clone()).collect();
        assert_eq!(refused, quarantined, "{fixture}: quarantined names");
        true
    }
}

// The three per-entry checks below (reads, password prompts, one-pass copies)
// decode and decrypt every fixture, seconds of work in an unoptimized build, so
// each runs as `CHUNKS` tests that nextest runs in parallel, chunk `k` taking
// every golden whose sorted position is `k` modulo `CHUNKS`: a new fixture
// always lands in some chunk, and `the_chunks_cover_every_residue` keeps the
// macro's list complete. What the old single loops counted (entries verified,
// prompts checked, archives copied) is now predicted from the goldens: each
// chunk asserts every fixture behaves as its golden says, and
// `the_goldens_keep_their_coverage_floors` holds the predictions to the floors.

/// The goldens one chunk checks.
fn goldens_in_chunk(chunk: usize) -> impl Iterator<Item = Golden> {
    all_goldens()
        .into_iter()
        .enumerate()
        .filter(move |(at, _)| at % CHUNKS == chunk)
        .map(|(_, golden)| golden)
}

macro_rules! chunked {
    ($($name:ident = $chunk:literal),* $(,)?) => {
        /// How many tests each per-entry check is spread over.
        const CHUNKS: usize = [$($chunk),*].len();
        /// The chunk numbers the tests below run, as the macro was given them.
        const CHUNK_IDS: &[usize] = &[$($chunk),*];

        mod reads {
            $(#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn $name() {
                for golden in super::goldens_in_chunk($chunk) {
                    super::check_reads(&golden).await;
                }
            })*
        }
        mod password_prompts {
            $(#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn $name() {
                for golden in super::goldens_in_chunk($chunk) {
                    super::check_password_prompts(&golden).await;
                }
            })*
        }
        mod one_pass_copies {
            $(#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn $name() {
                for golden in super::goldens_in_chunk($chunk) {
                    super::check_one_pass_copy(&golden).await;
                }
            })*
        }
    };
}

chunked!(
    chunk_0 = 0,
    chunk_1 = 1,
    chunk_2 = 2,
    chunk_3 = 3,
    chunk_4 = 4,
    chunk_5 = 5,
    chunk_6 = 6,
    chunk_7 = 7,
    chunk_8 = 8,
    chunk_9 = 9,
    chunk_10 = 10,
    chunk_11 = 11,
);

/// Every residue modulo `CHUNKS` has its test, so no golden goes unchecked.
#[test]
fn the_chunks_cover_every_residue() {
    let ids: BTreeSet<usize> = CHUNK_IDS.iter().copied().collect();
    assert_eq!(
        ids,
        (0..CHUNKS).collect(),
        "chunk numbers must be 0..{CHUNKS}, each once"
    );
    let checked: usize = (0..CHUNKS).map(|chunk| goldens_in_chunk(chunk).count()).sum();
    assert_eq!(checked, all_goldens().len());
}

/// The golden's files a read can be asked for: what's kept in the tree, apart
/// from directories and symlinks.
fn served_files(golden: &Golden) -> Vec<(String, GoldenEntry)> {
    let (expected, _) = expected_tree(golden);
    expected
        .into_iter()
        .filter(|(_, want)| !want.is_dir && !want.is_symlink)
        .collect()
}

/// A golden's fixture parsed with its password; `None` for an archive the
/// golden says refuses whole (`every_rar_fixture_lists_exactly_like_its_golden`
/// holds it to that refusal).
fn parse_listable(golden: &Golden) -> Option<(ArchiveIndex, Arc<dyn ArchiveByteSource>)> {
    if golden.error.is_some() {
        return None;
    }
    let (parsed, source) = parse(golden);
    Some((parsed.unwrap_or_else(|e| panic!("{}: {e}", golden.fixture)), source))
}

/// Whether the golden says a one-pass copy of the whole archive delivers: every
/// file reads, and each has a known size (an unknown one's length a one-pass
/// write can't declare).
fn copies_whole(golden: &Golden) -> bool {
    served_files(golden)
        .iter()
        .all(|(_, want)| want.error.is_none() && matches!(want.size, GoldenSize::Known(_)))
}

/// Whether the golden's archive has encrypted entries and the password to them.
fn has_password_prompts(golden: &Golden) -> bool {
    golden.password.is_some() && golden.entries.iter().any(|e| e.encrypted)
}

/// The coverage the per-entry checks prove, counted from the goldens. Each
/// chunk asserts every fixture behaves as its golden says, so these are what
/// they verify. Floors that only rise: every entry a later reader learns to
/// serve moves from refused to verified.
#[test]
fn the_goldens_keep_their_coverage_floors() {
    let listable: Vec<Golden> = all_goldens().into_iter().filter(|g| g.error.is_none()).collect();
    let files = |golden: &Golden| served_files(golden).into_iter();
    let verified = listable
        .iter()
        .flat_map(files)
        .filter(|(_, w)| w.error.is_none())
        .count();
    let refused = listable
        .iter()
        .flat_map(files)
        .filter(|(_, w)| w.error.is_some())
        .count();
    assert!(
        verified >= VERIFIED_FLOOR,
        "read byte-identical: {verified} (refused typed: {refused})"
    );
    let prompts = listable
        .iter()
        .filter(|g| has_password_prompts(g))
        .flat_map(files)
        .filter(|(_, w)| w.encrypted)
        .count();
    assert!(prompts >= 30, "encrypted entries checked: {prompts}");
    let copied = listable.iter().filter(|g| copies_whole(g)).count();
    assert!(copied >= 71, "archives copied out whole: {copied}");
}

/// Every readable entry reads byte-identical to its golden, and the rest refuse
/// typed, as the golden names it.
async fn check_reads(golden: &Golden) {
    let fixture = &golden.fixture;
    let Some((index, source)) = parse_listable(golden) else {
        return;
    };
    for (path, want) in served_files(golden) {
        assert!(index.get(&path).is_some(), "{fixture}: {path} isn't in the tree");
        match read_all(&index, Arc::clone(&source), &path, golden.password.as_deref()).await {
            Ok(bytes) => {
                assert_eq!(want.error, None, "{fixture}: {path} read, but the golden says it fails");
                let sha = want.sha256.as_deref().expect("a readable entry has content");
                assert_eq!(sha256_hex(&bytes), sha, "{fixture}: {path} content");
            }
            Err(err) => {
                let as_golden = want.error.as_deref() == Some(error_kind(&err));
                assert!(as_golden, "{fixture}: {path} refused {err:?}");
            }
        }
    }
}

/// Every encrypted entry the golden password reads asks for the password
/// without one (`Encrypted`, the prompt) and refuses a wrong one
/// (`WrongPassword`, the retry), through a single read and a folder copy
/// alike. An entry the golden refuses with its own password keeps that
/// refusal: a cap or a cipher never turns into a prompt.
async fn check_password_prompts(golden: &Golden) {
    let fixture = &golden.fixture;
    if !has_password_prompts(golden) {
        return;
    }
    let Some((index, source)) = parse_listable(golden) else {
        return;
    };
    for (path, want) in served_files(golden) {
        if !want.encrypted {
            continue;
        }
        assert!(index.get(&path).is_some(), "{fixture}: {path} isn't in the tree");
        let refusal = |err: ArchiveError, fallback: &str| match want.error.as_deref() {
            Some(kind @ ("TooLarge" | "Unsupported")) => (error_kind(&err) == kind, err),
            _ => (error_kind(&err) == fallback, err),
        };
        let none = read_all(&index, Arc::clone(&source), &path, None)
            .await
            .expect_err(&path);
        let (ok, err) = refusal(none, "Encrypted");
        assert!(ok, "{fixture}: {path} with no password: {err:?}");
        let wrong = read_all(&index, Arc::clone(&source), &path, Some("not_the_password"))
            .await
            .expect_err(&path);
        let (ok, err) = refusal(wrong, "WrongPassword");
        assert!(ok, "{fixture}: {path} with a wrong password: {err:?}");
    }
    let none = extract_all(&index, Arc::clone(&source), "", None)
        .await
        .expect_err(fixture);
    assert!(
        matches!(none, ArchiveError::Encrypted | ArchiveError::TooLarge(_)),
        "{fixture}: a folder copy with no password: {none:?}"
    );
    let wrong = extract_all(&index, source, "", Some("not_the_password"))
        .await
        .expect_err(fixture);
    assert!(
        matches!(wrong, ArchiveError::WrongPassword | ArchiveError::TooLarge(_)),
        "{fixture}: a folder copy with a wrong password: {wrong:?}"
    );
}

/// Entries read byte-identical today, RAR 5 and RAR 4 together.
const VERIFIED_FLOOR: usize = 216;

/// The one-pass route agrees with single reads on every fixture: a whole-archive
/// folder copy delivers each servable file byte-identical to its golden, or, when
/// the archive holds a file it can't serve (or one of unknown size, whose length
/// a one-pass write can't declare: the copy reads that one alone), fails typed
/// before delivering any.
async fn check_one_pass_copy(golden: &Golden) {
    let fixture = &golden.fixture;
    let Some((index, source)) = parse_listable(golden) else {
        return;
    };
    let (expected, _) = expected_tree(golden);
    let mut all_servable = true;
    for (path, _) in served_files(golden) {
        assert!(index.get(&path).is_some(), "{fixture}: {path} isn't in the tree");
        let read = read_all(&index, Arc::clone(&source), &path, golden.password.as_deref()).await;
        all_servable &= read.is_ok() && index.get(&path).is_some_and(|node| node.size.is_some());
    }
    assert_eq!(
        all_servable,
        copies_whole(golden),
        "{fixture}: servable as the golden says"
    );
    match extract_all(&index, source, "", golden.password.as_deref()).await {
        Ok(members) => {
            assert!(all_servable, "{fixture}: a one-pass copy served what a read refuses");
            for (path, bytes) in members {
                let want = &expected[&path];
                assert_eq!(
                    want.sha256.as_deref(),
                    Some(sha256_hex(&bytes).as_str()),
                    "{fixture}: {path}"
                );
            }
        }
        Err(err) => {
            assert!(!all_servable, "{fixture}: the one-pass copy refused {err:?}");
            assert!(
                !matches!(err, ArchiveError::Io { .. } | ArchiveError::NotFound(_)),
                "{fixture}: {err:?}"
            );
        }
    }
}

/// The duplicate-name fixture serves the LATER entry, the one the tree keeps,
/// through a single read and a folder copy alike.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_duplicated_name_serves_the_later_entry_through_both_routes() {
    let golden = all_goldens()
        .into_iter()
        .find(|g| g.fixture == "patched5_duplicate.rar")
        .expect("the duplicate fixture");
    let later = golden
        .entries
        .iter()
        .rfind(|e| e.path == "dups/one.txt")
        .expect("later");
    let earlier = golden
        .entries
        .iter()
        .find(|e| e.path == "dups/one.txt")
        .expect("earlier");
    assert_ne!(later.sha256, earlier.sha256, "the fixture's two entries differ");
    let (index, source) = parse(&golden);
    let index = index.expect("parse");

    let single = read_all(&index, Arc::clone(&source), "dups/one.txt", None)
        .await
        .expect("read");
    assert_eq!(Some(sha256_hex(&single)), later.sha256);

    let mut extract = index.open_subtree_extract("dups", source, None, &Runtime::current());
    let member = extract.next_member().await.expect("member").expect("one member");
    assert_eq!(member.inner_path, "dups/one.txt");
    let mut bytes = Vec::new();
    while let Some(chunk) = extract.next_chunk().await.expect("chunk") {
        bytes.extend_from_slice(&chunk);
    }
    assert_eq!(Some(sha256_hex(&bytes)), later.sha256);
    assert!(extract.next_member().await.expect("end").is_none(), "served once");
}

/// Every committed golden is byte for byte what the oracle would write for it,
/// formatter layout included, so a regenerate over an unchanged tree is a no-op.
#[test]
fn every_golden_is_laid_out_the_way_the_oracle_writes_it() {
    let dir = std::path::Path::new(super::golden::FIXTURE_DIR);
    for entry in cmdr_fs::dir_read::read_dir(dir).expect("fixture dir") {
        let path = entry.expect("dir entry").path();
        if !path.to_string_lossy().ends_with(".expected.json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read golden");
        let value: serde_json::Value = serde_json::from_str(&text).expect("parse golden");
        assert_eq!(super::golden::golden_text(&value), text, "{}", path.display());
    }
}

/// The `rar_headers` fuzz body holds its property on every real archive, RAR 5
/// and RAR 4: what the fuzzer mutates starts from inputs that pass.
#[test]
fn the_fuzz_body_holds_on_every_fixture() {
    for golden in all_goldens() {
        crate::fuzzing::rar_headers(&super::golden::fixture_bytes(&golden.fixture));
    }
}

fn golden_named(fixture: &str) -> Golden {
    all_goldens()
        .into_iter()
        .find(|g| g.fixture == fixture)
        .unwrap_or_else(|| panic!("no golden for {fixture}"))
}

/// Every member of a one-pass extract, as `(path, content)` in delivery order.
async fn extract_all(
    index: &ArchiveIndex,
    source: Arc<dyn ArchiveByteSource>,
    root: &str,
    password: Option<&str>,
) -> Result<Vec<(String, Vec<u8>)>, ArchiveError> {
    let mut extract = index.open_subtree_extract(root, source, password, &Runtime::current());
    let mut out = Vec::new();
    while let Some(member) = extract.next_member().await? {
        let mut bytes = Vec::new();
        while let Some(chunk) = extract.next_chunk().await? {
            bytes.extend_from_slice(&chunk);
        }
        out.push((member.inner_path, bytes));
    }
    Ok(out)
}

/// A folder copy serves a hard link after the pass, with its target's bytes,
/// and leaves a symlink to its target.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_copy_serves_links_after_the_pass() {
    let golden = golden_named("cmdr5_links.rar");
    let (index, source) = parse(&golden);
    let members = extract_all(&index.expect("parse"), source, "links", None)
        .await
        .expect("extract");
    let order: Vec<&str> = members.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(order, ["links/aaaa.txt", "links/zzzz.txt", "links/hard.txt"]);
    let content = |path: &str| members.iter().find(|(p, _)| p == path).map(|(_, b)| sha256_hex(b));
    let target = golden
        .entries
        .iter()
        .find(|e| e.path == "links/aaaa.txt")
        .expect("target");
    assert_eq!(content("links/hard.txt"), target.sha256);
}

/// Every link of every fixture points where the tools that wrote or read it say.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_rar_link_points_where_its_golden_says() {
    let mut checked = 0;
    for golden in all_goldens() {
        let fixture = &golden.fixture;
        let Some((index, source)) = parse_listable(&golden) else {
            continue;
        };
        let (expected, _) = expected_tree(&golden);
        for (path, want) in expected.iter().filter(|(_, want)| want.is_symlink) {
            let target = index
                .link_target(
                    path,
                    Arc::clone(&source),
                    golden.password.as_deref(),
                    &Runtime::current(),
                )
                .await
                .unwrap_or_else(|e| panic!("{fixture}: {path}: {e}"));
            let Some(LinkPointsAt::Target(target)) = target else {
                panic!("{fixture}: {path} is unreadable");
            };
            if let Some(want) = &want.symlink_target {
                assert_eq!(&*target, want, "{fixture}: {path}");
                checked += 1;
            }
        }
    }
    assert!(checked > 0, "the goldens name targets");
}

/// A folder holding a member this reader can't serve (here an ARM-filtered
/// binary, the last of a solid group spread over four parts whose other members
/// read fine) fails typed before any member is delivered, ❌ never by skipping it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_copy_with_an_unservable_member_fails_typed_up_front() {
    let golden = golden_named("rar5_multiarchive_solid.part01.rar");
    let (index, source) = parse(&golden);
    let index = index.expect("parse");
    assert!(read_all(&index, Arc::clone(&source), "test6.bin", None).await.is_ok());
    let err = extract_all(&index, source, "", None)
        .await
        .expect_err("an ARM-filtered member");
    assert!(matches!(err, ArchiveError::Unsupported(_)), "{err:?}");
}
