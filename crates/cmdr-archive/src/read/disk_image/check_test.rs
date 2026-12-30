//! Damage doesn't go unnoticed (`docs/notes/disk-image-proof-2026-12.md`, rule 6): whatever
//! byte of an image's data is wrong, nothing comes out of it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::DiskImageFault;

use super::super::raw::TreeLimits;
use super::check::Verdict;
use super::images::{
    APFS_LZFSE, Chunk, Counted, HFS_BZIP2, HFS_LZFSE, IGNORE, REAL, Udif, ZERO, disk_of, near, try_disk_of,
};
use super::parse;
use crate::read::source::ArchiveByteSource;
use crate::{ArchiveError, ArchiveFormat, ArchiveIndex};

fn is_damage(error: &ArchiveError) -> bool {
    matches!(
        error,
        ArchiveError::DiskImage {
            fault: DiskImageFault::Damaged,
            ..
        }
    )
}

/// Opens `image` and checks it.
fn checked(image: &[u8]) -> Result<Verdict, ArchiveError> {
    let source = near(image);
    let opened = parse(Arc::clone(&source), TreeLimits::READER)?.image;
    opened
        .checksums
        .check(&opened.bytes, &source, Arc::new(|| true), &|_| {})
}

async fn read(index: &ArchiveIndex, source: Arc<dyn ArchiveByteSource>, inner: &str) -> Result<Vec<u8>, ArchiveError> {
    let mut reader = index.open_read(inner, source, None, &Runtime::current())?;
    let mut all = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        all.extend_from_slice(&chunk?);
    }
    Ok(all)
}

#[test]
fn a_sound_image_is_whole() {
    for (what, image) in REAL {
        assert_eq!(checked(image), Ok(Verdict::Whole), "{what}");
    }
    let stored = Udif::stored(&disk_of(HFS_BZIP2)).build();
    assert_eq!(checked(&stored), Ok(Verdict::Whole));
}

/// One byte flipped, all over the packed data: the image is refused, or the byte didn't
/// matter (a codec's padding) and the disk is what it was. Stored and LZFSE chunks give no
/// error of their own.
#[test]
fn a_flipped_byte_never_passes_as_whole() {
    for (what, image) in REAL {
        let disk = disk_of(image);
        // The packed data comes first, and its length is in the trailer.
        let at = image.len() - 512 + 32;
        let data = u64::from_be_bytes(image[at..at + 8].try_into().expect("eight")) as usize;
        let mut refused = 0;
        for at in (0..data).step_by(data / 24) {
            let mut spoiled = image.to_vec();
            spoiled[at] ^= 0x10;
            match checked(&spoiled) {
                Err(error) => {
                    assert!(is_damage(&error), "{what}, byte {at}: {error:?}");
                    refused += 1;
                }
                Ok(_) => assert_eq!(try_disk_of(&spoiled).ok(), Some(disk.clone()), "{what}, byte {at}"),
            }
        }
        assert!(refused > 12, "{what}: only {refused} refused");
    }
}

/// A stored file's byte: nothing but the checksum can tell.
#[tokio::test]
async fn a_wrong_byte_in_a_stored_file_never_comes_out() {
    let disk = disk_of(HFS_BZIP2);
    let sound = Udif::stored(&disk);
    let index = ArchiveIndex::parse(
        near(&sound.build()),
        ArchiveFormat::DiskImage(cmdr_fs::archive_format::DiskImageKind::Dmg),
        None,
    )
    .expect("opens");
    let hello = read(&index, near(&sound.build()), "hello.txt").await.expect("reads");
    let at = disk
        .windows(hello.len())
        .position(|bytes| bytes == hello)
        .expect("stored as it is");

    let mut spoiled = sound;
    spoiled.data[at] ^= 1;
    let image = spoiled.build();
    let index = ArchiveIndex::parse(
        near(&image),
        ArchiveFormat::DiskImage(cmdr_fs::archive_format::DiskImageKind::Dmg),
        None,
    )
    .expect("still lists");
    for file in ["hello.txt", "Folder/inner.txt"] {
        let error = read(&index, near(&image), file).await.expect_err("refused");
        assert!(is_damage(&error), "{file}: {error:?}");
    }
}

