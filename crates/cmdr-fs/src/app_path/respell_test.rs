//! A name crossing from one kind of volume to another (#1244): the same Unicode text in the
//! destination's own alphabet, and a name that isn't text left as it is, for the destination
//! to refuse. Every claim runs over generated names, for each pair of [`Namer`]s.

use std::borrow::Cow;

use proptest::prelude::*;

use super::{AppName, AppNameBuf, Namer, RelativeAppPath, respelled_text};

const NAMERS: [Namer; 2] = [Namer::Bytes, Namer::Units];

/// The first and last code point of each escape range, their neighbors outside it, and what
/// an ordinary name holds (a decomposed accent and a surrogate pair included).
fn text_char() -> impl Strategy<Value = char> {
    let scalar = |c: u32| char::from_u32(c).expect("a scalar");
    prop_oneof![
        3 => prop::sample::select(vec!['a', 'B', '.', ' ', '\\', ':', '\u{e9}', '\u{301}', '\u{1F600}', '\u{FFFD}']),
        1 => prop::sample::select(vec![0x10_E7FF, 0x10_E800, 0x10_EFFF, 0x10_F000, 0x10_FE7F, 0x10_FE80, 0x10_FEFF, 0x10_FF00])
            .prop_map(scalar),
        2 => (0x10_FE80u32..=0x10_FEFF).prop_map(scalar),
        2 => (0x10_E800u32..=0x10_EFFF).prop_map(scalar),
        1 => any::<char>().prop_filter("one name", |c| !matches!(c, '/' | '\0')),
    ]
}

fn text_name() -> impl Strategy<Value = String> {
    prop::collection::vec(text_char(), 1..8)
        .prop_map(|chars| chars.into_iter().collect::<String>())
        .prop_filter("one name", |name| name != "." && name != "..")
}

/// What a disk, server, or device of each kind can hold, as it holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Native {
    Bytes(Vec<u8>),
    Units(Vec<u16>),
}

impl Native {
    fn app_name(&self) -> AppNameBuf {
        match self {
            Native::Bytes(bytes) => AppNameBuf::from_native_bytes(bytes),
            Native::Units(units) => AppNameBuf::from_native_units(units),
        }
        .expect("one plain name")
    }

    fn text(&self) -> Option<String> {
        match self {
            Native::Bytes(bytes) => String::from_utf8(bytes.clone()).ok(),
            Native::Units(units) => String::from_utf16(units).ok(),
        }
    }

    /// `text` as a volume of `namer`'s kind holds it.
    fn of_text(text: &str, namer: Namer) -> Self {
        match namer {
            Namer::Bytes => Native::Bytes(text.as_bytes().to_vec()),
            Namer::Units => Native::Units(text.encode_utf16().collect()),
        }
    }
}

/// What a volume of `namer`'s kind stores for `name`, or `None` where it refuses it.
fn stored(name: &AppName, namer: Namer) -> Option<Native> {
    match namer {
        Namer::Bytes => name.to_native_bytes().ok().map(|b| Native::Bytes(b.into_owned())),
        Namer::Units => name.to_native_units().ok().map(Native::Units),
    }
}

