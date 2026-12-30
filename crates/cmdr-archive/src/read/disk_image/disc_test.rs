//! Discs, on images `hdiutil makehybrid` and `bsdtar --format iso9660` made (macOS 27.0.1), and
//! on the same ones with a byte or two changed. Each holds `hello.txt`, `empty.bin`, a file with
//! a long name and one with a non-ASCII name, `Folder/{inner.bin,zeros.bin,deep/d.txt}`, and,
//! where the format has links, `link` to `hello.txt` and `escape` to `../../outside`.

use std::io::Read;
use std::sync::Arc;

use cmdr_fs::archive_format::DiskImageKind;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::DiskImageFault;
use flate2::read::GzDecoder;

use super::super::link_target::LinkTarget;
use super::super::raw::TreeLimits;
use super::images::{Counted, Udif, near};
use super::parse;
use super::store::resealed;
use crate::{ArchiveError, ArchiveFormat, ArchiveIndex};

fn unpacked(packed: &[u8]) -> Vec<u8> {
    let mut image = Vec::new();
    GzDecoder::new(packed)
        .read_to_end(&mut image)
        .expect("a fixture unpacks");
    image
}

fn joliet() -> Vec<u8> {
    unpacked(include_bytes!("fixtures/hdiutil-joliet.iso.gz"))
}

fn rock_ridge() -> Vec<u8> {
    unpacked(include_bytes!("fixtures/bsdtar-rockridge.iso.gz"))
}

fn plain() -> Vec<u8> {
    unpacked(include_bytes!("fixtures/bsdtar-plain.iso.gz"))
}

fn squeezed() -> Vec<u8> {
    unpacked(include_bytes!("fixtures/bsdtar-zisofs.iso.gz"))
}

fn udf() -> Vec<u8> {
    unpacked(include_bytes!("fixtures/hdiutil-udf.iso.gz"))
}

fn opened(image: &[u8]) -> ArchiveIndex {
    ArchiveIndex::parse(near(image), ArchiveFormat::DiskImage(DiskImageKind::Iso), None).expect("opens")
}

fn refusal(image: &[u8]) -> ArchiveError {
    parse(near(image), TreeLimits::READER).err().expect("refused")
}

fn fault(error: &ArchiveError) -> Option<DiskImageFault> {
    match error {
        ArchiveError::DiskImage { fault, .. } => Some(*fault),
        _ => None,
    }
}

/// Every path with its size, folders ending in `/`, in order.
fn listed(index: &ArchiveIndex) -> Vec<(String, Option<u64>)> {
    let mut found = Vec::new();
    let mut pending = vec![String::new()];
    while let Some(folder) = pending.pop() {
        for node in index.list(&folder).expect("a folder") {
            if node.is_dir {
                pending.push(node.path.clone());
                found.push((format!("{}/", node.path), None));
            } else {
                found.push((node.path.clone(), node.size));
            }
        }
    }
    found.sort();
    found
}

async fn read(index: &ArchiveIndex, image: &[u8], path: &str) -> Result<Vec<u8>, ArchiveError> {
    let mut reader = index.open_read(path, near(image), None, &Runtime::current())?;
    let mut all = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        all.extend(chunk?);
    }
    Ok(all)
}

fn inner_bytes() -> Vec<u8> {
    (0..5000_u32).map(|at| ((at * 7 + at / 251) % 256) as u8).collect()
}

const LONG_NAME: &str = "a rather long file name past thirty-one characters.text";

fn with_long_names(links: Option<(u64, u64)>) -> Vec<(String, Option<u64>)> {
    let mut all = vec![
        ("Folder/".to_string(), None),
        ("Folder/deep/".to_string(), None),
        ("Folder/deep/d.txt".to_string(), Some(5)),
        ("Folder/inner.bin".to_string(), Some(5000)),
        ("Folder/zeros.bin".to_string(), Some(45_000)),
        (LONG_NAME.to_string(), Some(5)),
        ("empty.bin".to_string(), Some(0)),
        ("hello.txt".to_string(), Some(11)),
        ("Ünï 日本.txt".to_string(), Some(2)),
    ];
    if let Some((escape, link)) = links {
        all.push(("escape".to_string(), Some(escape)));
        all.push(("link".to_string(), Some(link)));
    }
    all.sort();
    all
}

