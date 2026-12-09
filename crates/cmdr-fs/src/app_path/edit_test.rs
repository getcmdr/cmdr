//! An edit of a shown name or path read back to an address (`edit.rs`): what a person left
//! untouched keeps the original's own code points, escapes included, and only what they typed
//! is read literally.

use super::{AppName, AppNameBuf, Namer, edited_address};

/// A name as a Linux disk lists it: `caf` + the raw byte `E9` + `rest`.
fn raw_cafe(rest: &str) -> AppNameBuf {
    let mut bytes = b"caf\xE9".to_vec();
    bytes.extend_from_slice(rest.as_bytes());
    AppNameBuf::from_native_bytes(&bytes).expect("a plain name")
}

fn name(text: &str) -> &AppName {
    AppName::from_app_spelling(text).expect("a plain name")
}

/// An untouched prefill is the exact address, escapes and all.
#[test]
fn an_untouched_name_is_the_original() {
    let original = raw_cafe(".txt");
    let edited = AppNameBuf::from_edit(&original, &original.shown(), Namer::Bytes).expect("a name");
    assert_eq!(edited, original);
}

/// Renaming only the extension of `caf\xE9.txt` keeps the byte: `caf\xE9.md`, ❌ never
/// `caf\u{FFFD}.md`, a different file.
#[test]
fn an_extension_only_edit_keeps_the_names_byte() {
    let original = raw_cafe(".txt");
    let edited = AppNameBuf::from_edit(&original, "caf\u{FFFD}.md", Namer::Bytes).expect("a name");
    assert_eq!(edited, raw_cafe(".md"));
    assert_eq!(edited.to_native_bytes().expect("bytes").as_ref(), b"caf\xE9.md");
}

/// A pasted escape-range character in the edited middle is literal text, spelled through
/// the volume's alphabet, ❌ never a live escape.
#[test]
fn a_pasted_escape_range_character_in_the_middle_stays_literal() {
    let original = raw_cafe(".txt");
    let edited = AppNameBuf::from_edit(&original, "caf\u{FFFD}-\u{10FEE9}.txt", Namer::Bytes).expect("a name");
    let mut bytes = b"caf\xE9-".to_vec();
    bytes.extend_from_slice("\u{10FEE9}".as_bytes());
    bytes.extend_from_slice(b".txt");
    assert_eq!(edited.to_native_bytes().expect("bytes").as_ref(), &bytes[..]);
}

/// With no escape in the original, the edit is the literal read of the edited text, exactly
/// what a person typed: plain text byte for byte, a pasted escape-range character literal.
#[test]
fn with_no_escape_in_the_original_the_edit_is_the_typed_text() {
    for namer in [Namer::Bytes, Namer::Units] {
        let original = name("notes.txt");
        for typed in ["report.md", "n\u{e9}e.txt", "x", "notes.txt", "x\u{10FEE9}"] {
            let edited = AppNameBuf::from_edit(original, typed, namer).expect("a name");
            assert_eq!(
                edited,
                AppNameBuf::from_typed(typed, namer).expect("typed"),
                "{typed:?} {namer:?}"
            );
        }
        let plain = AppNameBuf::from_edit(original, "report.md", namer).expect("a name");
        assert_eq!(&*plain.wire(), "report.md", "byte-identical");
    }
}

/// Joining two kept escapes that together spell valid text yields the canonical spelling,
/// the native name those bytes are.
#[test]
fn kept_escapes_that_meet_spell_canonically() {
    let original = AppNameBuf::from_native_bytes(b"a\xC3-\xA9b").expect("a plain name");
    let edited = AppNameBuf::from_edit(&original, "a\u{FFFD}\u{FFFD}b", Namer::Bytes).expect("a name");
    assert_eq!(edited.to_native_bytes().expect("bytes").as_ref(), "a\u{e9}b".as_bytes());
}

/// A name that isn't one plain name is refused as the typed door refuses it.
#[test]
fn an_edit_that_is_no_plain_name_is_refused() {
    let original = raw_cafe(".txt");
    for bad in ["", ".", "..", "a/b"] {
        assert!(AppNameBuf::from_edit(&original, bad, Namer::Bytes).is_err(), "{bad:?}");
    }
}

/// The transfer box: leading names equal to the prefill's shown ones take the prefill's own,
/// an edited name keeps what the person left of the prefill's name at its place, and a leaf
/// equal to a source's shown name takes the source's name.
#[test]
fn an_edited_box_maps_back_to_its_address_name_by_name() {
    let folder = raw_cafe("");
    let prefill = format!("/srv/{}/x", folder.wire());
    let file = raw_cafe(".txt");
    let sources = [file.as_app_name()];
    let shown_prefill = format!("/srv/{}/x", folder.shown());
    let shown_file = file.shown().into_owned();

    // Untouched: the exact address.
    assert_eq!(
        edited_address(&prefill, &shown_prefill, &sources, Namer::Bytes),
        prefill
    );
    // A trailing `/` (into this folder) keeps its meaning.
    assert_eq!(
        edited_address(&prefill, &format!("{shown_prefill}/"), &sources, Namer::Bytes),
        format!("{prefill}/")
    );
    // The folder retargeted, the source's leaf typed by its shown name: the source's own.
    assert_eq!(
        edited_address(&prefill, &format!("/srv/other/{shown_file}"), &sources, Namer::Bytes),
        format!("/srv/other/{}", file.wire())
    );
    // The escaped folder's name edited at its end: its byte stays.
    assert_eq!(
        edited_address(&prefill, &format!("/srv/{}2/x", folder.shown()), &sources, Namer::Bytes),
        format!("/srv/{}2/x", folder.wire())
    );
    // A name past the prefill's reads literally: a pasted escape-range character stays text.
    let deeper = edited_address(
        &prefill,
        &format!("{shown_prefill}/y\u{10FEE9}"),
        &sources,
        Namer::Bytes,
    );
    let literal = AppNameBuf::from_typed("y\u{10FEE9}", Namer::Bytes).expect("typed");
    assert_eq!(deeper, format!("{prefill}/{}", literal.wire()));
}

/// With no escape anywhere and none typed, the box's text is its address, byte for byte.
#[test]
fn a_plain_box_is_its_own_text() {
    for typed in [
        "/Users/test_user_1/x",
        "~",
        "",
        "C:\\x\\y",
        "sftp://u@h:22/srv/",
        "/a//b/",
    ] {
        assert_eq!(edited_address("/Users/test_user_1", typed, &[], Namer::Bytes), typed);
    }
}
