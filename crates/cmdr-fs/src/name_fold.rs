//! The one key two names share when they differ only in Unicode form or case.
//!
//! NFC, then lowercase. macOS holds `é` composed and decomposed side by side,
//! the kernel's SMB mount decomposes every name it lists, and an SMB server
//! matches a name's exact bytes, so "is this the same name?" needs one answer
//! everywhere Cmdr asks it: a share's identity (`volume::ids::smb_volume_id`), a
//! transfer's destination buckets, the SMB spelling resolve, and a pane landing
//! its cursor on a name spelled another way.
//!
//! ❌ A comparison key only, never sent to a volume: the server stores the bytes
//! it was given, and one directory can hold both forms.
//!
//! Two narrower answers ride beside it: [`differ_only_in_form`], the pair a
//! write guard treats as ONE name (a person can't tell them apart; case they
//! can), and [`composed`], the spelling a NEW name takes on a volume that asks.

use std::borrow::Cow;

use unicode_normalization::UnicodeNormalization;

/// `name` folded for comparison. Borrows when the name is already its own key
/// (lowercase ASCII, the overwhelmingly common case), so a hot loop over a big
/// listing allocates nothing for it.
pub fn fold_name(name: &str) -> Cow<'_, str> {
    if name.is_ascii() {
        if name.bytes().any(|b| b.is_ascii_uppercase()) {
            return Cow::Owned(name.to_ascii_lowercase());
        }
        return Cow::Borrowed(name);
    }
    Cow::Owned(name.nfc().flat_map(char::to_lowercase).collect())
}

/// Whether `a` and `b` are two spellings of ONE name that differ only in Unicode
/// form: byte-different, identical once composed. A person can't tell them
/// apart on screen, so a destination holding one is taken for the other.
///
/// Stricter than sharing [`fold_name`]'s key: `Report` and `report` share a key
/// but read as two names, and a case-sensitive destination keeps both on
/// purpose. Two names that differ only in form are never a choice anybody made.
pub fn differ_only_in_form(a: &str, b: &str) -> bool {
    // Pure ASCII has one form, so two ASCII names are equal or different names.
    a != b && !(a.is_ascii() && b.is_ascii()) && a.nfc().eq(b.nfc())
}

/// `name` in composed form (NFC), the spelling a NEW name takes on a volume that
/// asks for it ([`Volume::composes_new_names`](crate::volume::Volume::composes_new_names)).
/// Borrows when there's nothing to compose.
///
/// ❌ Never for a name that addresses an existing entry: that entry's stored
/// bytes are the only spelling that reaches it.
pub fn composed(name: &str) -> Cow<'_, str> {
    if name.is_ascii() || unicode_normalization::is_nfc(name) {
        return Cow::Borrowed(name);
    }
    Cow::Owned(name.nfc().collect())
}

/// `text` as given, composed (NFC), and decomposed (NFD), each once: every
/// spelling a key built from `text` may have been filed under, for a delete
/// that has to find whichever one a store holds (the kernel's SMB mount
/// decomposes a name a direct session spells composed). One entry for ASCII.
///
/// ❌ Never to pick a name to write: that's [`composed`]'s job.
pub fn every_form(text: &str) -> Vec<Cow<'_, str>> {
    let mut forms = vec![Cow::Borrowed(text)];
    if text.is_ascii() {
        return forms;
    }
    for form in [text.nfc().collect::<String>(), text.nfd().collect::<String>()] {
        if !forms.iter().any(|kept| *kept == form) {
            forms.push(Cow::Owned(form));
        }
    }
    forms
}

mod platform;

/// A string folded the way THIS machine's local filesystem compares names: the
/// key the drive index stores and matches paths under.
///
/// Unlike [`fold_name`], it follows the platform rather than one rule
/// everywhere, and folds exactly what the filesystem treats as one name: macOS
/// folds Unicode form and case (NFD, then lowercase, as APFS does); Windows
/// folds case only (NTFS keeps two Unicode forms as two names); Linux changes
/// nothing, so two names that differ in case stay two genuinely distinct rows.
/// `cmdr-search`'s `NameFold` for the host must give the same key.
pub fn normalize_for_comparison(s: &str) -> String {
    platform::normalize_for_comparison(s)
}

