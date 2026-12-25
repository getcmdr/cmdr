//! Hard links in a tar: each name reads the contents it shares, whichever route
//! asks for them, and one that leads nowhere fails instead of reading empty
//! (#2313). Every case runs on a plain tar (random access) and a `.tar.gz` (one
//! forward stream) unless it's about the one-pass extract alone.

use std::io::Read;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;

use super::super::extract::ExtractStep;
use super::super::source::{ArchiveByteSource, BytesSource};
use super::super::tar_fixtures::{CODECS, FOLDER, Member, SYMLINK, file, link, member, open, parse, tar_of};
use super::super::{ArchiveError, ArchiveFormat, ArchiveIndex, TarCodec};
use super::MAX_REPEATED_BYTES;

fn sorted(mut files: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
    files.sort();
    files
}

fn owned(files: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
    files
        .iter()
        .map(|(path, bytes)| (path.to_string(), bytes.to_vec()))
        .collect()
}

/// Tars two hard-linking tools wrote of one tree, on Linux, 2026-12-23: GNU tar
/// 1.35 (`--format=gnu --sort=name`, and `--format=posix`) and bsdtar 3.7.2
/// (`--format=pax`), each gzipped. `one/first.txt` has two more names
/// (`one/second.txt`, `two/third.txt`), `one/pointer` is a symlink with a second
/// name, one pair needs long-name records, and two files' names read alike, one
/// in UTF-8 and one in Latin-1, each with a link.
fn written_by_tools() -> [(&'static str, &'static [u8]); 3] {
    [
        ("gnu", include_bytes!("../../test-fixtures/tar-hard-links/gnu.tar.gz")),
        (
            "gnu-pax",
            include_bytes!("../../test-fixtures/tar-hard-links/gnu-pax.tar.gz"),
        ),
        (
            "bsdtar",
            include_bytes!("../../test-fixtures/tar-hard-links/bsdtar.tar.gz"),
        ),
    ]
}

#[tokio::test]
async fn every_name_of_a_hard_linked_file_reads_its_contents_in_tars_real_tools_wrote() {
    let long = "long-".repeat(30);
    let shared = b"shared contents\n".as_slice();
    let cases: Vec<(String, &[u8])> = vec![
        ("one/first.txt".into(), shared),
        ("one/second.txt".into(), shared),
        ("two/third.txt".into(), shared),
        (format!("one/{long}a.txt"), b"behind a long name\n"),
        (format!("two/{long}b.txt"), b"behind a long name\n"),
        ("names/caf\u{e9}.txt".into(), b"the utf-8 one\n"),
        ("two/utf8.txt".into(), b"the utf-8 one\n"),
        ("names/caf\u{e9} (1).txt".into(), b"the latin-1 one\n"),
        ("two/latin1.txt".into(), b"the latin-1 one\n"),
    ];
    for (tool, gz) in written_by_tools() {
        let mut tar = Vec::new();
        flate2::read::GzDecoder::new(gz).read_to_end(&mut tar).expect("gunzip");
        for codec in CODECS {
            let archive = open(codec, &tar);
            for (path, contents) in &cases {
                assert_eq!(
                    archive.read(path).await.as_deref(),
                    Ok(*contents),
                    "{tool} {codec:?} {path}"
                );
            }
            // A second name of a symlink is a symlink.
            for path in ["one/pointer", "one/pointer-too"] {
                let node = archive.index.get(path).expect("listed");
                assert!(node.is_symlink, "{tool} {codec:?} {path}");
            }
        }
        // The folder without the files its links share contents with.
        let archive = open(TarCodec::Gzip, &tar);
        assert_eq!(
            sorted(archive.extract(&["two"]).await),
            sorted(owned(&[
                (&format!("two/{long}b.txt"), b"behind a long name\n"),
                ("two/latin1.txt", b"the latin-1 one\n"),
                ("two/third.txt", shared),
                ("two/utf8.txt", b"the utf-8 one\n"),
            ])),
            "{tool}"
        );
    }
}

