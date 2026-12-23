//! Pax records, alone and through a whole tar: what a record says is what a member
//! is, and one that can't be read fails its member, ❌ never a file cut short, an
//! empty one, or one under a cut-off name. `tar -x` (GNU tar 1.35 and bsdtar 3.7.2,
//! run on 2026-12-23) was the oracle.

use super::super::tar_fixtures::{
    CODECS, FOLDER, GLOBAL_PAX, Member, SYMLINK, file, link, member, open, parse, seal, tar_of,
};
use super::super::{ArchiveError, TarCodec};
use super::{Malformed, PaxRecords};

/// As GNU tar and bsdtar write it: the header holds the first 100 bytes.
fn long_named(name: &str, data: &str) -> Member {
    file(&name.as_bytes()[..100], data).records(&[("path", name.as_bytes())])
}

#[test]
fn a_record_ends_where_its_length_says() {
    let records = PaxRecords::new(b"14 a=x\n9 b=y\n\n10 size=8\n".to_vec());
    assert_eq!(records.get("a"), Some(b"x\n9 b=y\n".as_slice()));
    assert_eq!(records.get("b"), None);
    assert_eq!(records.size(), Some(Ok(8)));
    assert!(!records.is_damaged());
}

#[test]
fn the_last_of_two_counts_and_an_empty_one_takes_it_back() {
    let records = PaxRecords::new(b"10 path=a\n10 path=b\n7 l=xy\n5 l=\n".to_vec());
    assert_eq!(records.get("path"), Some(b"b".as_slice()));
    assert_eq!(records.get("l"), None);
}

#[test]
fn nuls_after_the_records_are_padding() {
    let records = PaxRecords::new(b"10 path=a\n\0\0\0".to_vec());
    assert_eq!(records.get("path"), Some(b"a".as_slice()));
    assert!(!records.is_damaged());
}

#[test]
fn a_malformed_record_is_told_and_keeps_what_came_before_it() {
    for bad in [
        "nonsense",
        "\n",
        "99 path=b\n",
        "8 path=b\n",
        "0 path=b\n",
        "1 path=b\n",
        "2 path=b\n",
        "-9 path=b\n",
        "+10 path=b\n",
        "7 path\n",
        "18446744073709551616 a=b\n",
        " 10 path=b\n",
    ] {
        let records = PaxRecords::new(format!("10 path=a\n{bad}").into_bytes());
        assert!(records.is_damaged(), "{bad:?}");
        assert_eq!(records.get("path"), Some(b"a".as_slice()), "{bad:?}");
    }
}

#[test]
fn a_size_is_digits_a_file_could_have() {
    let of = |text: &str| PaxRecords::new(super::super::tar_fixtures::pax_records(&[("size", text.as_bytes())])).size();
    assert_eq!(of("9663676416"), Some(Ok(9_663_676_416)));
    assert_eq!(of("9223372036854775807"), Some(Ok(i64::MAX as u64)));
    for bad in [
        "",
        "abc",
        "9x",
        "-1",
        "+8",
        " 8",
        "8 ",
        "9223372036854775808",
        "18446744073709551624",
    ] {
        assert_eq!(of(bad), Some(Err(Malformed)), "{bad:?}");
    }
}

