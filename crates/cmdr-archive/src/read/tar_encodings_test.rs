//! A tar's names in an encoding that's neither UTF-8 nor Western European, told
//! apart by their bytes alone (#2216), and the names that must never be taken
//! for one: a wrong guess is what an extract writes to disk.
//!
//! The fixtures are GNU tar 1.35's (`tar --format=gnu --sort=name -cf - …`,
//! gzipped, Linux, 2026-12-23), one per encoding: a folder and a few files whose
//! names are raw bytes in it, each file holding its own path in UTF-8, beside one
//! name that is UTF-8 (`naïve.txt`).

use std::io::Read;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use encoding_rs::{EUC_JP, EUC_KR, Encoding, GBK, KOI8_R, SHIFT_JIS, WINDOWS_1251, WINDOWS_1252};

use super::name_detect::detect;
use super::name_lists::{
    EUROPEAN, EUROPEAN_READ_AS_JAPANESE, JAPANESE, JAPANESE_READ_AS_LATIN, MORE_LATIN, OTHER_CODE_PAGES,
    TAKEN_FOR_ANOTHER_SCRIPT, encoded,
};
use super::{ArchiveByteSource, ArchiveFormat, ArchiveIndex, BytesSource, TarCodec};

struct Fixture {
    encoding: &'static Encoding,
    tar_gz: &'static [u8],
    folder: &'static str,
    /// The files at the root; the folder holds one more with the first's name.
    files: &'static [&'static str],
}

fn fixtures() -> [Fixture; 5] {
    [
        Fixture {
            encoding: WINDOWS_1251,
            tar_gz: include_bytes!("../../test-fixtures/tar-names/cp1251.tar.gz"),
            folder: "Документы",
            files: &["Привет.txt", "Фото.jpg", "Музыка.mp3"],
        },
        Fixture {
            encoding: KOI8_R,
            tar_gz: include_bytes!("../../test-fixtures/tar-names/koi8-r.tar.gz"),
            folder: "Документы",
            files: &["Привет.txt", "Фото.jpg", "Музыка.mp3"],
        },
        Fixture {
            encoding: GBK,
            tar_gz: include_bytes!("../../test-fixtures/tar-names/gbk.tar.gz"),
            folder: "文件",
            files: &["照片.jpg", "文档.doc", "音乐.mp3"],
        },
        Fixture {
            encoding: EUC_KR,
            tar_gz: include_bytes!("../../test-fixtures/tar-names/euc-kr.tar.gz"),
            folder: "문서함",
            files: &["사진.jpg", "음악.mp3", "문서.doc"],
        },
        Fixture {
            encoding: EUC_JP,
            tar_gz: include_bytes!("../../test-fixtures/tar-names/euc-jp.tar.gz"),
            folder: "書類",
            files: &["日本語.txt", "写真.jpg", "テスト.txt", "はじめに.txt", "説明書.doc"],
        },
    ]
}

/// `tar_gz` as it is, and as the plain tar inside it.
fn both_codecs(tar_gz: &[u8]) -> [(TarCodec, Vec<u8>); 2] {
    let mut plain = Vec::new();
    flate2::read::GzDecoder::new(tar_gz)
        .read_to_end(&mut plain)
        .expect("gunzip");
    [(TarCodec::Plain, plain), (TarCodec::Gzip, tar_gz.to_vec())]
}

fn parse(codec: TarCodec, bytes: Vec<u8>) -> (ArchiveIndex, Arc<dyn ArchiveByteSource>) {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Tar(codec), None).expect("parse the tar");
    (index, source)
}

fn listed(index: &ArchiveIndex, dir: &str) -> Vec<String> {
    let nodes = index.list(dir).expect("the folder lists");
    sorted(nodes.into_iter().map(|node| node.name))
}

fn sorted(names: impl IntoIterator<Item = impl Into<String>>) -> Vec<String> {
    let mut names: Vec<String> = names.into_iter().map(Into::into).collect();
    names.sort();
    names
}

/// How a plain tar holding empty files named `names` lists.
fn listed_together(names: &[Vec<u8>]) -> Vec<String> {
    let mut builder = ::tar::Builder::new(Vec::new());
    for name in names {
        let mut header = ::tar::Header::new_ustar();
        // The raw field: the `tar` crate's own setter wants a `Path`.
        header.as_old_mut().name[..name.len()].copy_from_slice(name);
        header.set_mode(0o644);
        header.set_size(0);
        header.set_cksum();
        builder.append(&header, &[][..]).expect("append the member");
    }
    listed(&parse(TarCodec::Plain, builder.into_inner().expect("finish")).0, "")
}

/// How `name`, encoded in `encoding`, lists when it's alone in a tar.
fn listed_alone(name: &str, encoding: &'static Encoding) -> String {
    listed_together(&[encoded(name, encoding)]).concat()
}