#[tokio::test]
async fn a_link_extracts_alone_with_its_target_and_in_a_folder_without_it() {
    let tar = tar_of(&[
        file("a/one.txt", "contents"),
        file("a/other.txt", "other"),
        link("b/two.txt", "a/one.txt"),
        file("b/z.txt", "last"),
    ]);
    let archive = open(TarCodec::Gzip, &tar);
    let two = ("b/two.txt", b"contents".as_slice());

    assert_eq!(archive.extract(&["b/two.txt"]).await, owned(&[two]));
    assert_eq!(
        archive.extract(&["a/one.txt", "b/two.txt"]).await,
        owned(&[("a/one.txt", b"contents"), two])
    );
    assert_eq!(archive.extract(&["b"]).await, owned(&[two, ("b/z.txt", b"last")]));
    assert_eq!(archive.extract(&[""]).await.len(), 4);
}

#[tokio::test]
async fn a_chain_of_links_reads_the_file_at_its_start() {
    let tar = tar_of(&[file("a", "contents"), link("b", "a"), link("c", "b"), link("./d", "/c")]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        for path in ["b", "c", "d"] {
            assert_eq!(
                archive.read(path).await.as_deref(),
                Ok(b"contents".as_slice()),
                "{codec:?} {path}"
            );
        }
    }
}