#[test]
fn a_partition_table_that_leaves_a_stretch_out_is_damage() {
    let sound = Udif::stored(&disk_of(HFS_BZIP2));

    // Fewer sectors than the disk claims: the rest would read as zeros.
    let mut short = sound.clone();
    short.sectors += 8;
    assert!(checked(&short.build()).is_err_and(|error| is_damage(&error)));

    // One partition described twice.
    let mut twice = sound.clone();
    twice.tables.push(sound.tables[0].clone());
    assert!(checked(&twice.build()).is_err_and(|error| is_damage(&error)));

    // The partitions' checksums under a master that isn't theirs.
    let mut master = sound;
    master.master = Some(1);
    assert!(checked(&master.build()).is_err_and(|error| is_damage(&error)));
}

/// Zeros count, free space doesn't, as `hdiutil` has it.
#[test]
fn chunks_with_no_bytes_count_as_hdiutil_counts_them() {
    let disk = disk_of(HFS_BZIP2);
    let blank = |kind| {
        let mut image = Udif::stored(&disk);
        let table = &mut image.tables[0];
        let end = table.chunks.pop().expect("an end");
        table.chunks.push(Chunk {
            kind,
            sector: table.sectors,
            sectors: 16,
            offset: 0,
            len: 0,
        });
        table.chunks.push(end);
        table.sectors += 16;
        image.sectors += 16;
        image
    };
    assert_eq!(checked(&blank(IGNORE).build()), Ok(Verdict::Whole));
    assert!(checked(&blank(ZERO).build()).is_err_and(|error| is_damage(&error)));

    let mut zeros = blank(ZERO);
    let mut all = disk;
    all.resize(all.len() + 16 * 512, 0);
    let crc = atlas_dmg::crc::crc32(&all);
    zeros.tables[0].crc = Some(crc);
    zeros.master = Some(atlas_dmg::crc::crc32(&crc.to_be_bytes()));
    assert_eq!(checked(&zeros.build()), Ok(Verdict::Whole));
}

#[test]
fn an_image_without_checksums_is_never_called_whole() {
    let disk = disk_of(HFS_BZIP2);
    assert_eq!(checked(&disk), Ok(Verdict::NothingToCompare), "the bare disk");
    let mut none = Udif::stored(&disk);
    none.tables[0].crc = None;
    none.master = None;
    assert_eq!(checked(&none.build()), Ok(Verdict::NothingToCompare));
}

/// One check for one opened image, however many files are read.
#[tokio::test]
async fn an_opened_image_is_checked_once() {
    let source = Counted::new(HFS_LZFSE, true);
    let index = ArchiveIndex::parse(
        source.clone(),
        ArchiveFormat::DiskImage(cmdr_fs::archive_format::DiskImageKind::Dmg),
        None,
    )
    .expect("opens");
    assert!(index.goes_unchecked());
    source.taken();
    let progress = Arc::new(AtomicU64::new(0));
    let seen = Arc::clone(&progress);
    index
        .check_whole(source.clone(), &Runtime::current(), move |at| {
            assert!(at.done <= at.total);
            seen.store(at.done, Ordering::Relaxed);
        })
        .await
        .expect("whole");
    assert!(progress.load(Ordering::Relaxed) > 0, "it says how far it is");
    assert!(!index.goes_unchecked());
    let whole = source.taken();
    index
        .check_whole(source.clone(), &Runtime::current(), |_| {})
        .await
        .expect("whole");
    assert_eq!(source.taken(), 0, "a second check has its answer");
    read(&index, source.clone(), "hello.txt").await.expect("reads");
    assert!(source.taken() < whole, "a read afterwards takes its own bytes only");
}

/// From a server, a listing or one small file never costs the whole image.
#[tokio::test]
async fn an_image_far_away_is_never_read_whole() {
    let disk = disk_of(APFS_LZFSE);
    let image = Udif::stored(&disk).build();
    let source = Counted::new(&image, false);
    let index = ArchiveIndex::parse(
        source.clone(),
        ArchiveFormat::DiskImage(cmdr_fs::archive_format::DiskImageKind::Dmg),
        None,
    )
    .expect("opens");
    let listing = source.taken();
    assert!(listing < image.len() as u64 / 4, "{listing} of {}", image.len());
    read(&index, source.clone(), "hello.txt").await.expect("reads");
    let file = source.taken();
    assert!(file < image.len() as u64 / 4, "{file} of {}", image.len());
    index
        .check_whole(source.clone(), &Runtime::current(), |_| panic!("nothing to check"))
        .await
        .expect("nothing to do");
    assert_eq!(source.taken(), 0);
    assert!(index.goes_unchecked(), "so the copy has to say it");
}