#[tokio::test]
async fn a_disc_lists_and_reads_as_macos_mounts_it() {
    // On an `hdiutil` disc without UDF, macOS shows a link as a file with its target in it.
    for (what, image, links) in [
        ("Joliet", joliet(), (13, 9)),
        ("Rock Ridge", rock_ridge(), (0, 0)),
        ("UDF", udf(), (0, 0)),
    ] {
        let index = opened(&image);
        assert_eq!(listed(&index), with_long_names(Some(links)), "{what}");
        assert_eq!(read(&index, &image, "hello.txt").await.expect(what), b"hello disc\n");
        assert_eq!(
            read(&index, &image, "Folder/inner.bin").await.expect(what),
            inner_bytes()
        );
        assert_eq!(read(&index, &image, "empty.bin").await.expect(what), b"");
        let zeros = read(&index, &image, "Folder/zeros.bin").await.expect(what);
        assert_eq!(zeros, b"zeros and more ".repeat(3000), "{what}");
        assert!(
            index.get("Folder/inner.bin").expect("listed").modified.is_some(),
            "{what}"
        );
    }
}

#[test]
fn a_disc_with_short_names_alone_shows_those() {
    let index = opened(&plain());
    let names: Vec<_> = listed(&index).into_iter().map(|(path, _)| path).collect();
    assert_eq!(
        names,
        [
            "A_RATHER.TEX",
            "EMPTY.BIN",
            "FOLDER/",
            "FOLDER/DEEP/",
            "FOLDER/DEEP/D.TXT",
            "FOLDER/INNER.BIN",
            "FOLDER/ZEROS.BIN",
            "HELLO.TXT",
            "__N_____.TXT"
        ]
    );
}

/// A link is its text, wherever that points, and carries nothing to read.
#[test]
fn a_link_on_a_disc_is_text_alone() {
    let target = |image: &[u8], path: &str| {
        let parsed = parse(near(image), TreeLimits::READER).expect("opens");
        let entry = parsed.entries.into_iter().find(|(entry, _)| entry.name == path);
        entry.expect("listed").0.link
    };
    let image = rock_ridge();
    assert_eq!(target(&image, "escape"), Some(LinkTarget::of_text("../../outside")));
    assert_eq!(target(&image, "link"), Some(LinkTarget::of_text("hello.txt")));
    // `hdiutil` puts none on a UDF disc, where macOS can't read the link either.
    assert_eq!(target(&udf(), "link"), Some(LinkTarget::Unreadable));

    // Rock Ridge alone, without a target: it's in the content.
    let mut image = joliet();
    let supplementary = find(&image, b"\x02CD001");
    image[supplementary] = 3;
    assert_eq!(target(&image, "ESCAPE"), Some(LinkTarget::of_text("../../outside")));
}

/// `mkzftree` squeezes a file, and the disc hands out what's left. As its content, that's wrong
/// bytes without a word.
#[tokio::test]
async fn a_file_squeezed_on_the_disc_is_refused_and_the_others_read() {
    let image = squeezed();
    let index = opened(&image);
    let sizes = listed(&index);
    assert!(sizes.contains(&("Folder/zeros.bin".to_string(), None)), "{sizes:?}");
    let refused = read(&index, &image, "Folder/zeros.bin").await.expect_err("refused");
    assert_eq!(fault(&refused), Some(DiskImageFault::Unsupported));
    assert_eq!(
        read(&index, &image, "Folder/deep/d.txt").await.expect("reads"),
        b"deep\n"
    );
}

// ── Made to hurt ────────────────────────────────────────────────────────────

fn find(image: &[u8], what: &[u8]) -> usize {
    image
        .windows(what.len())
        .position(|window| window == what)
        .expect("it's there")
}

/// Where the record of the file named `name` starts.
fn record_of(image: &[u8], name: &[u8]) -> usize {
    // The path table has the folders' names too, so look for what only a record has: its
    // place twice, once in each byte order.
    let is_record = |at: usize| {
        image[at + 33..].starts_with(name)
            && usize::from(image[at + 32]) == name.len()
            && image[at + 2..at + 6].iter().eq(image[at + 6..at + 10].iter().rev())
    };
    (0..image.len() - 33 - name.len())
        .find(|at| is_record(*at))
        .expect("a record")
}

