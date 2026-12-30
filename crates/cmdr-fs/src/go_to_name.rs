//! "Go to folder" (⌘G) by name: which folders a typed name offers, and in what order.
//!
//! Pure: the visits, the recents, what the text names in the current folder, the folders on
//! screen, and the time all come in as arguments ([`Known`]), so the whole ranking is one table test
//! (`go_to_name_test.rs`). Two hosts call [`rank`]: the desktop
//! (`apps/desktop/src-tauri/src/go_to_path/by_name.rs`) and the browser demo
//! (`crates/cmdr-demo/src/go_to.rs`). A PATH never comes here; `crate::go_to_path` has those.
//!
//! ❗ **Tuning the order means changing [`FADES`] and [`Tier`], and nothing else.**
//!
//! What counts as a match: the text as typed inside the folder's own name, or, for several
//! words, every word somewhere in the name or the path above it, at least one of them in the
//! name. Case and accents don't count.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use serde::Serialize;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};

use crate::app_path::{AppPath, AppPathBuf, PathArithmetic, PathKind};
use crate::name_fold::normalize_for_comparison;

const HOUR: u64 = 3_600;
const DAY: u64 = 24 * HOUR;

/// How much a visit count is worth by the age of the last visit: younger than the first
/// number (seconds), times the second.
const FADES: [(u64, f64); 3] = [(HOUR, 4.0), (DAY, 2.0), (7 * DAY, 0.5)];

/// What a count is worth once its last visit is older than every row of [`FADES`].
const FADED: f64 = 0.25;

/// The groups the list is made of, in the order they show. Inside one, visited folders go by
/// their faded count, and recents nobody counted visits to come after them, the best match first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    /// The recent whose number was typed.
    Digit,
    /// What the text names in the current folder.
    Relative,
    /// Visited or a recent, and matching from the start of a word.
    Visited,
    /// Visited or a recent, and matching only mid-word.
    VisitedMidWord,
    /// In the focused pane, and matching.
    OnScreen,
    /// The folder the person is already in.
    Here,
}

/// The most rows an answer holds.
pub const MAX_ROWS: usize = 60;

/// The most folders on screen a ranking is handed: enough to fill the list and know of one more,
/// also when every row above them is one of theirs.
pub const MOST_ON_SCREEN: usize = 2 * MAX_ROWS + 1;

/// One folder the person opened before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visited {
    /// The folder.
    pub path: AppPathBuf,
    /// How often it was opened.
    pub count: u32,
    /// When it was last opened, in Unix seconds.
    pub last_secs: u64,
}

/// One place the person went to from the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recent {
    /// The folder or file.
    pub path: AppPathBuf,
    /// Whether it's a file.
    pub is_file: bool,
}

impl Recent {
    fn kind(&self) -> PlaceKind {
        if self.is_file {
            PlaceKind::File
        } else {
            PlaceKind::Folder
        }
    }
}

/// What the text names in the current folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedHere {
    /// The folder or file.
    pub path: AppPathBuf,
    /// Which of the two.
    pub kind: PlaceKind,
}

/// A server or a phone, by the name a person knows it by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedPlace {
    /// Where its paths start.
    pub root: AppPathBuf,
    /// What the app calls it.
    pub name: String,
}

/// Everything a ranking reads besides the text.
// DEFAULT-OK: nothing known yet, so nothing is offered; no field claims a fact about a disk.
#[derive(Debug, Clone, Copy, Default)]
pub struct Known<'a> {
    /// The focused pane's folder, `None` when the pane shows no real one.
    pub here: Option<&'a AppPath>,
    /// The home folder as an app path: what a shown path starts with `~` for.
    pub home: Option<&'a AppPath>,
    /// The servers and phones: what a path on one starts with, in place of its address.
    pub places: &'a [NamedPlace],
    /// What the text names under `here`.
    pub named_here: Option<&'a NamedHere>,
    /// The dialog's recents, newest first: row 1 is the digit `1`.
    pub recents: &'a [Recent],
    /// The visited folders on drives that are connected now.
    pub visited: &'a [Visited],
    /// The folders in the focused pane the text matches ([`matching_on_screen`]).
    pub on_screen: &'a [AppPathBuf],
    /// The time, in Unix seconds.
    pub now_secs: u64,
}

