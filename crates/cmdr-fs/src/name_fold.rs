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
//! can), and [`composed`], the spelling a NEW name takes on a volume that asks. One
//! looser key rides beside them: [`collision_candidate_key`], a filter whose hits a caller
//! confirms on the volume (the conflict scan reads a destination once with it).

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
    let visible = name.chars().filter(|c| !hfs_ignores(*c));
    let mut key = String::with_capacity(name.len());
    for c in visible.collect::<String>().nfc().flat_map(char::to_lowercase) {
        match c {
            // The full case folds `to_lowercase` leaves apart, which APFS opens as one name (the long s,
            // sharp s, final sigma, and the Latin ligatures: `.con\u{fb01}g` opens `.config`).
            '\u{17f}' => key.push('s'),
            '\u{df}' => key.push_str("ss"),
            '\u{3c2}' => key.push('\u{3c3}'),
            '\u{fb00}' => key.push_str("ff"),
            '\u{fb01}' => key.push_str("fi"),
            '\u{fb02}' => key.push_str("fl"),
            '\u{fb03}' => key.push_str("ffi"),
            '\u{fb04}' => key.push_str("ffl"),
            '\u{fb05}' | '\u{fb06}' => key.push_str("st"),
            c => key.push(c),
        }
    }
    Cow::Owned(key)
}

/// The code points HFS+ ignores when it looks a name up (Apple TN1150's list): zero-width (non-)joiners and the
/// direction marks, the embedding controls, the deprecated format characters, and the BOM.
fn hfs_ignores(c: char) -> bool {
    matches!(c, '\u{200C}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{206A}'..='\u{206F}' | '\u{FEFF}')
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
    a != b && !(a.is_ascii() && b.is_ascii()) && !part_on_ascii(a, b) && a.nfc().eq(b.nfc())
}

/// Whether the first place `a` and `b` differ already makes them two names, read off bytes
/// so a walk over a big folder normalizes only names that could still be one: both go on
/// with an ASCII character there (a starter that is its own decomposition, so what follows
/// can't join them again), or one of them ends.
fn part_on_ascii(a: &str, b: &str) -> bool {
    a.bytes()
        .zip(b.bytes())
        .find(|(a, b)| a != b)
        .is_none_or(|(a, b)| a.is_ascii() && b.is_ascii())
}

/// Whether some other spelling can [`differ_only_in_form`] from `name`: it holds a non-ASCII
/// character, or one of the three ASCII ones that a character outside ASCII composes to
/// (`K` from the Kelvin sign, `;` from the Greek question mark, `` ` `` from the varia).
pub fn has_other_forms(name: &str) -> bool {
    name.bytes().any(|b| !b.is_ascii() || matches!(b, b'K' | b';' | b'`'))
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

/// A key LOOSE enough that any two names some filesystem may resolve to one entry share it:
/// case (full folds included: `ß`/`ss`, `ς`/`σ`), Unicode form, compatibility forms (`ﬁ`, `K`
/// the Kelvin sign, fullwidth letters), accents dropped, and the trailing dots and spaces a
/// Windows-backed share strips. Borrows for a lowercase ASCII name with nothing to trim.
///
/// ❗ A candidate filter only, ❌ never an answer: two names sharing it are only MAYBE one
/// entry, so a caller confirms each hit with a real lookup on the volume (the conflict scan
/// stats the name). Its one promise is the other direction: a name whose key isn't taken
/// can't collide, so the lookups it skips are lookups that would have missed.
pub fn collision_candidate_key(name: &str) -> Cow<'_, str> {
    let trimmed = name.trim_end_matches(['.', ' ']);
    if trimmed.is_ascii() {
        if trimmed.len() == name.len() && !name.bytes().any(|b| b.is_ascii_uppercase()) {
            return Cow::Borrowed(name);
        }
        return Cow::Owned(trimmed.to_ascii_lowercase());
    }
    Cow::Owned(loose_key(trimmed))
}

/// [`collision_candidate_key`]'s general path: compatibility-decomposed, lowercased, the
/// combining marks dropped, and the two full case folds `to_lowercase` leaves apart.
fn loose_key(name: &str) -> String {
    use unicode_normalization::char::is_combining_mark;
    let mut key = String::with_capacity(name.len());
    for c in name.nfkd().flat_map(char::to_lowercase) {
        match c {
            c if is_combining_mark(c) => {}
            '\u{3c2}' => key.push('\u{3c3}'),
            '\u{df}' => key.push_str("ss"),
            c => key.push(c),
        }
    }
    key
}