fn set_long(image: &mut [u8], at: usize, value: u32) {
    image[at..at + 4].copy_from_slice(&value.to_le_bytes());
    image[at + 4..at + 8].copy_from_slice(&value.to_be_bytes());
}

#[tokio::test]
async fn a_file_in_pieces_is_refused() {
    let mut image = plain();
    let record = record_of(&image, b"HELLO.TXT;1");
    (image[record + 26], image[record + 27]) = (1, 1);
    let index = opened(&image);
    let refused = read(&index, &image, "HELLO.TXT").await.expect_err("refused");
    assert_eq!(fault(&refused), Some(DiskImageFault::Unsupported));
}

#[test]
fn a_resource_fork_isnt_a_second_file() {
    let mut image = plain();
    let record = record_of(&image, b"HELLO.TXT;1");
    image[record + 25] = 4;
    let names = listed(&opened(&image));
    assert!(!names.iter().any(|(name, _)| name == "HELLO.TXT"), "{names:?}");
    assert_eq!(names.len(), 8);
}

/// Names that lead out, or are none.
#[test]
fn a_name_that_leads_elsewhere_never_gets_into_the_tree() {
    let named = |name: &[u8; 9]| {
        let mut image = rock_ridge();
        let at = find(&image, b"hello.txt");
        image[at..at + 9].copy_from_slice(name);
        image
    };
    // The library reads a `/` in a name as `_`.
    for name in [b"../../out", b"/etc/file"] {
        let paths = listed(&opened(&named(name)));
        assert!(
            paths
                .iter()
                .all(|(path, _)| !path.contains("..") || path.contains(".._")),
            "{paths:?}"
        );
        assert!(paths.iter().all(|(path, _)| !path.starts_with('/')));
    }

    let mut image = plain();
    let at = record_of(&image, b"EMPTY.BIN;1");
    image[at + 33..at + 44].copy_from_slice(b"..;11111111");
    image[at + 33 + 2] = b'.';
    image[at + 33 + 3] = b';';
    assert_eq!(
        fault(&refusal(&image)),
        Some(DiskImageFault::Damaged),
        "`..` after its version"
    );
}

/// Two files whose names run together both show.
#[test]
fn namesakes_are_numbered() {
    let mut image = plain();
    let at = record_of(&image, b"EMPTY.BIN;1");
    image[at + 33..at + 44].copy_from_slice(b"HELLO.TXT;2");
    let names = listed(&opened(&image));
    assert!(names.iter().any(|(name, _)| name == "HELLO.TXT"), "{names:?}");
    assert!(names.iter().any(|(name, _)| name == "HELLO.TXT 2"), "{names:?}");
}

#[test]
fn a_folder_that_holds_itself_is_refused() {
    let mut image = plain();
    let folder = record_of(&image, b"FOLDER");
    let deep = record_of(&image, b"DEEP");
    let around = image[folder + 2..folder + 18].to_vec();
    image[deep + 2..deep + 18].copy_from_slice(&around);
    assert_eq!(fault(&refusal(&image)), Some(DiskImageFault::Unsupported));
}

/// A download that stopped halfway: what's missing is never left out in silence.
#[tokio::test]
async fn a_disc_cut_short_is_refused_where_it_ends() {
    let mut image = plain();
    let folder = record_of(&image, b"FOLDER");
    let past_the_end = u32::try_from(image.len() / 2048).expect("small");
    set_long(&mut image, folder + 2, past_the_end - 1);
    set_long(&mut image, folder + 10, 8192);
    assert_eq!(
        fault(&refusal(&image)),
        Some(DiskImageFault::Damaged),
        "a folder half there"
    );

    let whole = rock_ridge();
    let at = find(&whole, &inner_bytes()[..64]);
    let cut = &whole[..at + 1000];
    match ArchiveIndex::parse(near(cut), ArchiveFormat::DiskImage(DiskImageKind::Iso), None) {
        Ok(index) => {
            let refused = read(&index, cut, "Folder/inner.bin").await.expect_err("refused");
            assert_eq!(fault(&refused), Some(DiskImageFault::Damaged));
        }
        Err(refused) => assert_eq!(fault(&refused), Some(DiskImageFault::Damaged)),
    }
}