/// What a row leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PlaceKind {
    /// A folder to go into.
    Folder,
    /// A file to put the cursor on.
    File,
}

/// A stretch of shown text, and whether the typed text matched it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TextPart {
    /// The text.
    pub text: String,
    /// Whether to emphasize it.
    pub matched: bool,
}

/// One row of the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FoundPlace {
    /// Where the row leads, as an app path.
    pub path: String,
    /// A folder or a file.
    pub kind: PlaceKind,
    /// Its own name, as a person reads it.
    pub name: Vec<TextPart>,
    /// The folder it's in, as a person reads it, the home folder as `~`. Empty at a root.
    pub parent: Vec<TextPart>,
    /// The number that picked it, for a recent.
    pub digit: Option<u8>,
    /// Whether it's here for its visits, which the person can have forgotten.
    pub visited: bool,
    /// Whether the person is in it already.
    pub here: bool,
}

/// The answer to one typed name.
// DEFAULT-OK: no rows, which is the answer to an empty text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ranked {
    /// Best first, at most [`MAX_ROWS`].
    pub rows: Vec<FoundPlace>,
    /// Whether more matched than fit.
    pub more: bool,
}

/// The places `text` offers, best first.
///
/// `is_gone` says a visited folder or a recent isn't there any more, and leaves it out. It's asked in
/// ranking order and only for rows that would show, so a host can afford to look.
pub fn rank(text: &str, known: &Known<'_>, mut is_gone: impl FnMut(&AppPath) -> bool) -> Ranked {
    let query = Query::parse(text);
    if query.phrase.is_empty() {
        return Ranked::default();
    }
    let mut candidates = candidates(text, &query, known);
    candidates.sort_by(|a, b| {
        a.tier
            .cmp(&b.tier)
            .then(b.score.total_cmp(&a.score))
            .then(a.quality.cmp(&b.quality))
            .then(a.recent.cmp(&b.recent))
            .then_with(|| a.path.wire().cmp(&b.path.wire()))
    });

    let here_key = known.here.map(key);
    let mut seen: HashMap<String, &AppPath> = HashMap::new();
    let mut ranked = Ranked::default();
    for candidate in candidates {
        let key = key(candidate.path);
        // One folder is one row, but a server can hold `Burst` and `burst`, and the pane shows both.
        let two_of_the_panes = |shown: &AppPath| {
            candidate.tier == Tier::OnScreen && *shown != *candidate.path && is_listed(shown, known.on_screen)
        };
        if seen.get(&key).is_some_and(|shown| !two_of_the_panes(shown)) {
            continue;
        }
        let from_memory = matches!(candidate.tier, Tier::Visited | Tier::VisitedMidWord);
        if ranked.rows.len() == MAX_ROWS {
            ranked.more = true;
            break;
        }
        if from_memory && is_gone(candidate.path) {
            continue;
        }
        seen.entry(key.clone()).or_insert(candidate.path);
        ranked.rows.push(candidate.row(here_key.as_ref() == Some(&key), known));
    }
    ranked
}