fn all_encoded(names: &[&str], encoding: &'static Encoding) -> Vec<Vec<u8>> {
    names.iter().map(|name| encoded(name, encoding)).collect()
}

#[test]
fn each_encoding_gnu_tar_recorded_lists_its_own_names() {
    for fixture in fixtures() {
        for (codec, bytes) in both_codecs(fixture.tar_gz) {
            let (index, _) = parse(codec, bytes);
            let expected = fixture.files.iter().copied().chain([fixture.folder, "naïve.txt"]);
            assert_eq!(
                listed(&index, ""),
                sorted(expected),
                "{} {codec:?}",
                fixture.encoding.name()
            );
            assert_eq!(
                listed(&index, fixture.folder),
                [fixture.files[0]],
                "{} {codec:?}",
                fixture.encoding.name()
            );
        }
    }
}

/// Each file holds its own path, so a row that reads another's bytes shows.
#[tokio::test]
async fn each_recognized_name_reads_its_own_bytes() {
    for fixture in fixtures() {
        for (codec, bytes) in both_codecs(fixture.tar_gz) {
            let (index, source) = parse(codec, bytes);
            let nested = format!("{}/{}", fixture.folder, fixture.files[0]);
            for path in fixture.files.iter().copied().chain([nested.as_str(), "naïve.txt"]) {
                let mut reader = index
                    .open_read(path, Arc::clone(&source), None, &Runtime::current())
                    .expect("the member opens");
                let mut read = Vec::new();
                while let Some(chunk) = reader.next_chunk().await {
                    read.extend_from_slice(&chunk.expect("a chunk"));
                }
                assert_eq!(String::from_utf8_lossy(&read), format!("{path}\n"), "{codec:?}");
            }
        }
    }
}

/// What a copy of a folder out of a `.tar.gz` writes: the recognized names, each
/// with its own bytes.
#[tokio::test]
async fn the_one_pass_extract_delivers_the_recognized_names() {
    for fixture in fixtures() {
        let (index, source) = parse(TarCodec::Gzip, fixture.tar_gz.to_vec());
        let mut extract = index.open_subtree_extract(fixture.folder, source, None, &Runtime::current());
        let mut delivered = Vec::new();
        while let Some(member) = extract.next_member().await.expect("a member") {
            let mut bytes = Vec::new();
            while let Some(chunk) = extract.next_chunk().await.expect("a chunk") {
                bytes.extend_from_slice(&chunk);
            }
            delivered.push((member.inner_path, String::from_utf8(bytes).expect("UTF-8")));
        }
        let path = format!("{}/{}", fixture.folder, fixture.files[0]);
        assert_eq!(delivered, [(path.clone(), format!("{path}\n"))]);
    }
}

/// Every list of #2216, each name alone, and what still reads wrong: nothing
/// that read right before the detector may join it.
#[test]
fn names_that_read_right_without_the_detector_still_do_each_alone() {
    for (list, encoding, misread) in [
        (EUROPEAN, WINDOWS_1252, EUROPEAN_READ_AS_JAPANESE),
        (MORE_LATIN, WINDOWS_1252, &[]),
        (TAKEN_FOR_ANOTHER_SCRIPT, WINDOWS_1252, &[]),
        (JAPANESE, SHIFT_JIS, JAPANESE_READ_AS_LATIN),
    ] {
        let wrong: Vec<&str> = list
            .iter()
            .copied()
            .filter(|name| listed_alone(name, encoding) != *name)
            .collect();
        assert_eq!(wrong, misread, "{}", encoding.name());
    }
}

/// A name alone is recognized when it holds six different characters.
#[test]
fn a_long_name_alone_in_its_encoding_reads_right() {
    for (encoding, name) in [
        (WINDOWS_1251, "Привет.txt"),
        (WINDOWS_1251, "Музыка.mp3"),
        (KOI8_R, "Привет.txt"),
        (GBK, "我的电脑照片.jpg"),
        (EUC_KR, "여름휴가사진.jpg"),
        (EUC_JP, "新しい説明書.doc"),
    ] {
        assert_eq!(listed_alone(name, encoding), name, "{}", encoding.name());
    }
}

/// A shorter one keeps its Windows-1252 reading, which looks as wrong as it is. On
/// its own word, the detector gets the last two right and takes the others for real
/// words of another language: `歌曲` for `멱혓`, `音楽` for `不弛`.
#[test]
fn a_short_name_alone_is_never_taken_for_a_name_in_the_wrong_encoding() {
    for (encoding, name) in [
        (EUC_KR, "각색.txt"),
        (EUC_JP, "写真.jpg"),
        (EUC_JP, "音楽.mp3"),
        (GBK, "歌曲.mp3"),
        (GBK, "报告.doc"),
        (encoding_rs::WINDOWS_1253, "έγγραφο.doc"),
        (GBK, "照片.jpg"),
        (WINDOWS_1251, "Фото.jpg"),
    ] {
        let kept = WINDOWS_1252
            .decode_without_bom_handling(&encoded(name, encoding))
            .0
            .into_owned();
        assert_eq!(listed_alone(name, encoding), kept, "{name}");
    }
}