/// Never an empty file: no size, and a read that fails.
#[tokio::test]
async fn a_link_that_leads_nowhere_is_listed_and_fails_its_read() {
    let tar = tar_of(&[
        file("kept", "contents"),
        member(FOLDER, "folder/", "", ""),
        link("missing", "nope"),
        link("no-target", ""),
        link("itself", "itself"),
        link("after-missing", "missing"),
        link("to-folder", "folder"),
        link("to-implied-folder", "implied"),
        file("implied/x", "x"),
        link("too-early", "later"),
        file("later", "contents"),
        link("outside", "../kept"),
        link("outside-too", "folder/../../kept"),
        link("outside-latin1", b"../caf\xE9"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        for path in [
            "missing",
            "no-target",
            "itself",
            "after-missing",
            "to-folder",
            "to-implied-folder",
            "too-early",
            "outside",
            "outside-too",
            "outside-latin1",
        ] {
            archive.assert_unreadable(path);
        }
        assert_eq!(archive.read("kept").await.as_deref(), Ok(b"contents".as_slice()));
    }
}

/// A one-pass extract never skips one, and never delivers it empty.
#[tokio::test]
async fn a_one_pass_extract_refuses_a_link_that_leads_nowhere_by_what_it_is() {
    let archive = open(TarCodec::Gzip, &tar_of(&[file("d/a", "a"), link("d/b", "nope")]));
    let mut extract = archive
        .index
        .open_subtree_extract("d", Arc::clone(&archive.source), None, &Runtime::current());
    assert!(matches!(extract.next_member().await, Err(ArchiveError::Corrupt(_))));
}

#[tokio::test]
async fn a_link_that_leads_nowhere_counts_as_a_file_of_unknown_length() {
    let archive = open(TarCodec::Plain, &tar_of(&[file("d/a", "a"), link("d/b", "nope")]));
    assert_eq!(archive.index.unknown_length_files("d"), 1);
}

/// `tar -x` links the name to the file as it is at that point, and a later entry
/// of the same name is a new file (GNU tar 1.35 and bsdtar 3.7.2 alike, run on
/// 2026-12-23).
#[tokio::test]
async fn a_link_keeps_the_contents_its_target_had_when_a_later_entry_replaces_it() {
    let tar = tar_of(&[
        file("a", "one"),
        link("before", "a"),
        file("a", "two!"),
        link("after", "a"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        assert_eq!(
            archive.read("before").await.as_deref(),
            Ok(b"one".as_slice()),
            "{codec:?}"
        );
        assert_eq!(archive.read("a").await.as_deref(), Ok(b"two!".as_slice()), "{codec:?}");
        assert_eq!(
            archive.read("after").await.as_deref(),
            Ok(b"two!".as_slice()),
            "{codec:?}"
        );
    }
    let archive = open(TarCodec::Gzip, &tar);
    assert_eq!(
        archive.extract(&[""]).await,
        owned(&[("before", b"one"), ("a", b"two!"), ("after", b"two!")])
    );
}

/// A tar appended to twice: the file, then a link to itself under its own name.
#[tokio::test]
async fn a_link_to_its_own_name_keeps_the_file_that_was_there() {
    let archive = open(TarCodec::Plain, &tar_of(&[file("a", "one"), link("a", "a")]));
    assert_eq!(archive.read("a").await.as_deref(), Ok(b"one".as_slice()));
}

#[tokio::test]
async fn a_link_to_a_symlink_is_that_symlink() {
    let tar = tar_of(&[
        file("t", "contents"),
        member(SYMLINK, "s", "t", ""),
        link("l", "s"),
        link("m", "l"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        for path in ["s", "l", "m"] {
            let node = archive.index.get(path).expect("listed");
            assert!(node.is_symlink, "{codec:?} {path}");
        }
        assert!(!archive.index.get("t").expect("listed").is_symlink);
    }
}

/// A pax tar may store the bytes with a link instead of with the first name, as
/// cpio does. Both names are one file, so both read them, as bsdtar 3.7.2
/// extracts it.
#[tokio::test]
async fn data_a_link_carries_is_every_names_data() {
    let tar = tar_of(&[
        file("empty-first", ""),
        link("middle", "empty-first"),
        link("carries", "empty-first").pax_with("contents"),
        file("next", "next one"),
        link("alone", "nope").pax_with("its own"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        for path in ["empty-first", "middle", "carries"] {
            assert_eq!(
                archive.read(path).await.as_deref(),
                Ok(b"contents".as_slice()),
                "{codec:?} {path}"
            );
        }
        assert_eq!(
            archive.read("next").await.as_deref(),
            Ok(b"next one".as_slice()),
            "{codec:?}"
        );
        assert_eq!(
            archive.read("alone").await.as_deref(),
            Ok(b"its own".as_slice()),
            "{codec:?}"
        );
    }
    assert_eq!(open(TarCodec::Gzip, &tar).extract(&[""]).await.len(), 5);
}

impl Member {
    fn pax_with(mut self, data: &str) -> Self {
        self.data = data.as_bytes().to_vec();
        self.pax()
    }
}

/// Old tars give a link its target's size and no data. Taking the size at its
/// word reads the next member's header as this one's contents, and loses that
/// member.
#[tokio::test]
async fn a_size_with_no_data_behind_it_never_eats_the_next_member() {
    let tar = tar_of(&[
        file("a", "contents"),
        link("b", "a").claims(8),
        link("c", "a").claims(8),
        file("d", "the next one"),
        link("last", "a").claims(8),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        for path in ["a", "b", "c", "last"] {
            assert_eq!(
                archive.read(path).await.as_deref(),
                Ok(b"contents".as_slice()),
                "{codec:?} {path}"
            );
        }
        assert_eq!(
            archive.read("d").await.as_deref(),
            Ok(b"the next one".as_slice()),
            "{codec:?}"
        );
    }
    assert_eq!(open(TarCodec::Gzip, &tar).extract(&[""]).await.len(), 5);
}

/// The same in a tar with pax headers, where a link may carry data (#2313). bsdtar
/// 3.7.2 takes the next member for it; GNU tar 1.35 doesn't.
#[tokio::test]
async fn a_size_with_no_data_behind_it_never_eats_the_next_member_of_a_pax_tar_either() {
    let tar = tar_of(&[
        file("a", vec![b'a'; 512]).pax(),
        link("b", "a").claims(512),
        file("c", "the next one"),
        file("d", "the one after"),
        link("last", "a").claims(512),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        for path in ["a", "b", "last"] {
            assert_eq!(archive.read(path).await, Ok(vec![b'a'; 512]), "{codec:?} {path}");
        }
        for (path, contents) in [("c", "the next one"), ("d", "the one after")] {
            assert_eq!(
                archive.read(path).await.as_deref(),
                Ok(contents.as_bytes()),
                "{codec:?} {path}"
            );
        }
    }
}

/// The same without a pax record before it: what follows isn't a header, so it's
/// the link's data.
#[tokio::test]
async fn data_a_link_carries_without_a_pax_record_is_read_too() {
    let mut carrying = link("b", "a");
    carrying.data = b"contents".to_vec();
    let archive = open(TarCodec::Gzip, &tar_of(&[file("a", ""), carrying, file("c", "next")]));
    assert_eq!(archive.read("a").await.as_deref(), Ok(b"contents".as_slice()));
    assert_eq!(archive.read("c").await.as_deref(), Ok(b"next".as_slice()));
}

#[tokio::test]
async fn a_link_finds_the_right_one_of_two_files_whose_names_decode_alike() {
    let tar = tar_of(&[
        file("d/caf\u{e9}", "utf-8"),
        file(b"d/caf\xE9", "latin-1"),
        link("to-utf8", "d/caf\u{e9}"),
        link("to-latin1", b"./d/caf\xE9"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        assert_eq!(
            archive.read("to-utf8").await.as_deref(),
            Ok(b"utf-8".as_slice()),
            "{codec:?}"
        );
        assert_eq!(
            archive.read("to-latin1").await.as_deref(),
            Ok(b"latin-1".as_slice()),
            "{codec:?}"
        );
    }
}

/// On Unix a `\` is a letter like any other, so these are two files, and the tree's
/// reading of it as a `/` can't decide which one a link means (`tar -x`, GNU tar
/// 1.35 and bsdtar 3.7.2 on Linux, run on 2026-12-23).
#[tokio::test]
async fn a_link_tells_a_backslash_in_a_name_from_a_folder() {
    let tar = tar_of(&[
        file("a\\b", "one"),
        file("a/b", "two"),
        link("to-one", "a\\b"),
        link("to-two", "./a//b"),
        link("to-none", "a\\c"),
        file("a/c", "too late"),
        link("to-c", "a\\c"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        assert_eq!(
            archive.read("to-one").await.as_deref(),
            Ok(b"one".as_slice()),
            "{codec:?}"
        );
        assert_eq!(
            archive.read("to-two").await.as_deref(),
            Ok(b"two".as_slice()),
            "{codec:?}"
        );
        archive.assert_unreadable("to-none");
        archive.assert_unreadable("to-c");
    }
}

/// GNU tar leaves a link's xattrs out: they're on the file, which is one file.
#[tokio::test]
async fn a_link_wears_its_files_xattrs_when_the_tar_leaves_them_out() {
    let tar = tar_of(&[
        file("a", "contents").records(&[("SCHILY.xattr.user.tag", b"hey")]),
        link("b", "a"),
    ]);
    let archive = open(TarCodec::Gzip, &tar);
    let source = Arc::clone(&archive.source);
    let xattrs = archive.index.item_xattrs("b", source, None, &Runtime::current()).await;
    assert_eq!(xattrs.len(), 1);
    assert_eq!(xattrs[0].value, b"hey");
}

/// Too big to hold: the target's bytes come around once per name, in passes of
/// their own, with small files and other big ones between them.
#[tokio::test]
async fn a_big_file_and_its_links_all_extract_whole() {
    let big: Vec<u8> = (0..MAX_REPEATED_BYTES + 5000).map(|at| (at % 251) as u8).collect();
    let other: Vec<u8> = big.iter().rev().copied().collect();
    let tar = tar_of(&[
        file("a/big", &big),
        file("a/small", "small"),
        file("a/other", &other),
        link("b/big1", "a/big"),
        link("b/big2", "a/big"),
        link("b/small1", "a/small"),
        link("b/other1", "a/other"),
        file("c", "tail"),
    ]);
    let archive = open(TarCodec::Gzip, &tar);
    let everything = sorted(owned(&[
        ("a/big", &big),
        ("a/other", &other),
        ("a/small", b"small"),
        ("b/big1", &big),
        ("b/big2", &big),
        ("b/other1", &other),
        ("b/small1", b"small"),
        ("c", b"tail"),
    ]));
    assert!(
        sorted(archive.extract(&[""]).await) == everything,
        "every name whole, once"
    );
    assert_eq!(archive.extract(&["b"]).await.len(), 4);
}

/// The order a copy asks for files in has to be the order the extract yields them.
#[tokio::test]
async fn links_come_in_the_order_their_positions_say() {
    let big = vec![7u8; MAX_REPEATED_BYTES as usize + 1];
    let tar = tar_of(&[
        file("z", &big),
        file("small", "small"),
        link("a", "z"),
        link("m", "small"),
        link("b", "z"),
        file("last", "last"),
    ]);
    let archive = open(TarCodec::Gzip, &tar);
    for wanted in [
        vec!["a", "b", "last", "m", "small", "z"],
        vec!["b", "last", "m"],
        vec!["a", "b"],
    ] {
        let mut expected: Vec<_> = archive
            .index
            .stream_positions(&wanted)
            .into_iter()
            .zip(&wanted)
            .collect();
        assert!(expected.iter().all(|(position, _)| position.is_some()));
        expected.sort();
        let expected: Vec<String> = expected.into_iter().map(|(_, path)| path.to_string()).collect();
        let got: Vec<String> = archive
            .extract(&wanted)
            .await
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        assert_eq!(got, expected);
    }
}

/// A name skipped on a conflict is let go of unread; the other names still come whole.
#[tokio::test]
async fn letting_one_name_go_leaves_the_others_whole() {
    let big = vec![7u8; MAX_REPEATED_BYTES as usize + 1];
    for contents in [b"small".to_vec(), big] {
        let tar = tar_of(&[file("a", &contents), link("b", "a"), link("c", "a")]);
        let archive = open(TarCodec::Gzip, &tar);
        let mut extract = archive.index.open_members_extract(
            &["a", "b", "c"],
            Arc::clone(&archive.source),
            None,
            &Runtime::current(),
        );
        let mut seen = Vec::new();
        loop {
            match extract.advance().await.expect("a step") {
                ExtractStep::Member(member) if member.inner_path == "a" => seen.push((member.inner_path, None)),
                ExtractStep::Member(member) => {
                    let mut read = 0;
                    while let Some(chunk) = extract.next_chunk().await.expect("a chunk") {
                        read += chunk.len();
                    }
                    seen.push((member.inner_path, Some(read)));
                }
                ExtractStep::Draining => {}
                ExtractStep::Done => break,
            }
        }
        let whole = Some(contents.len());
        assert_eq!(seen, [("a".into(), None), ("b".into(), whole), ("c".into(), whole)]);
    }
}

/// Many names of a small file cost one decode, not one each.
#[tokio::test]
async fn a_small_files_many_links_come_from_one_pass() {
    let mut members = vec![file("prefix", vec![0u8; 1024 * 1024]), file("f/0", "contents")];
    members.extend((1..500).map(|n| link(format!("f/{n}"), "f/0")));
    let archive = open(TarCodec::Gzip, &tar_of(&members));
    let mut extract = archive
        .index
        .open_subtree_extract("f", Arc::clone(&archive.source), None, &Runtime::current());
    let (mut files, mut drained) = (0, 0);
    loop {
        match extract.advance().await.expect("a step") {
            ExtractStep::Member(_) => {
                files += 1;
                while extract.next_chunk().await.expect("a chunk").is_some() {}
            }
            ExtractStep::Draining => drained += 1,
            ExtractStep::Done => break,
        }
    }
    assert_eq!(files, 500);
    // One pass over the 1 MiB prefix, however its reads are cut.
    let archive_alone = open(TarCodec::Gzip, &tar_of(&members));
    let mut extract =
        archive_alone
            .index
            .open_subtree_extract("f/0", Arc::clone(&archive_alone.source), None, &Runtime::current());
    let mut alone = 0;
    while !matches!(extract.advance().await.expect("a step"), ExtractStep::Member(_)) {
        alone += 1;
    }
    assert_eq!(drained, alone);
}

/// Any one byte wrong, in a header or in data: every name still lists, reads, and
/// extracts to an end, or fails typed.
#[tokio::test]
async fn a_damaged_tar_with_links_never_panics_or_hangs() {
    let whole = tar_of(&[
        file("a", "contents"),
        link("b", "a").claims(8),
        link("c", "b").pax_with("own data"),
        link("d", "nope"),
    ]);
    for at in 0..whole.len() {
        // Padding says nothing, so one byte of it is enough.
        if whole[at] == 0 && at % 64 != 0 {
            continue;
        }
        let mut tar = whole.clone();
        tar[at] ^= 0x03;
        let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(tar));
        let format = ArchiveFormat::Tar(TarCodec::Plain);
        let Ok(index) = ArchiveIndex::parse(Arc::clone(&source), format, None) else {
            continue;
        };
        for node in index.list("").expect("the root lists") {
            let opened = index.open_read(&node.path, Arc::clone(&source), None, &Runtime::current());
            if let Ok(mut reader) = opened {
                while let Some(Ok(_)) = reader.next_chunk().await {}
            }
            let mut extract = index.open_subtree_extract(&node.path, Arc::clone(&source), None, &Runtime::current());
            while let Ok(Some(_)) = extract.next_member().await {}
        }
    }
}

/// Old writers left a size on what has no contents. `tar -x` (GNU tar 1.35 and
/// bsdtar 3.7.2) passes over it, pax or not: at its word, the member after it is
/// gone.
#[tokio::test]
async fn a_size_on_what_has_no_contents_never_hides_the_next_member() {
    for kind in *b"23456" {
        for pax in [false, true] {
            let mut named = member(kind, if kind == FOLDER { "x/" } else { "x" }, "a", "").claims(1024);
            if pax {
                named = named.pax();
            }
            let tar = tar_of(&[
                file("a", "contents"),
                named,
                file("b", vec![b'b'; 512]),
                file("c", "last"),
            ]);
            for codec in CODECS {
                let archive = open(codec, &tar);
                let kind = char::from(kind);
                assert!(archive.index.get("x").is_some(), "{codec:?} {kind}");
                assert_eq!(archive.read("b").await, Ok(vec![b'b'; 512]), "{codec:?} {kind}");
                assert_eq!(
                    archive.read("c").await.as_deref(),
                    Ok(b"last".as_slice()),
                    "{codec:?} {kind}"
                );
            }
        }
    }
}

/// The zeros at the end of a pax tar aren't the data of a link that claims some: its
/// file keeps its contents, and a link that leads nowhere fails, where both read as
/// zeros. `tar -x` leaves the file alone too (GNU tar 1.35, run on 2026-12-23).
#[tokio::test]
async fn the_archives_end_never_passes_for_a_links_data() {
    let to_a_file = tar_of(&[file("a", "contents").pax(), link("last", "a").claims(512)]);
    let to_nothing = tar_of(&[file("a", "contents").pax(), link("last", "gone").claims(512)]);
    let to_damage = tar_of(&[
        file("a", "contents").raw_records("99 nonsense\n"),
        link("last", "a").claims(512),
    ]);
    for codec in CODECS {
        let archive = open(codec, &to_a_file);
        for path in ["a", "last"] {
            assert_eq!(
                archive.read(path).await.as_deref(),
                Ok(b"contents".as_slice()),
                "{codec:?} {path}"
            );
        }
        let archive = open(codec, &to_nothing);
        archive.assert_unreadable("last");
        assert_eq!(archive.read("a").await.as_deref(), Ok(b"contents".as_slice()));
        let archive = open(codec, &to_damage);
        archive.assert_unreadable("a");
        archive.assert_unreadable("last");
    }
}

/// Data that starts like the archive's end is a link's all the same when it holds
/// more than zeros, or a member follows.
#[tokio::test]
async fn zeros_a_link_does_carry_are_its_data() {
    let mut zeros_then_more = vec![0u8; 1500];
    zeros_then_more.extend(b"more");
    for (data, next) in [(zeros_then_more, None), (vec![0u8; 1500], Some(file("next", "next")))] {
        let mut carrying = link("b", "a").pax();
        carrying.data.clone_from(&data);
        let mut members = vec![file("a", ""), carrying];
        members.extend(next);
        for codec in CODECS {
            let archive = open(codec, &tar_of(&members));
            assert_eq!(archive.read("a").await.as_ref(), Ok(&data), "{codec:?}");
            assert_eq!(archive.read("b").await.as_ref(), Ok(&data), "{codec:?}");
        }
    }
}

/// A damaged header after a link that claims a size is damage, ❌ never the link's
/// data: its file read as the header's bytes.
#[test]
fn a_damaged_header_never_passes_for_a_links_data() {
    let mut tar = tar_of(&[file("a", "contents"), link("l", "a").claims(512), file("next", "")]);
    let next = 1024 + 512;
    assert!(tar[next..].starts_with(b"next"));
    tar[next] = b'N';
    for codec in CODECS {
        assert!(matches!(parse(codec, &tar), Err(ArchiveError::Corrupt(_))), "{codec:?}");
    }
}