/// `a` and `b` in the order their [`normalize_for_comparison`] keys sort, without
/// building the keys where the OS folds nothing (Linux) or the names are ASCII
/// (Windows). The drive index's `platform_case` SQLite collation is this.
pub fn compare_for_comparison(a: &str, b: &str) -> std::cmp::Ordering {
    platform::compare_for_comparison(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowercase_ascii_is_its_own_key() {
        assert!(matches!(fold_name("readme.txt"), Cow::Borrowed("readme.txt")));
        assert_eq!(fold_name("README.txt"), "readme.txt");
    }

    #[test]
    fn both_unicode_forms_and_both_cases_share_one_key() {
        let composed = "R\u{e9}sz.jpg";
        let decomposed = "re\u{301}sz.jpg";
        assert_eq!(fold_name(composed), fold_name(decomposed));
        assert_eq!(fold_name(decomposed), "r\u{e9}sz.jpg");
    }

    #[test]
    fn only_a_difference_in_form_makes_a_look_alike() {
        assert!(differ_only_in_form("caf\u{e9}", "cafe\u{301}"));
        assert!(
            !differ_only_in_form("caf\u{e9}", "caf\u{e9}"),
            "one spelling is no pair"
        );
        assert!(!differ_only_in_form("Report", "report"), "case reads as two names");
        assert!(
            !differ_only_in_form("Caf\u{e9}", "cafe\u{301}"),
            "and so does case plus form"
        );
        assert!(!differ_only_in_form("a.txt", "b.txt"));
    }

    #[test]
    fn composing_borrows_what_is_already_composed() {
        assert!(matches!(composed("plain.txt"), Cow::Borrowed(_)));
        assert!(matches!(composed("caf\u{e9}"), Cow::Borrowed(_)));
        assert_eq!(composed("cafe\u{301}"), "caf\u{e9}");
    }

    #[test]
    fn comparing_orders_names_the_way_their_host_keys_sort() {
        // The index's collation and its stored key must never disagree, or a
        // lookup by key misses a row the collation placed.
        let names = [
            "a",
            "B",
            "b",
            "Report.txt",
            "report.TXT",
            "caf\u{e9}",
            "cafe\u{301}",
            "\u{c9}t\u{e9}",
            "",
        ];
        for a in names {
            for b in names {
                assert_eq!(
                    compare_for_comparison(a, b),
                    normalize_for_comparison(a).cmp(&normalize_for_comparison(b)),
                    "{a:?} vs {b:?}"
                );
            }
        }
    }

    #[test]
    fn every_form_lists_each_unicode_spelling_once_starting_with_the_given_one() {
        assert_eq!(every_form("/Volumes/share/repo"), ["/Volumes/share/repo"]);
        assert_eq!(every_form("caf\u{e9}"), ["caf\u{e9}", "cafe\u{301}"]);
        assert_eq!(every_form("cafe\u{301}"), ["cafe\u{301}", "caf\u{e9}"]);
        // A mixed spelling is neither form, so all three are distinct.
        assert_eq!(
            every_form("caf\u{e9}/cafe\u{301}"),
            [
                "caf\u{e9}/cafe\u{301}",
                "caf\u{e9}/caf\u{e9}",
                "cafe\u{301}/cafe\u{301}"
            ]
        );
    }

    #[test]
    fn folding_ascii_and_folding_through_the_normalizer_agree() {
        // The ASCII fast path is an optimization, not a second rule.
        for name in ["Notes.TXT", "a-b_c 1.txt", "UPPER", ""] {
            assert_eq!(
                fold_name(name),
                name.nfc().flat_map(char::to_lowercase).collect::<String>(),
                "the ASCII shortcut must answer what the general path answers"
            );
        }
    }
}