/// Polish, Hungarian, Turkish, Greek, and Vietnamese code pages aren't
/// recognized: their names keep the Windows-1252 reading they had.
#[test]
fn names_in_an_unrecognized_code_page_keep_their_windows_1252_reading() {
    for (label, names) in OTHER_CODE_PAGES {
        let encoding = Encoding::for_label(label.as_bytes()).expect("a known label");
        let names = all_encoded(names, encoding);
        let kept = names
            .iter()
            .map(|name| WINDOWS_1252.decode_without_bom_handling(name).0);
        assert_eq!(listed_together(&names), sorted(kept), "{label}");
    }
}

/// The detector drops an encoding that a name isn't clean in, but it reads only the
/// first MiB of names. One past that would list with U+FFFD, and `é` and `è` alike.
#[test]
fn a_name_past_what_the_detector_reads_must_be_clean_in_its_answer_too() {
    let photos = encoded(&"照片文档音乐".repeat(5_000), GBK);
    assert_eq!(detect([&photos].into_iter()), Some(GBK));

    let mut names = vec![photos; 20];
    names.extend([b"\xE9.txt".to_vec(), b"\xE8.txt".to_vec()]);
    assert_eq!(detect(names.iter()), None);
}

/// A tar put together from two systems: the Western name read right before, and
/// a guess that fits the others would break it.
#[test]
fn one_plainly_western_name_keeps_the_whole_tar_windows_1252() {
    for fixture in fixtures() {
        let mut names = all_encoded(fixture.files, fixture.encoding);
        names.push(encoded("Tromsø.jpg", WINDOWS_1252));
        assert!(
            listed_together(&names).contains(&"Tromsø.jpg".to_string()),
            "{}",
            fixture.encoding.name()
        );
    }
}

/// The letters that count as Western there: `š` and `ž`, which Latin-1 lacks, and
/// the dot in a Catalan `l·l`.
#[test]
fn an_estonian_or_a_catalan_name_keeps_the_whole_tar_windows_1252_too() {
    let [windows_1251, koi8, ..] = fixtures();
    for (foreign, western) in [(windows_1251, "šokolaad.jpg"), (koi8, "col·legi.txt")] {
        let mut names = all_encoded(foreign.files, foreign.encoding);
        names.push(encoded(western, WINDOWS_1252));
        assert!(listed_together(&names).contains(&western.to_string()), "{western}");
    }
}

/// Names of signs alone, enough of them for a guess to count: the detector says
/// Big5.
#[test]
fn a_tar_of_names_made_of_signs_stays_windows_1252() {
    let names = ["½¼¾±.txt", "°±²³.txt", "«»«».txt", "²³¹º.txt"];
    assert_eq!(listed_together(&all_encoded(&names, WINDOWS_1252)), sorted(names));
}

/// In Big5 and GBK the second byte of a character can be an ASCII letter, which
/// isn't a Latin letter next to an accented one.
#[test]
fn a_two_byte_character_ending_in_an_ascii_letter_is_no_western_name() {
    let names = [
        "台灣.txt",
        "照片.jpg",
        "音樂.mp3",
        "文件.doc",
        "國語.txt",
        "我的電腦.txt",
    ];
    assert_eq!(listed_together(&all_encoded(&names, encoding_rs::BIG5)), sorted(names));
}

/// The second byte of `功` in Big5 is a `\`, which separates folders in a name from
/// Windows: it's cut after decoding, so only a real one cuts. A `..` is refused
/// whichever of the two is next to it.
#[test]
fn separators_and_traversals_are_judged_in_the_decoded_name() {
    let mut names = all_encoded(&["功課表.txt", "照片\\成功.jpg", "音樂說明書.mp3"], encoding_rs::BIG5);
    for hostile in ["..\\功課.txt", "照片/../../成功.jpg", "音樂\\..\\功"] {
        names.push(encoded(hostile, encoding_rs::BIG5));
    }
    assert_eq!(
        listed_together(&names),
        sorted(["功課表.txt", "照片", "音樂說明書.mp3"])
    );
}

/// A name that's valid UTF-8 stays as it is, whatever the others are, and a short
/// EUC-JP one can be: `表` is `C9 BD`, also UTF-8's `ɽ`. A known limit.
#[test]
fn a_short_name_whose_bytes_are_also_utf8_stays_utf8() {
    let names = all_encoded(&["表.txt", "日本語.txt", "説明書.doc"], EUC_JP);
    assert_eq!(listed_together(&names), sorted(["ɽ.txt", "日本語.txt", "説明書.doc"]));
}
