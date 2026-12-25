//! An archive that was cut off lists what came before the cut, and says so
//! ([`ArchiveIndex::ends_early`]): whoever compares it with a folder must not take what followed for
//! missing.

use std::sync::Arc;

use super::*;
use crate::test_fixtures::{LinkItem, LinksFormat, compressed_tar_fixture, lha_fixture, links_archive};

fn open(name: &str, bytes: &[u8]) -> Result<ArchiveIndex, ArchiveError> {
    let format = format_for_name(name).expect("a known name");
    ArchiveIndex::parse(Arc::new(BytesSource::new(bytes.to_vec())), format, None)
}

/// Wherever the cut falls, an archive that still opens lists every file or says it ends early.
#[test]
fn a_cut_off_archive_that_opens_says_it_ends_early() {
    let items = [
        LinkItem::Dir("d"),
        LinkItem::File("d/a.txt", b"one"),
        LinkItem::File("b.txt", b"a second file"),
        LinkItem::File("c.txt", b""),
    ];
    for format in LinksFormat::ALL {
        let whole = links_archive(format, &items);
        let name = format.file_name();
        assert!(!open(name, &whole).expect("opens").ends_early(), "{name}, whole");
        let mut opened = 0;
        for cut in 1..whole.len() {
            let Ok(index) = open(name, &whole[..cut]) else {
                continue;
            };
            opened += 1;
            let lists_all = ["d/a.txt", "b.txt", "c.txt"].iter().all(|path| index.exists(path));
            assert!(
                lists_all || index.ends_early(),
                "{name}, cut at {cut} of {}",
                whole.len()
            );
        }
        if matches!(format, LinksFormat::Tar | LinksFormat::Rar | LinksFormat::Lha) {
            assert!(opened > 0, "{name}: some cuts still open");
        }
    }
}

/// What real tools wrote is whole.
#[test]
fn whole_archives_never_say_they_end_early() {
    for name in [
        "bugfix_0",
        "header0",
        "header1",
        "header2",
        "header3",
        "lh6",
        "lh7",
        "withjunk",
        "filename_utf16",
    ] {
        let index = open("whole.lzh", lha_fixture(name)).expect("opens");
        assert!(!index.ends_early(), "{name}");
    }
    for name in ["sample.tar.Z", "sample.tar.br", "sample.tar.lz4"] {
        let index = open(name, compressed_tar_fixture(name)).expect("opens");
        assert!(!index.ends_early(), "{name}");
    }
}

/// RAR wrote no end block before 3.0, so there the cut-off data is what tells.
#[test]
fn a_cut_off_rar_4_says_it_ends_early() {
    let whole = include_bytes!("../../test-fixtures/rar/cmdr4_stored.rar");
    let cut = |at: usize| open("cut.rar", &whole[..at]).ok();
    let index = (whole.len() / 2..whole.len())
        .find_map(cut)
        .expect("some cut still opens");
    assert!(index.ends_early());
}