/// Any native name of either kind: text, and text with raw bytes or lone surrogates in it.
fn native() -> impl Strategy<Value = Native> {
    let bytes = prop::collection::vec(
        prop_oneof![
            2 => text_char().prop_map(|c| c.to_string().into_bytes()),
            1 => (0x80u8..=0xFF).prop_map(|b| vec![b]),
        ],
        1..6,
    )
    .prop_map(|parts| Native::Bytes(parts.concat()));
    let units = prop::collection::vec(
        prop_oneof![
            2 => text_char().prop_map(|c| c.to_string().encode_utf16().collect::<Vec<u16>>()),
            1 => (0xD800u16..=0xDFFF).prop_map(|u| vec![u]),
        ],
        1..6,
    )
    .prop_map(|parts| Native::Units(parts.concat()));
    prop_oneof![bytes, units].prop_filter("one name", |native| {
        native.text().is_none_or(|text| text != "." && text != "..")
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4_000))]

    /// A name that's text lands, whatever pair of volumes it crosses, as that same text, and
    /// the destination lists it by the very spelling it was sent under.
    #[test]
    fn a_text_name_lands_as_itself_on_every_kind_of_volume(text in text_name()) {
        for from in NAMERS {
            let name = AppNameBuf::from_native_text(&text, from).expect("a plain name");
            for to in NAMERS {
                let sent = name.respelled_for(to);
                let held = stored(&sent, to);
                prop_assert_eq!(held.as_ref(), Some(&Native::of_text(&text, to)), "{:?} to {:?}", from, to);
                let listed = held.expect("held").app_name();
                prop_assert_eq!(listed.as_app_name(), &*sent);
                // And back again it's the name it was.
                prop_assert_eq!(&*listed.respelled_for(from), name.as_app_name());
            }
        }
    }

    /// Any native name, onto any kind of volume: it's stored as the same name or refused,
    /// and it's refused exactly when the kinds differ and it isn't text.
    #[test]
    fn a_name_lands_as_itself_or_is_refused(source in native()) {
        let own = if matches!(source, Native::Bytes(_)) { Namer::Bytes } else { Namer::Units };
        let name = source.app_name();
        for to in NAMERS {
            let held = stored(&name.respelled_for(to), to);
            if to == own {
                prop_assert_eq!(held.as_ref(), Some(&source));
            } else {
                prop_assert_eq!(held, source.text().map(|text| Native::of_text(&text, to)));
            }
        }
    }

    /// Two different names never become one, whichever kinds they came from, unless they're
    /// the same text to begin with.
    #[test]
    fn different_names_never_land_as_one(a in native(), b in native()) {
        let same = a == b || (a.text().is_some() && a.text() == b.text());
        for to in NAMERS {
            let (a, b) = (a.app_name(), b.app_name());
            prop_assert_eq!(a.respelled_for(to) == b.respelled_for(to), same, "to {:?}", to);
        }
    }

    /// Respelling twice is respelling once, and the result is one canonical name.
    #[test]
    fn respelling_settles(source in native()) {
        let name = source.app_name();
        for to in NAMERS {
            let once = name.respelled_for(to).into_owned();
            prop_assert!(AppName::from_app_spelling(&once.wire()).is_ok());
            prop_assert!(matches!(once.respelled_for(to), Cow::Borrowed(_)));
        }
    }

    /// A tail respells name by name: one name that isn't text doesn't hold back the others.
    #[test]
    fn a_tail_respells_name_by_name(sources in prop::collection::vec(native(), 1..4)) {
        // One volume lists the whole tail, so its names share an alphabet.
        let own = std::mem::discriminant(&sources[0]);
        let names: Vec<AppNameBuf> = sources.iter()
            .filter(|source| std::mem::discriminant(*source) == own)
            .map(Native::app_name)
            .collect();
        let text = names.iter().map(|name| name.wire().into_owned()).collect::<Vec<_>>().join("/");
        let tail = RelativeAppPath::new(&text).expect("a tail");
        for to in NAMERS {
            let expected = names.iter().map(|name| name.respelled_for(to).wire().into_owned()).collect::<Vec<_>>().join("/");
            prop_assert!(tail.respelled_for(to).wire() == expected.as_str());
        }
    }

    /// The text a name rule reads is the name's text in either alphabet.
    #[test]
    fn a_names_text_reads_in_either_alphabet(source in native()) {
        let name = source.app_name();
        let text = name.native_text().map(Cow::into_owned);
        prop_assert_eq!(text, source.text());
    }
}

/// The issue's own case: a Linux name holding U+10FEFF as text, sent to a share.
#[test]
fn a_literal_plane_16_name_crosses_to_a_share_and_a_raw_byte_doesnt() {
    let literal = AppNameBuf::from_native_bytes("x\u{10FEFF}.txt".as_bytes()).expect("a plain name");
    assert!(literal.to_native_units().is_err(), "as spelled, the share refuses it");
    assert_eq!(
        literal.respelled_for(Namer::Units).to_native_units(),
        Ok("x\u{10FEFF}.txt".encode_utf16().collect())
    );
    let raw = AppNameBuf::from_native_bytes(b"x\xff.txt").expect("a plain name");
    assert!(raw.respelled_for(Namer::Units).to_native_units().is_err());
    assert!(matches!(raw.respelled_for(Namer::Units), Cow::Borrowed(_)));
}

/// An ordinary name costs nothing.
#[test]
fn a_name_with_no_escape_is_borrowed() {
    for to in NAMERS {
        let name = AppName::from_app_spelling("cafe\u{301}.txt").expect("a plain name");
        assert!(matches!(name.respelled_for(to), Cow::Borrowed(_)));
        assert!(matches!(respelled_text("cafe\u{301}.txt", to), Cow::Borrowed(_)));
    }
}