/// A size is a claim: nothing is held for it, and the read says it isn't there.
#[tokio::test]
async fn a_file_that_claims_too_much_lists_and_then_fails() {
    let mut image = plain();
    let record = record_of(&image, b"HELLO.TXT;1");
    set_long(&mut image, record + 10, u32::MAX);
    let index = opened(&image);
    assert_eq!(index.get("HELLO.TXT").expect("listed").size, Some(u64::from(u32::MAX)));
    let refused = read(&index, &image, "HELLO.TXT").await.expect_err("refused");
    assert_eq!(fault(&refused), Some(DiskImageFault::Damaged));
}

#[test]
fn a_descriptor_that_makes_no_sense_is_refused() {
    let sound = joliet();
    let descriptor = find(&sound, b"\x01CD001");
    for (what, at, value) in [
        ("a block of no size", 128, [0, 0]),
        ("a block of an odd size", 128, [1, 8]),
        ("a root that isn't a folder", 156 + 25, [0, 0]),
    ] {
        let mut image = sound.clone();
        image[descriptor + at..descriptor + at + 2].copy_from_slice(&value);
        assert_eq!(fault(&refusal(&image)), Some(DiskImageFault::Damaged), "{what}");
    }
    for end in [32 * 1024, 32 * 1024 + 100, 34 * 1024, 40 * 1024] {
        assert!(fault(&refusal(&sound[..end])).is_some(), "cut at {end}");
    }
}

#[test]
fn the_tree_limits_hold_on_a_disc() {
    let few = TreeLimits {
        nodes: 5,
        ..TreeLimits::READER
    };
    let error = parse(near(&joliet()), few).err().expect("refused");
    assert!(matches!(error, ArchiveError::TooManyItems { max: 5 }), "{error:?}");
}

/// Folders that all claim one long run of zeros: a few KB of records, days of reading.
#[test]
fn folders_that_take_too_much_reading_are_refused() {
    let image = plain();
    let source = near(&image);
    let bytes = Arc::new(super::bytes::ImageBytes::new(source.size()));
    let _bound = bytes.bind(source, Arc::new(|| true));
    let disk: Arc<dyn atlas_fs_core::io::block::BlockSource> = Arc::clone(&bytes) as _;
    let volume = super::disc::mount(&bytes, disk, super::disc::Standard::Iso9660).expect("mounts");
    let disc = volume.disc.as_ref().expect("a disc");
    disc.leave_for_listing(50);
    let error = bytes.call(|| {
        volume
            .files
            .metadata(volume.files.root())
            .and_then(|_| disc.oddity(volume.files.root()))
    });
    assert!(matches!(error, Err(ArchiveError::TooLarge(_))), "{error:?}");
    disc.is_listed();
    bytes
        .call(|| volume.files.metadata(volume.files.root()))
        .expect("a file's reads don't count");
}

/// A listing reads the records, never the files.
#[test]
fn listing_a_disc_reads_a_fraction_of_it() {
    let source = Counted::new(&joliet(), false);
    parse(source.clone(), TreeLimits::READER).expect("opens");
    let taken = source.taken();
    assert!(taken < 100_000, "it read {taken} B");
}

/// An `.iso` has no checksums to miss, unlike a `.dmg` that carries none.
#[test]
fn nobody_hears_that_a_disc_went_unchecked() {
    assert!(!opened(&joliet()).goes_unchecked());
    let index = opened(&Udif::stored(&plain()).build());
    assert!(index.get("HELLO.TXT").is_some(), "a disc in a `.dmg` opens too");
    assert!(index.goes_unchecked(), "that one can be checked, and wasn't");
}

/// The fuzz target's inputs get their checksums back, so that a changed byte reaches the parser.
#[test]
fn a_changed_udf_descriptor_can_be_sealed_again() {
    let image = udf();
    assert!(resealed(&image) == image, "an untouched disc stays as it is");
    let mut changed = image.clone();
    // The 16-bit name of `hello.txt` in its folder entry.
    let at = find(&image, b"hello.txt");
    changed[at] = b'j';
    assert!(
        parse(near(&changed), TreeLimits::READER).is_err(),
        "its checksum is off"
    );
    let index = opened(&resealed(&changed));
    assert!(
        index
            .list("")
            .expect("a root")
            .iter()
            .any(|node| node.path == "jello.txt")
    );
}