/// How a volume compares two names: what "the same place" means on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Folding {
    /// Case and Unicode form don't tell two names apart ([`fold_name`]'s key): APFS and NTFS by default,
    /// and SMB shares.
    Folded,
    /// Names are their exact bytes: a case-sensitive volume (ext4, a case-sensitive APFS).
    Exact,
}

impl Folding {
    /// Whether `a` and `b` are one name on a volume that compares this way.
    pub fn same_name(self, a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
        a == b || (self == Folding::Folded && fold_name(&a.to_string_lossy()) == fold_name(&b.to_string_lossy()))
    }
}

/// `path` below `base`, component by component with `folding`'s idea of one name: what remains (empty when
/// they're the same place), or `None` when `path` isn't below `base`.
///
/// A root `/a/b` doesn't hold `/a/bc`: the comparison is per component, ❌ never a text prefix.
pub fn strip_folded(path: &std::path::Path, base: &std::path::Path, folding: Folding) -> Option<std::path::PathBuf> {
    let mut rest = path.components();
    for part in base.components() {
        if !folding.same_name(rest.next()?.as_os_str(), part.as_os_str()) {
            return None;
        }
    }
    Some(rest.as_path().to_path_buf())
}

/// `path` with a leading `/System/Volumes/Data` (the Data volume's own spelling of `/`) removed, and a
/// leading `volumes` in any case spelled `Volumes`. Always compares folded: those two names are macOS's.
pub fn without_data_volume(path: &std::path::Path) -> std::path::PathBuf {
    let root = std::path::Path::new("/");
    if let Some(rest) = strip_folded(path, std::path::Path::new("/System/Volumes/Data"), Folding::Folded) {
        return root.join(rest);
    }
    if let Some(rest) = strip_folded(path, std::path::Path::new("/Volumes"), Folding::Folded) {
        return std::path::Path::new("/Volumes").join(rest);
    }
    path.to_path_buf()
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
    fn the_spellings_apfs_opens_as_one_name_share_a_key() {
        // (verified on APFS, `mkdir` then `test -e`, 2026-12-20): each of these opens the plain name.
        for (spelled, plain) in [
            ("Document\u{17f}", "Documents"),
            ("DOCUMENT\u{17f}", "documents"),
            (".\u{df}h", ".ssh"),
            (".\u{17f}sh", ".ssh"),
            (".\u{17f}\u{17f}h", ".ssh"),
            ("\u{3c2}x", "\u{3c3}x"),
            // The ligatures (verified on macOS 27.0.1, APFS, every code point tried between two letters,
            // 2026-12-24): these seven are all it folds to ASCII beside the ones above.
            ("sta\u{fb00}", "staff"),
            (".con\u{fb01}g", ".config"),
            ("\u{fb02}ow", "flow"),
            ("o\u{fb03}ce", "office"),
            ("ba\u{fb04}e", "baffle"),
            ("te\u{fb05}", "test"),
            ("te\u{fb06}", "test"),
        ] {
            assert_eq!(fold_name(spelled), fold_name(plain), "{spelled:?}");
        }
    }

    #[test]
    fn code_points_hfs_plus_ignores_never_split_a_name() {
        // `.g\u{200C}it` opens `.git` on HFS+ (CVE-2014-9390).
        assert_eq!(fold_name(".g\u{200C}it"), fold_name(".git"));
        assert_eq!(fold_name("a\u{feff}b"), fold_name("ab"));
    }

    #[test]
    fn a_root_holds_its_children_by_component_and_never_by_text_prefix() {
        use std::path::{Path, PathBuf};
        let strip = |p: &str, b: &str, f| strip_folded(Path::new(p), Path::new(b), f);
        assert_eq!(strip("/a/b/c", "/a/b", Folding::Folded), Some(PathBuf::from("c")));
        assert_eq!(strip("/a/b", "/a/b", Folding::Folded), Some(PathBuf::new()));
        assert_eq!(strip("/a/bc", "/a/b", Folding::Folded), None);
        assert_eq!(strip("/a", "/a/b", Folding::Folded), None);
    }

    #[test]
    fn folding_decides_whether_case_and_unicode_form_tell_names_apart() {
        use std::path::Path;
        let composed = Path::new("/h/Caf\u{e9}/x");
        let decomposed = Path::new("/h/cafe\u{301}");
        assert!(strip_folded(composed, decomposed, Folding::Folded).is_some());
        assert!(strip_folded(composed, decomposed, Folding::Exact).is_none());
        assert!(strip_folded(Path::new("/A/b"), Path::new("/a"), Folding::Folded).is_some());
        assert!(strip_folded(Path::new("/A/b"), Path::new("/a"), Folding::Exact).is_none());
        assert!(strip_folded(Path::new("/a/b"), Path::new("/a"), Folding::Exact).is_some());
    }

    #[test]
    fn the_data_volume_and_a_lowercase_volumes_read_as_the_plain_spelling() {
        use std::path::{Path, PathBuf};
        assert_eq!(
            without_data_volume(Path::new("/system/volumes/DATA/Users/test_user_1")),
            PathBuf::from("/Users/test_user_1")
        );
        assert_eq!(
            without_data_volume(Path::new("/volumes/Share/a")),
            PathBuf::from("/Volumes/Share/a")
        );
        assert_eq!(without_data_volume(Path::new("/tmp/a")), PathBuf::from("/tmp/a"));
    }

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
    fn a_pair_that_parts_early_still_compares_as_the_normalizer_does() {
        let names = [
            "a",
            "ab",
            "caf\u{e9}",
            "cafe\u{301}",
            "cafe",
            "cafe\u{301}s",
            "caf\u{e9}s",
            "\u{1ead}",
            "a\u{302}\u{323}",
            "a\u{323}\u{302}",
            "K",
            "\u{212a}",
            "\u{37e}",
            ";",
            "\u{ac00}",
            "\u{1100}\u{1161}",
            "\u{304c}",
            "\u{304b}\u{3099}",
            "\u{304b}",
            "=\u{338}",
            "\u{2260}",
            "=",
            "x\u{301}",
            "\u{301}",
            "",
        ];
        for a in names {
            for b in names {
                let whole = a != b && a.nfc().eq(b.nfc());
                assert_eq!(differ_only_in_form(a, b), whole, "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn only_three_ascii_characters_have_a_form_outside_ascii() {
        for c in '\u{80}'..=char::MAX {
            let mut buffer = [0; 4];
            let composed: String = c.encode_utf8(&mut buffer).nfc().collect();
            for ascii in composed.chars().filter(char::is_ascii) {
                // A character that decomposes to ASCII plus marks isn't composed ASCII alone.
                if composed.is_ascii() {
                    assert!(has_other_forms(&ascii.to_string()), "{c:?} composes to {ascii:?}");
                }
            }
        }
        assert!(has_other_forms("caf\u{e9}") && has_other_forms("cafe\u{301}"));
        assert!(!has_other_forms("Report 2026.txt"));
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
    fn every_spelling_a_filesystem_may_read_as_one_name_shares_a_candidate_key() {
        let groups: [&[&str]; 7] = [
            &["Report.TXT", "report.txt", "REPORT.txt"],
            &["caf\u{e9}.txt", "cafe\u{301}.txt", "CAF\u{c9}.TXT"],
            &["\u{3a3}\u{3c3}\u{3c2}", "\u{3c3}\u{3c3}\u{3c3}"],
            &["stra\u{df}e", "STRASSE", "strasse"],
            &["\u{212a}elvin", "kelvin"],
            &["\u{fb01}le", "file", "\u{ff26}ILE"],
            &["notes.", "notes ", "notes. .", "notes"],
        ];
        for group in groups {
            let key = collision_candidate_key(group[0]);
            for other in &group[1..] {
                assert_eq!(collision_candidate_key(other), key, "{:?} vs {other:?}", group[0]);
            }
        }
        assert_ne!(collision_candidate_key("a.txt"), collision_candidate_key("b.txt"));
    }

    #[test]
    fn the_ascii_candidate_key_borrows_and_agrees_with_the_general_path() {
        assert!(matches!(
            collision_candidate_key("plain.txt"),
            Cow::Borrowed("plain.txt")
        ));
        for name in ["Notes.TXT", "a-b_c 1.txt", "UPPER", "", "trailing.. ", "~LONGFI~1.TXT"] {
            assert_eq!(
                collision_candidate_key(name),
                loose_key(name.trim_end_matches(['.', ' '])),
                "the ASCII shortcut must answer what the general path answers: {name:?}"
            );
        }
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