/// A check that was stopped, or whose drive went away, says nothing about the image.
#[test]
fn a_check_that_stops_keeps_no_verdict() {
    let source = near(HFS_BZIP2);
    let opened = parse(Arc::clone(&source), TreeLimits::READER).expect("opens").image;
    let wanted = Arc::new(AtomicBool::new(true));
    let still = {
        let wanted = Arc::clone(&wanted);
        Arc::new(move || wanted.load(Ordering::Relaxed)) as super::bytes::StillWanted
    };
    let stopped = opened.checksums.check(&opened.bytes, &source, still, &|_| {
        wanted.store(false, Ordering::Relaxed)
    });
    assert!(matches!(stopped, Err(ArchiveError::Io { .. })), "{stopped:?}");

    let gone: Arc<dyn ArchiveByteSource> = Arc::new(Gone(HFS_BZIP2.len() as u64));
    let lost = opened.checksums.check(&opened.bytes, &gone, Arc::new(|| true), &|_| {});
    assert!(matches!(lost, Err(ArchiveError::Io { .. })), "{lost:?}");

    let checked = opened
        .checksums
        .check(&opened.bytes, &source, Arc::new(|| true), &|_| {});
    assert_eq!(checked, Ok(Verdict::Whole));
}

/// A drive that answers nothing any more.
struct Gone(u64);

impl ArchiveByteSource for Gone {
    fn size(&self) -> u64 {
        self.0
    }

    fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::NotConnected.into())
    }

    fn is_near(&self) -> bool {
        true
    }
}

/// An image on a real disk somebody writes to while it's read, with bytes of the same size.
struct WrittenTo {
    file: crate::read::source::LocalFileSource,
    path: std::path::PathBuf,
    /// How many reads until the write.
    after: AtomicU64,
}

impl ArchiveByteSource for WrittenTo {
    fn size(&self) -> u64 {
        self.file.size()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.after.fetch_sub(1, Ordering::SeqCst) == 1 {
            write_into(&self.path)?;
        }
        self.file.read_at(offset, buf)
    }
    fn is_near(&self) -> bool {
        self.file.is_near()
    }
    fn still_as_opened(&self) -> std::io::Result<()> {
        self.file.still_as_opened()
    }
}

fn write_into(image: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut file = std::fs::File::options().write(true).open(image)?;
    file.write_all(b"koly")?;
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
}

/// Neither "whole" nor "damaged" is true of a file that changed under the check, and a file read
/// out of it may be half old and half new.
#[tokio::test]
async fn an_image_written_to_while_its_read_gives_no_verdict_and_no_file() {
    let dir = cmdr_fs::testing::TestDir::new("dmg-written-to");
    let path = dir.join("app.dmg");
    let opened = |after: u64| -> Arc<dyn ArchiveByteSource> {
        std::fs::write(&path, HFS_LZFSE).expect("write the image");
        Arc::new(WrittenTo {
            file: crate::read::source::LocalFileSource::open(&path).expect("opens"),
            path: path.clone(),
            after: AtomicU64::new(after),
        })
    };
    let index = ArchiveIndex::parse(
        opened(u64::MAX),
        ArchiveFormat::DiskImage(cmdr_fs::archive_format::DiskImageKind::Dmg),
        None,
    )
    .expect("opens");
    let runtime = Runtime::current();

    let checked = index.check_whole(opened(1), &runtime, |_| {}).await;
    assert!(matches!(checked, Err(ArchiveError::Io { .. })), "{checked:?}");

    index
        .check_whole(opened(u64::MAX), &runtime, |_| {})
        .await
        .expect("nothing was kept of the check before");
    let source = opened(u64::MAX);
    write_into(&path).expect("writes");
    let given = read(&index, source, "hello.txt").await;
    assert!(matches!(given, Err(ArchiveError::Io { .. })), "{given:?}");
    read(&index, opened(u64::MAX), "hello.txt").await.expect("reads");
}