/// The best of `folders` (each one's name as a person reads it, and its path) for `text`: what a
/// host hands [`rank`] as [`Known::on_screen`], over what else it has `known`. One pass that copies only what it keeps, so a pane
/// of 100,000 folders costs a keystroke a few milliseconds.
///
/// `goes_to` says where going to a row's folder leads, for a pane whose rows name it another way,
/// and `None` when no path does. It's asked only of the ones that would be kept.
pub fn matching_on_screen<'a>(
    text: &str,
    folders: impl Iterator<Item = (Cow<'a, str>, &'a AppPath)>,
    known: &Known<'_>,
    goes_to: impl Fn(&AppPath) -> Option<AppPathBuf>,
) -> Vec<AppPathBuf> {
    let query = Query::parse(text);
    if query.phrase.is_empty() {
        return Vec::new();
    }
    // The same few accented letters come up in every name, and folding one costs more than the match.
    let mut folds: HashMap<char, char> = HashMap::new();
    let mut fold_once = |c: char| match c {
        _ if c.is_ascii() => fold(c),
        _ => *folds.entry(c).or_insert_with(|| fold(c)),
    };
    let mut best: Vec<(Quality, Cow<'a, str>, AppPathBuf)> = Vec::with_capacity(MOST_ON_SCREEN + 1);
    for (name, path) in folders {
        if !query.can_match(&name) {
            continue;
        }
        let above = || goes_to(path).map_or_else(|| Text::new(""), |path| shown_parent(&path, known));
        let Some(matched) = query.matches(&Text::folded_with(&name, &mut fold_once), above) else {
            continue;
        };
        let at = best.partition_point(|kept| (kept.0, &kept.1) <= (matched.quality, &name));
        if at < MOST_ON_SCREEN
            && let Some(goes_to) = goes_to(path)
        {
            best.insert(at, (matched.quality, name, goes_to));
            best.truncate(MOST_ON_SCREEN);
        }
    }
    best.into_iter().map(|(_, _, path)| path).collect()
}

/// How much a folder's visits count for now.
fn score(visited: &Visited, now_secs: u64) -> f64 {
    let age = now_secs.saturating_sub(visited.last_secs);
    let worth = FADES.iter().find(|(younger_than, _)| age < *younger_than);
    f64::from(visited.count) * worth.map_or(FADED, |(_, worth)| *worth)
}

/// What makes two paths one row.
fn key(path: &AppPath) -> String {
    normalize_for_comparison(&path.wire())
}

/// Whether two paths are one row. Folding is the slow part, and asked of every visited folder,
/// so plain text of another length answers without it.
fn is_same(a: &AppPath, b: &AppPath) -> bool {
    let (one, other) = (a.wire(), b.wire());
    if one.is_ascii() && other.is_ascii() && one.len() != other.len() {
        return false;
    }
    one == other || normalize_for_comparison(&one) == normalize_for_comparison(&other)
}

/// Whether `folders` holds `path`, spelled exactly so.
fn is_listed(path: &AppPath, folders: &[AppPathBuf]) -> bool {
    folders.iter().any(|folder| **folder == *path)
}

/// A row before the order is known.
struct Candidate<'a> {
    path: &'a AppPath,
    kind: PlaceKind,
    tier: Tier,
    score: f64,
    quality: Quality,
    name: Text,
    matched: Matched,
    digit: Option<u8>,
    visited: bool,
    /// Its place among the recents, newest first: 0 for a row that's here for another reason.
    recent: usize,
}

impl Candidate<'_> {
    fn row(self, here: bool, known: &Known<'_>) -> FoundPlace {
        FoundPlace {
            path: self.path.wire().into_owned(),
            kind: self.kind,
            name: self.name.parts(&self.matched.in_name),
            parent: shown_parent(self.path, known).parts(&self.matched.in_parent),
            digit: self.digit,
            visited: self.visited,
            here,
        }
    }
}

