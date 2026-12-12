//! Multi-volume sets beyond what the goldens hold: a part that goes missing
//! after the listing, a damaged or swapped part, a continuation that doesn't
//! match, the part cap, and a part that can't be opened for another reason.
//! (Every set listing and reading whole, and every later part's absence at
//! listing time, is `golden_test.rs`'s.)

use std::collections::HashMap;
use std::io;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use jiff::tz::TimeZone;

use super::super::error::ArchiveError;
use super::super::index::ArchiveIndex;
use super::super::source::{ArchiveByteSource, BytesSource};
use super::golden::{FixtureFile, fixture_bytes};

const STORED_SET: &str = "cmdr5_volumes.part1.rar";
const OLD_STYLE_SET: &str = "cmdr4_old_volumes.rar";

fn parse(source: &dyn ArchiveByteSource, name: &str) -> Result<ArchiveIndex, ArchiveError> {
    super::parse_in(source, name, &TimeZone::UTC, None).and_then(ArchiveIndex::from_rar)
}

async fn read(index: &ArchiveIndex, source: Arc<dyn ArchiveByteSource>, path: &str) -> Result<Vec<u8>, ArchiveError> {
    let mut reader = index.open_read(path, source, None, &Runtime::current())?;
    let mut out = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

async fn extract(index: &ArchiveIndex, source: Arc<dyn ArchiveByteSource>) -> Result<usize, ArchiveError> {
    let mut extract = index.open_subtree_extract("", source, None, &Runtime::current());
    let mut members = 0;
    while extract.next_member().await?.is_some() {
        while extract.next_chunk().await?.is_some() {}
        members += 1;
    }
    Ok(members)
}

fn with(first: &str, changed: &[(&str, Option<Vec<u8>>)]) -> Arc<dyn ArchiveByteSource> {
    let changed: HashMap<String, Option<Vec<u8>>> = changed
        .iter()
        .map(|(name, bytes)| ((*name).to_string(), bytes.clone()))
        .collect();
    Arc::new(FixtureFile::changed(first, changed))
}

/// A part deleted after the listing: the file stored partly in it reads
/// `MissingVolume` naming it, through a single read and a folder copy alike,
/// while a file held whole in the first part still reads.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_part_gone_since_the_listing_fails_the_read_that_needs_it_by_name() {
    for (first, missing) in [
        (STORED_SET, "cmdr5_volumes.part2.rar"),
        (OLD_STYLE_SET, "cmdr4_old_volumes.r01"),
    ] {
        let index = parse(&FixtureFile::new(first, &[]), first).expect("the whole set lists");
        let source = with(first, &[(missing, None)]);
        let err = read(&index, Arc::clone(&source), "spanning.bin")
            .await
            .expect_err(first);
        assert_eq!(err, ArchiveError::MissingVolume(missing.to_string()), "{first}");
        assert!(read(&index, Arc::clone(&source), "notes.txt").await.is_ok(), "{first}");
        let err = extract(&index, source).await.expect_err(first);
        assert_eq!(err, ArchiveError::MissingVolume(missing.to_string()), "{first}");
    }
}

/// A flipped packed byte in a middle part fails the read `Corrupt`: that part's
/// header checks its packed bytes (RAR 5 and RAR 4 alike).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_middle_part_fails_its_own_checksum() {
    for (first, middle) in [
        (STORED_SET, "cmdr5_volumes.part2.rar"),
        (OLD_STYLE_SET, "cmdr4_old_volumes.r00"),
    ] {
        let mut damaged = fixture_bytes(middle);
        let at = damaged.len() / 2;
        damaged[at] ^= 0x01;
        let source = with(first, &[(middle, Some(damaged))]);
        let index = parse(source.as_ref(), first).expect("the headers are intact");
        let err = read(&index, source, "spanning.bin").await.expect_err(first);
        assert!(matches!(err, ArchiveError::Corrupt(_)), "{first}: {err:?}");
    }
}

/// Two parts swapped: each says where it belongs in the set, so the walk
/// refuses `Corrupt` rather than splice them out of order.
#[test]
fn parts_in_the_wrong_order_refuse_corrupt() {
    for (first, second, third) in [
        (STORED_SET, "cmdr5_volumes.part2.rar", "cmdr5_volumes.part3.rar"),
        ("rgx5_mv.part01.rar", "rgx5_mv.part02.rar", "rgx5_mv.part03.rar"),
    ] {
        let source = with(
            first,
            &[
                (second, Some(fixture_bytes(third))),
                (third, Some(fixture_bytes(second))),
            ],
        );
        let err = parse(source.as_ref(), first).expect_err(first);
        assert!(matches!(err, ArchiveError::Corrupt(_)), "{first}: {err:?}");
    }
}

/// Another set's part under this set's name, in the right position: its
/// continuation header continues a file this set's first part doesn't end
/// with the same way (here the other set's copy is encrypted), so `Corrupt`.
#[test]
fn a_part_from_another_set_refuses_corrupt() {
    let foreign = fixture_bytes("cmdr5_volumes_encrypted.part2.rar");
    let source = with(STORED_SET, &[("cmdr5_volumes.part2.rar", Some(foreign))]);
    let err = parse(source.as_ref(), STORED_SET).expect_err("a foreign part");
    assert!(matches!(err, ArchiveError::Corrupt(_)), "{err:?}");
}

/// A set past the part cap refuses `TooLarge` before opening the part past it.
#[test]
fn a_set_past_the_part_cap_refuses_too_large() {
    let bounds = super::walk::Bounds {
        name: STORED_SET,
        max_entries: 100,
        max_volumes: 2,
    };
    let err = super::parse_bounded(&FixtureFile::new(STORED_SET, &[]), &bounds, &TimeZone::UTC, None).err();
    assert!(matches!(err, Some(ArchiveError::TooLarge(_))), "{err:?}");
}

/// A first part whose later parts can't be opened for another reason (a
/// dropped connection) fails with that I/O error, ❌ never `MissingVolume`.
#[test]
fn a_part_that_fails_to_open_is_an_io_error_not_a_missing_part() {
    struct Unreachable(BytesSource);
    impl ArchiveByteSource for Unreachable {
        fn size(&self) -> u64 {
            self.0.size()
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read_at(offset, buf)
        }
        fn sibling(&self, _name: &str) -> io::Result<Option<Arc<dyn ArchiveByteSource>>> {
            Err(io::Error::from(io::ErrorKind::ConnectionReset))
        }
    }
    let first = Unreachable(BytesSource::new(fixture_bytes(STORED_SET)));
    let err = parse(&first, STORED_SET).err();
    assert!(matches!(err, Some(ArchiveError::Io { .. })), "{err:?}");
}

/// A set parsed without its file name (a caller that didn't say) can't name
/// its later parts: a typed refusal, ❌ never a guess.
#[test]
fn a_set_parsed_without_its_name_refuses_unsupported() {
    let err = parse(&FixtureFile::new(STORED_SET, &[]), "").err();
    assert!(matches!(err, Some(ArchiveError::Unsupported(_))), "{err:?}");
}
