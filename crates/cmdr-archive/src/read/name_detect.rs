//! Recognizes a Cyrillic, Chinese, Korean, or EUC-JP encoding from an archive's
//! undecoded names alone, for a tar or a cabinet, which don't say (#2216).
//!
//! `chardetng` makes the guess, but it was built for web pages: on a few short
//! names it takes `ñu` for Big5 and `öççü` for GBK. A wrong guess is what an
//! extract writes to disk, so it counts only when the names hold a word no
//! Western European language explains, and no word that one plainly does.
//! `DETAILS.md` § "Filename encoding" has what each rule was measured on.

use std::collections::HashSet;

use chardetng::EncodingDetector;
use encoding_rs::{BIG5, EUC_JP, EUC_KR, Encoding, GBK, IBM866, ISO_8859_5, KOI8_U, WINDOWS_1251, WINDOWS_1252};

/// The most name bytes the detector reads. It takes some 0.2 s per MiB at its
/// slowest, and an archive may hold 256 MiB of names; a few names settle it.
const MAX_DETECTOR_BYTES: usize = 1024 * 1024;

/// The shortest stretch of non-ASCII bytes that may say "another script": two
/// two-byte characters, or a four-letter Cyrillic word.
const MIN_FOREIGN_RUN: usize = 4;

/// How many different characters the names must hold in the guessed encoding: two
/// or three names, or one long one. With fewer, these encodings' byte patterns
/// overlap too much to tell them apart (`각색` in EUC-KR is `唖事` in EUC-JP). A
/// wrong name that looks real is worse than gibberish, which anyone can see is
/// wrong, and can still turn back.
const MIN_DISTINCT_CHARS: usize = 6;

/// The same for ISO-8859-5, which wrote few disks and whose capitals are the very
/// bytes most Chinese and Korean characters start with.
const MIN_DISTINCT_CHARS_ISO_8859_5: usize = 12;

/// The accented letters each Western European language writes, Hungarian's and
/// Turkish's as Windows-1252 shows them. One set per language, not one for all:
/// most Cyrillic words are Windows-1252 letters too, of no single language.
const ACCENTED_LETTERS: [&str; 12] = [
    "äöüßé",             // German
    "åäöæøéü",           // Danish, Finnish, Norwegian, Swedish
    "áðéíóúýþæö",        // Icelandic, Faroese
    "àâäçéèêëîïôöœùûüÿ", // French
    "áéíóúñüç",          // Spanish
    "àçèéíïòóúü·",       // Catalan (its `l·l` counts as a letter)
    "àáâãçéêíóôõúü",     // Portuguese
    "àèéìíòóùúî",        // Italian
    "áéíóöúüõû",         // Hungarian (`ő` and `ű` show as `õ` and `û`)
    "çöüðýþâîû",         // Turkish (`ğ`, `ı`, and `ş` show as `ð`, `ý`, and `þ`)
    "ëïéèöüóáç",         // Dutch
    "õäöüšž",            // Estonian
];

/// The encoding `names` are in, when it's plainly one of [`recognized`], every name
/// reads cleanly in it, and they hold enough to tell. `None` when unsure.
pub(super) fn detect<B: AsRef<[u8]>>(names: impl Iterator<Item = B> + Clone) -> Option<&'static Encoding> {
    if !names.clone().any(|name| holds_foreign_word(name.as_ref())) {
        return None;
    }
    let guess = guess(names.clone());
    let fits = |name: &[u8]| {
        guess
            .decode_without_bom_handling_and_without_replacement(name)
            .is_some_and(|text| !(holds_western_word(name) && mixes_ascii_letters(&text)))
    };
    let taken = recognized(guess) && names.clone().all(|name| fits(name.as_ref())) && holds_enough(names, guess);
    taken.then_some(guess)
}