fn candidates<'a>(text: &str, query: &Query, known: &Known<'a>) -> Vec<Candidate<'a>> {
    let mut found = Vec::new();
    let place = |path: &'a AppPath, tier: Tier| {
        let name = shown_name(path, known);
        let matched = query.matches(&name, || shown_parent(path, known)).unwrap_or_default();
        Candidate {
            path,
            kind: PlaceKind::Folder,
            tier,
            score: 0.0,
            quality: matched.quality,
            name,
            matched,
            digit: None,
            visited: false,
            recent: 0,
        }
    };

    if let Some((digit, recent)) = recent_by_digit(text, known.recents) {
        found.push(Candidate {
            digit: Some(digit),
            kind: recent.kind(),
            ..place(&recent.path, Tier::Digit)
        });
    }

    let named_here = known
        .named_here
        .filter(|named| known.here.is_none_or(|here| !is_same(&named.path, here)));
    let visit_to = |path: &AppPath| known.visited.iter().find(|visited| is_same(&visited.path, path));
    if let Some(named) = named_here {
        let visit = visit_to(&named.path);
        // Typed text keeps its own case, so a disk that ignores case answers `downloads` for
        // `Downloads`: a visit or the pane knows how the folder is really spelled.
        let respelled = || {
            let on_screen = || known.on_screen.iter().find(|folder| is_same(folder, &named.path));
            visit.map(|visited| &visited.path).or_else(on_screen)
        };
        let path = if is_listed(&named.path, known.on_screen) {
            &named.path
        } else {
            respelled().unwrap_or(&named.path)
        };
        found.push(Candidate {
            kind: named.kind,
            visited: visit.is_some(),
            ..place(path, Tier::Relative)
        });
    }

    for visited in known.visited {
        let name = shown_name(&visited.path, known);
        let Some(matched) = query.matches(&name, || shown_parent(&visited.path, known)) else {
            continue;
        };
        if known.here.is_some_and(|here| is_same(&visited.path, here)) {
            continue;
        }
        found.push(Candidate {
            path: &visited.path,
            kind: PlaceKind::Folder,
            tier: if matched.starts_a_word {
                Tier::Visited
            } else {
                Tier::VisitedMidWord
            },
            score: score(visited, known.now_secs),
            quality: matched.quality,
            name,
            matched,
            digit: None,
            visited: true,
            recent: 0,
        });
    }

    for (at, recent) in known.recents.iter().enumerate() {
        let row = place(&recent.path, Tier::Visited);
        if row.quality == Quality::None || known.here.is_some_and(|here| is_same(&recent.path, here)) {
            continue;
        }
        found.push(Candidate {
            kind: recent.kind(),
            tier: if row.matched.starts_a_word {
                Tier::Visited
            } else {
                Tier::VisitedMidWord
            },
            recent: at,
            ..row
        });
    }

    found.extend(known.on_screen.iter().map(|folder| place(folder, Tier::OnScreen)));

    if let Some(path) = known.here {
        let row = place(path, Tier::Here);
        if row.quality != Quality::None {
            found.push(Candidate {
                visited: visit_to(path).is_some(),
                ..row
            });
        }
    }
    found
}

/// The recent a lone digit stands for: `1` to `9`, then `0` for the tenth.
fn recent_by_digit<'a>(text: &str, recents: &'a [Recent]) -> Option<(u8, &'a Recent)> {
    let mut chars = text.trim().chars();
    let (Some(typed), None) = (chars.next(), chars.next()) else {
        return None;
    };
    let digit = u8::try_from(typed.to_digit(10)?).ok()?;
    let index = if digit == 0 { 9 } else { usize::from(digit) - 1 };
    recents.get(index).map(|recent| (digit, recent))
}

/// How well a name matches: a tiebreak between folders visited alike.
// DEFAULT-OK: `None` says the text didn't match, which is what an unmatched row is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Quality {
    /// The whole name.
    Exact,
    /// The name starts with it.
    Start,
    /// A word in the name starts with it.
    WordStart,
    /// It's in the middle of a word.
    MidWord,
    /// The words are apart in the name.
    WordsApart,
    /// Some words are only in the folders above.
    WordsAbove,
    /// No match at all: a row that's here for another reason.
    #[default]
    None,
}

/// Where the typed text matched, as character positions.
// DEFAULT-OK: no match, no positions.
#[derive(Debug, Default)]
struct Matched {
    quality: Quality,
    starts_a_word: bool,
    in_name: Vec<Range<usize>>,
    in_parent: Vec<Range<usize>>,
}