/// Two files and a link whose names hold a newline past the header's 100 bytes,
/// beside the file those 100 bytes name.
#[tokio::test]
async fn a_newline_in_a_name_never_gives_a_file_another_ones_name() {
    let short = "n".repeat(100);
    let (one, other) = (format!("{short}\none"), format!("{short}\nother"));
    let mut to_other = link("to-other", &short);
    to_other = to_other.records(&[("linkpath", other.as_bytes())]);
    let tar = tar_of(&[
        file(&short, "the short one"),
        long_named(&one, "one"),
        long_named(&other, "other"),
        to_other,
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        for (path, contents) in [
            (short.as_str(), "the short one"),
            (&one, "one"),
            (&other, "other"),
            ("to-other", "other"),
        ] {
            assert_eq!(
                archive.read(path).await.as_deref(),
                Ok(contents.as_bytes()),
                "{codec:?} {path}"
            );
        }
    }
}

/// An xattr's value is any bytes. The size after it holds all the same.
#[tokio::test]
async fn a_newline_in_an_xattr_never_loses_the_size_after_it() {
    let tar = tar_of(&[
        file("big", "contents")
            .claims(0)
            .records(&[("SCHILY.xattr.user.tag", b"a\nb"), ("size", b"8")]),
        file("next", "next"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        assert_eq!(archive.read("big").await.as_deref(), Ok(b"contents".as_slice()));
        assert_eq!(archive.read("next").await.as_deref(), Ok(b"next".as_slice()));
        let source = std::sync::Arc::clone(&archive.source);
        let runtime = cmdr_fs::rt::Runtime::current();
        let xattrs = archive.index.item_xattrs("big", source, None, &runtime).await;
        assert_eq!(xattrs.len(), 1);
        assert_eq!(xattrs[0].value, b"a\nb");
    }
}

/// Contents that start with zeros look like the archive's end when the size reads
/// as 0, so the file would list as empty and everything after it would be gone.
#[test]
fn a_size_that_cannot_be_read_is_never_taken_for_the_headers() {
    let zeros = vec![0u8; 2048];
    for bad in ["9x", "", "-2048", "18446744073709553664", "9223372036854775808"] {
        let tar = tar_of(&[
            file("a", &zeros).claims(0).records(&[("size", bad.as_bytes())]),
            file("b", "b"),
        ]);
        for codec in CODECS {
            assert!(
                matches!(parse(codec, &tar), Err(ArchiveError::Corrupt(_))),
                "{codec:?} {bad:?}"
            );
        }
    }
}

/// GNU tar's binary sizes: 2^64 fits the field, and its low half says 0.
#[test]
fn a_binary_size_past_what_a_file_can_have_is_refused() {
    let field = |bytes: [u8; 12]| {
        let mut huge = file("a", vec![0u8; 2048]);
        huge.size_field = Some(bytes);
        tar_of(&[huge, file("b", "b")])
    };
    for bytes in [
        [0x80, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0],
        [0x81, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        [0x80, 0, 0, 0, 0x80, 0, 0, 0, 0, 0, 0, 0],
        [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xf8],
    ] {
        for codec in CODECS {
            assert!(
                matches!(parse(codec, &field(bytes)), Err(ArchiveError::Corrupt(_))),
                "{codec:?} {bytes:x?}"
            );
        }
    }
    let index = parse(TarCodec::Plain, &field([0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0])).expect("2048, in binary");
    assert_eq!(index.get("a").expect("listed").size, Some(2048));
    assert_eq!(index.get("b").expect("listed").size, Some(1));
}

#[tokio::test]
async fn the_last_of_two_size_records_counts() {
    let tar = tar_of(&[
        file("a", "contents")
            .claims(0)
            .records(&[("size", b"4"), ("size", b"8")]),
        file("b", "b"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        assert_eq!(archive.read("a").await.as_deref(), Ok(b"contents".as_slice()));
        assert_eq!(archive.read("b").await.as_deref(), Ok(b"b".as_slice()));
    }
}

/// A global header's size holds for every member after it that has data and no
/// size record of its own (POSIX, and GNU tar; bsdtar skips global headers).
#[tokio::test]
async fn a_global_size_holds_until_a_member_says_otherwise() {
    let global = member(
        GLOBAL_PAX,
        "pax",
        "",
        super::super::tar_fixtures::pax_records(&[("size", b"8")]),
    );
    let tar = tar_of(&[
        global,
        member(FOLDER, "d/", "", ""),
        file("d/a", "contents").claims(0),
        link("l", "d/a"),
        member(SYMLINK, "s", "d/a", ""),
        file("own", "4444").claims(0).records(&[("size", b"4")]),
        file("b", "bbbbbbbb").claims(0),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        for (path, contents) in [
            ("d/a", "contents"),
            ("l", "contents"),
            ("own", "4444"),
            ("b", "bbbbbbbb"),
        ] {
            assert_eq!(
                archive.read(path).await.as_deref(),
                Ok(contents.as_bytes()),
                "{codec:?} {path}"
            );
        }
    }
    let bad = member(
        GLOBAL_PAX,
        "pax",
        "",
        super::super::tar_fixtures::pax_records(&[("size", b"x")]),
    );
    assert!(matches!(
        parse(TarCodec::Plain, &tar_of(&[bad, file("a", "a")])),
        Err(ArchiveError::Corrupt(_))
    ));
}

/// Whatever the lost record said (a name, a size), the member may not be what
/// its header says. `tar -x` reports it too.
#[tokio::test]
async fn a_member_with_a_record_that_cannot_be_read_fails_its_read() {
    let tar = tar_of(&[
        file("a", "contents").raw_records("99 nonsense\n"),
        link("to-a", "a"),
        file("b", "b"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        archive.assert_unreadable("a");
        archive.assert_unreadable("to-a");
        assert_eq!(archive.read("b").await.as_deref(), Ok(b"b".as_slice()));
    }
}

/// A link's own damaged record leaves the file it names alone.
#[tokio::test]
async fn a_damaged_link_never_takes_its_target_with_it() {
    let tar = tar_of(&[file("a", "contents"), link("l", "a").raw_records("99 nonsense\n")]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        archive.assert_unreadable("l");
        assert_eq!(archive.read("a").await.as_deref(), Ok(b"contents".as_slice()));
    }
}

/// `tar -x` reads a pax header and a GNU long name whatever the header's magic says.
#[tokio::test]
async fn records_count_without_the_ustar_magic() {
    let mut tar = tar_of(&[
        file("short", "contents").records(&[("path", b"by pax")]),
        member(b'L', "././@LongLink", "", b"by gnu\0"),
        file("shorter", "more"),
    ]);
    let kinds: Vec<usize> = (0..tar.len() - 1024).step_by(512).collect();
    for at in kinds {
        if matches!(tar[at + 156], b'x' | b'L') && tar[at] != b'b' {
            tar[at + 257..at + 265].fill(0);
            seal(&mut tar[at..at + 512]);
        }
    }
    let archive = open(TarCodec::Plain, &tar);
    assert_eq!(archive.read("by pax").await.as_deref(), Ok(b"contents".as_slice()));
    assert_eq!(archive.read("by gnu").await.as_deref(), Ok(b"more".as_slice()));
}

/// Solaris tar's pax headers have a kind of their own, `X`, which `tar -x` reads as
/// the standard's `x`.
#[tokio::test]
async fn a_solaris_pax_header_counts_like_any_other() {
    let tar = tar_of(&[
        member(
            b'X',
            "pax",
            "",
            super::super::tar_fixtures::pax_records(&[("path", b"by X"), ("size", b"8")]),
        ),
        file("short", "contents").claims(0),
        file("next", "next"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        assert_eq!(archive.read("by X").await.as_deref(), Ok(b"contents".as_slice()));
        assert_eq!(archive.read("next").await.as_deref(), Ok(b"next".as_slice()));
    }
}

/// An empty path record names nothing, so the header's name holds.
#[tokio::test]
async fn an_empty_path_record_leaves_the_headers_name() {
    let archive = open(
        TarCodec::Plain,
        &tar_of(&[file("a", "contents").records(&[("path", b"")])]),
    );
    assert_eq!(archive.read("a").await.as_deref(), Ok(b"contents".as_slice()));
}

/// A later volume of a multi-volume tar starts with the rest of the file the one
/// before it ends in. bsdtar extracts it as the file; GNU tar refuses, and so do we.
#[tokio::test]
async fn the_rest_of_a_file_from_another_volume_never_passes_for_the_file() {
    let tar = tar_of(&[member(b'M', "big", "", "the rest"), file("next", "next")]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        archive.assert_unreadable("big");
        assert_eq!(archive.read("next").await.as_deref(), Ok(b"next".as_slice()));
    }
}

#[test]
fn a_volume_label_is_no_file() {
    let tar = tar_of(&[member(b'V', "my backup", "", ""), file("a", "a")]);
    let index = parse(TarCodec::Plain, &tar).expect("opens");
    let names: Vec<String> = index
        .list("")
        .expect("the root lists")
        .into_iter()
        .map(|node| node.name)
        .collect();
    assert_eq!(names, ["a"]);
}

/// GNU tar 1.35 fills a label's size field with NULs (`tar -V`), and both it and
/// bsdtar 3.5.3 read that as 0 on a file and a link too (run on 2026-12-23).
#[tokio::test]
async fn a_size_field_of_nothing_but_nuls_is_zero() {
    let blank = |mut member: Member| {
        member.size_field = Some([0; 12]);
        member
    };
    let tar = tar_of(&[
        blank(member(b'V', "my backup", "", "")),
        file("a", "contents"),
        blank(file("empty", "")),
        blank(link("l", "a")),
        file("next", "next"),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        for (path, contents) in [("a", "contents"), ("empty", ""), ("l", "contents"), ("next", "next")] {
            assert_eq!(
                archive.read(path).await.as_deref(),
                Ok(contents.as_bytes()),
                "{codec:?} {path}"
            );
        }
        assert_eq!(archive.index.list("").expect("the root lists").len(), 4);
    }
    // One with a number behind the NUL is damage: the tools read different sizes.
    let mut odd = file("a", "contents");
    odd.size_field = Some(*b"\x0000000000010");
    assert!(matches!(
        parse(TarCodec::Plain, &tar_of(&[odd])),
        Err(ArchiveError::Corrupt(_))
    ));
}

/// The folder of a ustar name longer than 100 bytes has a field of its own, which
/// counts whatever version the header gives after its magic, as `tar -x` has it (GNU
/// tar 1.35 and bsdtar 3.5.3, run on 2026-12-23). Without it, two files with one name
/// in two folders are one.
#[tokio::test]
async fn a_ustar_names_folder_counts_whatever_the_headers_version() {
    for version in [b"00", b"\0\0", b"  ", b"0 "] {
        let mut tar = tar_of(&[file("name", "one"), file("name", "two")]);
        for (at, folder) in [(0, b"d/one"), (1024, b"d/two")] {
            let header = &mut tar[at..at + 512];
            header[263..265].copy_from_slice(version);
            header[345..350].copy_from_slice(folder);
            seal(header);
        }
        for codec in CODECS {
            let archive = open(codec, &tar);
            for (path, contents) in [("d/one/name", "one"), ("d/two/name", "two")] {
                assert_eq!(
                    archive.read(path).await.as_deref(),
                    Ok(contents.as_bytes()),
                    "{codec:?} {version:?} {path}"
                );
            }
        }
    }
}

/// A name ends at its first NUL, however many follow, as `tar -x` has it (GNU tar 1.35
/// and bsdtar 3.5.3, run on 2026-12-23): no file on disk can have one in its name.
#[tokio::test]
async fn a_name_ends_at_its_first_nul() {
    let long = format!("d/{}", "n".repeat(120));
    let tar = tar_of(&[
        member(b'L', "././@LongLink", "", format!("{long}\0\0\0\0")),
        file("cut", "long"),
        member(b'K', "././@LongLink", "", format!("{long}\0\0rest")),
        link("to-long", "cut"),
        file("cut", "pax").records(&[("path", b"by-pax\0rest")]),
        link("to-pax", "cut").records(&[("linkpath", b"by-pax\0")]),
        file("cut", "out").records(&[("path", b"../out\0x")]),
        file("cut", "up").records(&[("path", b"..\0x")]),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        for (path, contents) in [
            (long.as_str(), "long"),
            ("to-long", "long"),
            ("by-pax", "pax"),
            ("to-pax", "pax"),
        ] {
            assert_eq!(
                archive.read(path).await.as_deref(),
                Ok(contents.as_bytes()),
                "{codec:?} {path}"
            );
        }
        // The ones that lead out of the archive are left out by what's in front of the NUL.
        assert_eq!(archive.index.list("").expect("the root lists").len(), 4);
    }
}
