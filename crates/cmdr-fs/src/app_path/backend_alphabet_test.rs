//! A remote or device backend's own alphabet (#1310): a listed name and path enter through
//! the backend's namer and go back through the exact inverse, on every host.

use super::{AppNameBuf, AppPathBuf, Namer, NativeRefusal, PathFlavor};

const TEXT_NAMES: [&str; 6] = [
    "x",
    "caf\u{e9}.txt",
    "x\u{10FEFF}",
    "\u{10E800}a",
    "caf\u{10FEC3}\u{10FEA9}",
    "12:00 notes",
];

/// A name a backend lists as Unicode text, escape-range code points included, spells
/// through its namer and reads back as listed, and the text door is the bytes or units door.
#[test]
fn a_listed_text_name_reads_back_as_listed_through_its_own_alphabet() {
    for listed in TEXT_NAMES {
        for namer in [Namer::Bytes, Namer::Units] {
            let name = AppNameBuf::from_native_text(listed, namer).expect("a plain name");
            assert_eq!(
                name.native_text_in(namer).as_deref(),
                Some(listed),
                "{listed:?} {namer:?}"
            );
        }
        let bytes = AppNameBuf::from_native_bytes(listed.as_bytes()).expect("a plain name");
        assert_eq!(
            bytes,
            AppNameBuf::from_native_text(listed, Namer::Bytes).expect("a plain name")
        );
        assert_eq!(bytes.to_native_bytes().as_deref(), Ok(listed.as_bytes()), "{listed:?}");
        let units: Vec<u16> = listed.encode_utf16().collect();
        let unit_name = AppNameBuf::from_native_units(&units).expect("a plain name");
        assert_eq!(
            unit_name,
            AppNameBuf::from_native_text(listed, Namer::Units).expect("a plain name")
        );
        assert_eq!(unit_name.to_native_units(), Ok(units), "{listed:?}");
    }
}

/// A name that isn't Unicode text round-trips through its own alphabet's raw door, has no
/// text in it, and the other alphabet refuses it, ❌ never a lossy look-alike.
#[test]
fn a_name_that_isnt_text_round_trips_raw_and_has_no_text() {
    let byte = AppNameBuf::from_native_bytes(b"caf\xe9").expect("a plain name");
    assert_eq!(byte.to_native_bytes().as_deref(), Ok(&b"caf\xe9"[..]));
    assert_eq!(byte.native_text_in(Namer::Bytes), None);
    assert_eq!(byte.native_text_in(Namer::Units), None);
    assert_eq!(byte.to_native_units(), Err(NativeRefusal::ForeignEscape));

    let lone = [u16::from(b'x'), 0xD800];
    let unit = AppNameBuf::from_native_units(&lone).expect("a plain name");
    assert_eq!(unit.to_native_units(), Ok(lone.to_vec()));
    assert_eq!(unit.native_text_in(Namer::Units), None);
    assert_eq!(unit.native_text_in(Namer::Bytes), None);
    assert_eq!(unit.to_native_bytes(), Err(NativeRefusal::ForeignEscape));
}

/// A backend's alphabet refuses, ❌ never a look-alike, app text its server can't name as
/// text: a raw byte (`x\u{10FEFF}` is the byte `0xFF`), a lone surrogate, the other alphabet,
/// or both at once. Plain text is borrowed.
#[test]
fn a_backends_alphabet_refuses_a_name_its_server_cant_hold_as_text() {
    let plain = AppNameBuf::from_native_text("plain", Namer::Bytes).expect("a plain name");
    assert!(matches!(
        plain.native_text_in(Namer::Bytes),
        Some(std::borrow::Cow::Borrowed("plain"))
    ));
    for (spelled, namer) in [
        ("caf\u{10FEE9}", Namer::Bytes),
        ("x\u{10FEFF}", Namer::Bytes),
        ("\u{10E800}", Namer::Units),
        ("\u{10E800}", Namer::Bytes),
        ("x\u{10FEFF}", Namer::Units),
    ] {
        let name = super::AppName::from_app_spelling(spelled).expect("canonical app spelling");
        assert_eq!(name.native_text_in(namer), None, "{spelled:?} {namer:?}");
    }
    assert!(
        super::AppName::from_app_spelling("\u{10FE80}\u{10E800}").is_err(),
        "both alphabets"
    );
}

/// A backend's path text spells through its namer and reads back as listed; a byte-named
/// backend's raw bytes are the server's bytes.
#[test]
fn a_backend_path_reads_back_as_listed_through_its_own_alphabet() {
    for (listed, namer) in [
        ("sftp://u@h:22/srv/x\u{10FEFF}/caf\u{10FEC3}\u{10FEA9}", Namer::Bytes),
        ("mtp://mtp-0-1/65537/DCIM/\u{10FE80}\u{10EFFF}", Namer::Units),
        ("/Volumes/share/\u{10E800}a", Namer::Units),
    ] {
        let path = AppPathBuf::from_native_text(listed, namer, PathFlavor::Posix).expect("an app path");
        assert_eq!(path.native_text_in(namer).as_deref(), Some(listed), "{listed:?}");
        if namer == Namer::Bytes {
            assert_eq!(path.to_native_bytes().as_deref(), Ok(listed.as_bytes()), "{listed:?}");
        }
    }
}