/// The typed text, folded.
struct Query {
    phrase: Vec<char>,
    words: Vec<Vec<char>>,
}

impl Query {
    /// Words come apart at spaces and `/`; quotes keep them together.
    fn parse(text: &str) -> Self {
        let folded = Text::new(text.trim()).folded;
        if let Some(('"', quoted)) = folded.split_first() {
            let end = quoted.iter().position(|c| *c == '"').unwrap_or(quoted.len());
            let phrase = quoted[..end].to_vec();
            return Self {
                words: vec![phrase.clone()],
                phrase,
            };
        }
        Self {
            words: folded
                .split(|c| c.is_whitespace() || *c == '/')
                .filter(|word| !word.is_empty())
                .map(<[char]>::to_vec)
                .collect(),
            phrase: folded,
        }
    }

    /// Whether a name could match, asked before anything is copied: most names in a full folder
    /// don't, and an ASCII one says so at once.
    fn can_match(&self, name: &str) -> bool {
        !name.is_ascii()
            || self.words.iter().any(|word| {
                name.as_bytes()
                    .windows(word.len())
                    .any(|window| window.iter().zip(word).all(|(byte, c)| fold(char::from(*byte)) == *c))
            })
    }

    /// Matches a folder's `name`, and `parent` (the folder it's in) only when words are left over:
    /// most names don't match at all, and making the parent's text costs more than looking.
    fn matches(&self, name: &Text, parent: impl FnOnce() -> Text) -> Option<Matched> {
        let mut spots = name.find_all(&self.phrase).peekable();
        if let Some(first) = spots.peek().copied() {
            let at_a_word = spots.find(|at| name.starts_a_word(*at));
            let at = at_a_word.unwrap_or(first);
            return Some(Matched {
                quality: match at_a_word {
                    Some(0) if name.folded.len() == self.phrase.len() => Quality::Exact,
                    Some(0) => Quality::Start,
                    Some(_) => Quality::WordStart,
                    None => Quality::MidWord,
                },
                starts_a_word: at_a_word.is_some(),
                in_name: std::iter::once(at..at + self.phrase.len()).collect(),
                in_parent: Vec::new(),
            });
        }
        if self.words.len() < 2 {
            return None;
        }
        let mut matched = Matched::default();
        let mut left_over = Vec::new();
        for word in &self.words {
            if let Some(at) = name.find_all(word).next() {
                matched.starts_a_word |= name.starts_a_word(at);
                matched.in_name.push(at..at + word.len());
            } else {
                left_over.push(word);
            }
        }
        if matched.in_name.is_empty() {
            return None;
        }
        if !left_over.is_empty() {
            let parent = parent();
            for word in left_over {
                // The last spot: the closest folder above is the one a person means.
                let at = parent.find_all(word).last()?;
                matched.in_parent.push(at..at + word.len());
            }
        }
        matched.quality = if matched.in_parent.is_empty() {
            Quality::WordsApart
        } else {
            Quality::WordsAbove
        };
        Some(matched)
    }
}

/// A place's own name, as its row shows it. A root has none, so it goes by its server's or
/// phone's name, or else by its path.
fn shown_name(path: &AppPath, known: &Known<'_>) -> Text {
    let at_a_root = |place: &&NamedPlace| {
        path.strip_volume_prefix(&place.root)
            .is_some_and(|below| below.is_empty())
    };
    match place_of(path, known).filter(at_a_root) {
        Some(place) => Text::new(&place.name),
        None => Text::new(&path.shown_name().unwrap_or_else(|| path.shown())),
    }
}