/// Whether `names` hold enough different characters outside ASCII to trust `guess`,
/// a capital and its small letter counting once.
fn holds_enough<B: AsRef<[u8]>>(names: impl Iterator<Item = B>, guess: &'static Encoding) -> bool {
    let enough = if guess == ISO_8859_5 {
        MIN_DISTINCT_CHARS_ISO_8859_5
    } else {
        MIN_DISTINCT_CHARS
    };
    let mut seen = HashSet::new();
    for name in names {
        let text = guess.decode_without_bom_handling(name.as_ref()).0;
        seen.extend(text.chars().filter(|c| !c.is_ascii()).flat_map(char::to_lowercase));
        if seen.len() >= enough {
            return true;
        }
    }
    false
}

/// Whether a guess may be taken. ❗ Any other answer (a Central European, Greek,
/// or Turkish code page) loses more than it gains on short names: `Tromsø`
/// becomes `Tromsų`, `Þingvellir` `Ţingvellir`.
fn recognized(encoding: &'static Encoding) -> bool {
    [WINDOWS_1251, KOI8_U, IBM866, ISO_8859_5, GBK, BIG5, EUC_KR, EUC_JP].contains(&encoding)
}

/// `chardetng`'s answer for the names as one text, a name per line.
fn guess<B: AsRef<[u8]>>(names: impl Iterator<Item = B>) -> &'static Encoding {
    let mut detector = EncodingDetector::new();
    let mut fed = 0;
    for name in names {
        let name = name.as_ref();
        detector.feed(name, false);
        detector.feed(b"\n", false);
        fed += name.len();
        if fed >= MAX_DETECTOR_BYTES {
            break;
        }
    }
    detector.feed(b"", true);
    detector.guess(None, false)
}

/// Whether `name` holds a run of non-ASCII bytes too long for a Western word.
/// Signs (`½¼¾±`), one language's accents (`öççü`), and accents in code page
/// order (`àáâãäåæç`, the name of many a test file) aren't one.
fn holds_foreign_word(name: &[u8]) -> bool {
    name.split(u8::is_ascii)
        .any(|run| run.len() >= MIN_FOREIGN_RUN && !run.is_sorted() && !is_signs(run) && !is_one_languages_accents(run))
}

/// Whether no byte of `run` is a letter in Windows-1252, whose `ª`, `º`, and `µ`
/// count as signs.
fn is_signs(run: &[u8]) -> bool {
    let shown = WINDOWS_1252.decode_without_bom_handling(run).0;
    shown
        .chars()
        .all(|c| !c.is_alphabetic() || matches!(c, 'ª' | 'º' | 'µ'))
}

/// Whether `name` holds accented letters of one Western language next to an ASCII
/// letter, as `Tromsø` does.
fn holds_western_word(name: &[u8]) -> bool {
    let runs: Vec<&[u8]> = name.chunk_by(|a, b| a.is_ascii() == b.is_ascii()).collect();
    runs.windows(2).any(|pair| {
        let (accents, neighbor) = if pair[0][0].is_ascii() {
            (pair[1], pair[0].last())
        } else {
            (pair[0], pair[1].first())
        };
        neighbor.is_some_and(u8::is_ascii_alphabetic) && is_one_languages_accents(accents)
    })
}

/// Whether `text` puts an ASCII letter next to a character of another script. A
/// Big5 or GBK character's second byte can be an ASCII letter, so a name in one
/// looks like a Western word by its bytes ([`holds_western_word`]) but not here.
fn mixes_ascii_letters(text: &str) -> bool {
    text.chars()
        .zip(text.chars().skip(1))
        .any(|(a, b)| (a.is_ascii_alphabetic() && !b.is_ascii()) || (!a.is_ascii() && b.is_ascii_alphabetic()))
}

/// Whether every byte of `run` is, in Windows-1252, an accented letter of the
/// same Western language.
fn is_one_languages_accents(run: &[u8]) -> bool {
    let text = WINDOWS_1252.decode_without_bom_handling(run).0.to_lowercase();
    ACCENTED_LETTERS
        .iter()
        .any(|letters| text.chars().all(|letter| letters.contains(letter)))
}