/// The folder a place is in, as its row shows it. Empty at a root.
fn shown_parent(path: &AppPath, known: &Known<'_>) -> Text {
    let Some(parent) = path.parent() else {
        return Text::new("");
    };
    match place_of(path, known) {
        // The root of a phone's storage has a folder above it, but only in its address.
        Some(place) if place_of(parent, known) != Some(place) => Text::new(""),
        Some(place) => Text::new(&on_place(parent, place)),
        None => Text::new(&with_tilde(parent, known.home)),
    }
}

/// The server or phone holding `path`: the deepest root wins, a bucket's over its account's.
fn place_of<'a>(path: &AppPath, known: &Known<'a>) -> Option<&'a NamedPlace> {
    if path.kind() != PathKind::Scheme {
        return None;
    }
    let holding = known.places.iter().filter(|place| path.is_on_volume(&place.root));
    holding.max_by_key(|place| place.root.wire().len())
}

/// `path` on `place` as a person reads it: `Test phone/DCIM`. The dialog's twin is `place-names.ts`.
fn on_place(path: &AppPath, place: &NamedPlace) -> String {
    let (shown, root) = (path.shown(), place.root.shown());
    let below = shown.strip_prefix(root.trim_end_matches('/')).unwrap_or_default();
    format!("{}{}", place.name, below.trim_end_matches('/'))
}

/// `path` as a person reads it, a leading home folder as `~`.
fn with_tilde(path: &AppPath, home: Option<&AppPath>) -> String {
    let shown = path.shown();
    let below = home
        .filter(|home| !home.is_root())
        .and_then(|home| shown.strip_prefix(&*home.shown()).map(str::to_owned));
    match below {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => shown.into_owned(),
    }
}

/// A text and its folded twin, character for character, so a match in one is a stretch of
/// the other.
struct Text {
    shown: Vec<char>,
    folded: Vec<char>,
}

impl Text {
    fn new(text: &str) -> Self {
        Self::folded_with(text, fold)
    }

    /// [`Self::new`], over a `fold` the caller can speed up.
    fn folded_with(text: &str, mut fold: impl FnMut(char) -> char) -> Self {
        let shown: Vec<char> = if text.is_ascii() || is_nfc_quick(text.chars()) == IsNormalized::Yes {
            text.chars().collect()
        } else {
            text.nfc().collect()
        };
        let folded = shown.iter().map(|c| fold(*c)).collect();
        Self { shown, folded }
    }

    /// Every place `needle` starts at, first one first.
    fn find_all<'a>(&'a self, needle: &'a [char]) -> impl Iterator<Item = usize> + 'a {
        self.folded
            .windows(needle.len().max(1))
            .enumerate()
            .filter(move |(_, window)| *window == needle)
            .map(|(at, _)| at)
    }

    /// Whether a word starts at `at`: at the front, after a separator, at a camelCase hump,
    /// or where letters and digits meet.
    fn starts_a_word(&self, at: usize) -> bool {
        let Some(before) = at.checked_sub(1).map(|before| self.shown[before]) else {
            return true;
        };
        let first = self.shown[at];
        !before.is_alphanumeric()
            || (before.is_lowercase() && first.is_uppercase())
            || before.is_numeric() != first.is_numeric()
    }

    fn parts(&self, matched: &[Range<usize>]) -> Vec<TextPart> {
        let mut parts: Vec<TextPart> = Vec::new();
        for (at, c) in self.shown.iter().enumerate() {
            let matched = matched.iter().any(|spot| spot.contains(&at));
            match parts.last_mut() {
                Some(part) if part.matched == matched => part.text.push(*c),
                _ => parts.push(TextPart {
                    text: c.to_string(),
                    matched,
                }),
            }
        }
        parts
    }
}

/// `c` without its accent and in lowercase, when that's still one character.
fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut bare = std::iter::once(c)
        .nfd()
        .filter(|part| !is_combining_mark(*part))
        .flat_map(char::to_lowercase);
    match (bare.next(), bare.next()) {
        (Some(only), None) => only,
        _ => c,
    }
}

#[cfg(test)]
#[path = "go_to_name_test.rs"]
mod tests;
