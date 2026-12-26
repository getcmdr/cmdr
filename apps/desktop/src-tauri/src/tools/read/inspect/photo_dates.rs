//! `photoDates`: when the photos inside an archive were taken, in one call, so a 300-photo
//! zip dates in one row instead of 300 extractions.
//!
//! Every photo and video under the listed folder, at any depth, is a candidate
//! (`cmdr_media_meta::media_kind`). A name that carries a date (`IMG_20261128_143012`,
//! `IMG-20261128-WA0001`) dates its entry for free (`cmdr_media_meta::date_in_name`); a
//! photo whose name doesn't is read: a bounded PREFIX of its bytes, decompressed only that
//! far, parsed in memory by the one EXIF reader (`cmdr_media_meta::read_photo`), never
//! extracted to disk. EXIF sits at the start of every format it reads, so a photo whose
//! block isn't in the prefix reads as undated, said plainly, never guessed.
//!
//! Before any entry's bytes are read: the sensitive-content gate on its full path, its
//! encrypted flag, and the viewer's 256 MiB refuse-before-extract cap. A random-access
//! archive (zip) opens each entry on its own; a sequential one (a solid 7z, a compressed tar)
//! is decoded ONCE over every wanted entry, as `one_pass.rs` does. Reading stops at the
//! path's cancel flag (the runner's deadline), a byte budget, or an entry cap, and the
//! section says which (`stopped`) and how many photos it left unread.
//!
//! GPS never rides along unless `fields` names it; with no `fields` an entry carries its
//! date and nothing else.

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_archive::{ArchiveIndex, ArchiveNode, ArchiveVolume};
use cmdr_fs::app_path::{AppNameBuf, AppPathBuf, PathArithmetic};
use cmdr_media_meta::{MediaKind, NameDate, date_in_name, media_kind, read_photo};
use serde::Serialize;

use super::archive_entries::walk_below;
use super::exif::{ExifFacts, ExifField, ExifFields, exif_facts};
use super::{MAX_WINDOW_CHARS, MediaAsk};
use crate::security_log::ContentTool;
use crate::tools::sensitive::{self, GateStop};
use cmdr_fs::deadline::unless_stopped;
use cmdr_fs::volume::{ExtractStep, Volume, VolumeReadStream};
use cmdr_viewer::preview_temp::PREVIEW_CAP_BYTES;

/// How the section is bounded. Production: [`Limits::DEFAULT`]; tests shrink them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// Bytes read from the start of one photo. EXIF sits in the first few KiB of a JPEG and
    /// in the boxes before the pixels of a HEIC, CR3, or JPEG XL.
    pub prefix_bytes: usize,
    /// Bytes read over all the photos of one row.
    pub total_bytes: u64,
    /// Photos and videos one row takes in. Past it the walk stops.
    pub media_entries: usize,
    /// An entry bigger than this isn't read (the viewer's refuse-before-extract cap).
    pub entry_cap: u64,
    /// Days the histogram lists; `earliest` and `latest` still cover every day.
    pub days: usize,
    /// Characters the whole section may serialize to.
    pub chars: usize,
}

impl Limits {
    pub(crate) const DEFAULT: Self = Self {
        prefix_bytes: 256 * 1024,
        total_bytes: 128 * 1024 * 1024,
        media_entries: 10_000,
        entry_cap: PREVIEW_CAP_BYTES,
        days: 120,
        chars: MAX_WINDOW_CHARS,
    };
}

// ── Result DTOs ─────────────────────────────────────────────────────────────

/// When the photos and videos under an archive folder were taken.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoDates {
    /// Photos and videos under the folder, at any depth, by name.
    pub media: usize,
    /// Of them, how many have a date.
    pub dated: usize,
    /// Of the dated, how many their name dates.
    pub from_name: usize,
    /// Of the dated, how many their EXIF dates.
    pub from_exif: usize,
    /// The first day any of them was taken, `YYYY-MM-DD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub earliest: Option<String>,
    /// The last day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// How many were taken on each day, oldest first.
    pub days: Vec<DayCount>,
    /// `true` when `days` was cut at its cap; `earliest` and `latest` still hold.
    #[serde(skip_serializing_if = "super::super::is_false")]
    pub days_truncated: bool,
    /// Each photo and video, in archive order, with its date.
    pub entries: Vec<PhotoEntry>,
    /// How many `entries` holds.
    pub returned: usize,
    /// `returned < media`: the list was cut to fit; the counts and `days` still cover
    /// every entry.
    pub truncated: bool,
    /// Present when reading stopped early: why, and how many photos it left unread.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<Stopped>,
}

/// One day of the histogram.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayCount {
    pub date: String,
    pub count: usize,
}

/// One photo or video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoEntry {
    /// `/`-separated, relative to the listed folder.
    pub path: String,
    /// `2026-11-28T14:30:12` when the name or the EXIF says the time, `2026-11-28` when the
    /// name says only the day. Local to the camera; no time zone is invented.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_taken: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<DateSource>,
    /// Why a photo with no date in its name wasn't read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread: Option<Unread>,
    /// What else its EXIF says, only the keys `fields` named (never GPS unless named).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exif: Option<ExifFacts>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DateSource {
    Name,
    Exif,
}

/// Why a photo's bytes weren't read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Unread {
    /// It needs a password.
    Encrypted,
    /// Over the 256 MiB refuse-before-extract cap.
    TooLargeToExtract,
    /// The sensitive-content gate refused its path.
    Protected,
    /// The archive couldn't hand over its bytes.
    Unreadable,
    /// Reading stopped before it (`stopped` says why).
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stopped {
    pub reason: StopReason,
    /// Photos with no date in their name that were never read.
    pub unread: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    /// The path's deadline flipped its cancel flag.
    TimeLimit,
    /// The row's byte budget for photo prefixes ran out.
    ByteLimit,
    /// More photos and videos than one row takes in: the rest weren't counted.
    EntryLimit,
}

// ── The walk ────────────────────────────────────────────────────────────────

/// A photo or video under the folder, and what its name already says.
struct Candidate {
    node: ArchiveNode,
    /// `node.path` below the listed folder.
    relative: String,
    kind: MediaKind,
    named: Option<NameDate>,
}

/// What reading one photo came to.
enum Outcome {
    Read(Box<cmdr_media_meta::MediaFacts>),
    /// Read, but its prefix holds nothing the reader takes (no EXIF, an unknown format).
    Nothing,
    Unread(Unread),
}

/// Every photo and video under `inner`, up to `cap`: a folder's own files first, then each
/// subfolder's, in the pane's name order. `true` when the cap cut the walk.
fn candidates(index: &ArchiveIndex, inner: &str, cap: usize) -> (Vec<Candidate>, bool) {
    let mut found = Vec::new();
    let prefix_len = if inner.is_empty() { 0 } else { inner.len() + 1 };
    let walked = walk_below(index, inner, |node| {
        if node.is_dir {
            return ControlFlow::Continue(());
        }
        let Some(kind) = media_kind(&node.name).filter(|k| *k != MediaKind::Audio) else {
            return ControlFlow::Continue(());
        };
        if found.len() == cap {
            return ControlFlow::Break(());
        }
        found.push(Candidate {
            relative: node.path.get(prefix_len..).unwrap_or(&node.path).to_string(),
            named: date_in_name(&node.name),
            kind,
            node: node.clone(),
        });
        ControlFlow::Continue(())
    });
    (found, walked.is_break())
}

/// Whether a candidate's bytes are worth reading: a photo, unless its name settles its
/// date and `fields` asks for nothing more.
fn wants_read(candidate: &Candidate, fields: Option<ExifFields>) -> bool {
    candidate.kind == MediaKind::Photo
        && (!name_settles(candidate.named) || fields.is_some_and(ExifFields::wants_more_than_the_date))
}

/// Whether a name's date is the shot's own: a camera's or phone's name with the time
/// (`IMG_20261128_143012`). A name with a day alone is a messaging app's (WhatsApp's
/// `IMG-20261128-WA0001`): the day the photo ARRIVED, so the photo's EXIF wins when it
/// carries a date, and the name's day is the fallback (WhatsApp usually strips EXIF).
/// Found testing #1924: WhatsApp-named photos whose EXIF said 2010 and 2007.
fn name_settles(named: Option<NameDate>) -> bool {
    matches!(named, Some(NameDate::Moment(_)))
}

/// The section for the folder `inner` of `archive`. Blocking (runs on the path's thread).
pub(super) fn summarize(
    archive: &ArchiveVolume,
    index: &ArchiveIndex,
    inner: &str,
    media: MediaAsk,
    cancel: &AtomicBool,
    limits: Limits,
) -> PhotoDates {
    let (candidates, entry_capped) = candidates(index, inner, limits.media_entries);
    let mut outcomes: Vec<Option<Outcome>> = candidates.iter().map(|_| None).collect();
    let mut stop = entry_capped.then_some(StopReason::EntryLimit);

    // The gate, the flag, and the cap before any byte: what's left is what gets read.
    let mut wanted: Vec<(usize, AppPathBuf)> = Vec::new();
    for (i, candidate) in candidates.iter().enumerate() {
        if !wants_read(candidate, media.fields) {
            continue;
        }
        // The gate resolves each path on disk; on a slow share that alone can run the deadline
        // out. What's left unchecked reads as `stopped`.
        if cancel.load(Ordering::Relaxed) {
            stop = stop.or(Some(StopReason::TimeLimit));
            break;
        }
        let refused = if candidate.node.encrypted {
            Some(Unread::Encrypted)
        } else if candidate.node.size.is_some_and(|size| size > limits.entry_cap) {
            Some(Unread::TooLargeToExtract)
        } else {
            None
        };
        if let Some(refused) = refused {
            outcomes[i] = Some(Outcome::Unread(refused));
            continue;
        }
        let Some(entry) = entry_path(archive, &candidate.node.path) else {
            outcomes[i] = Some(Outcome::Unread(Unread::Unreadable));
            continue;
        };
        match sensitive::path_gate(&entry.wire()) {
            Ok(()) => wanted.push((i, entry)),
            Err(GateStop::Protected(reason)) => {
                sensitive::note_refusal(ContentTool::InspectFile, reason);
                outcomes[i] = Some(Outcome::Unread(Unread::Protected));
            }
            // Nothing proves where it goes: not read, ❌ never on its name alone.
            Err(GateStop::Unresolved | GateStop::TimedOut) => outcomes[i] = Some(Outcome::Unread(Unread::Protected)),
        }
    }

    let mut budget = Budget {
        left: limits.total_bytes,
        prefix: limits.prefix_bytes,
        cancel,
    };
    let read_stop = match wanted.first() {
        None => None,
        Some((_, first)) if archive.extraction_is_sequential(first) => {
            read_sequential(archive, &wanted, &mut budget, &mut outcomes)
        }
        Some(_) => read_each(archive, &wanted, &mut budget, &mut outcomes),
    };
    stop = stop.or(read_stop);
    shape(&candidates, outcomes, media.fields, stop, limits)
}

/// The path of the entry at `inner` on `archive`, as its streams name it: the archive's
/// canonical path joined with each name through the format's namer, the way the archive
/// volume names its own entries.
fn entry_path(archive: &ArchiveVolume, inner: &str) -> Option<AppPathBuf> {
    let namer = archive.namer();
    let mut at: AppPathBuf = archive.root().to_canonical().ok()?.into_owned();
    for name in inner.split('/') {
        at = at.join(&AppNameBuf::from_native_text(name, namer).ok()?).ok()?;
    }
    Some(at)
}

/// What reading may still spend.
struct Budget<'a> {
    left: u64,
    prefix: usize,
    cancel: &'a AtomicBool,
}

impl Budget<'_> {
    /// Why the next photo can't be read, if it can't.
    fn refuses(&self) -> Option<StopReason> {
        if self.cancel.load(Ordering::Relaxed) {
            return Some(StopReason::TimeLimit);
        }
        (self.left < self.prefix as u64).then_some(StopReason::ByteLimit)
    }
}

/// A zip: each wanted entry opened on its own and read up to the prefix.
fn read_each(
    archive: &ArchiveVolume,
    wanted: &[(usize, AppPathBuf)],
    budget: &mut Budget,
    outcomes: &mut [Option<Outcome>],
) -> Option<StopReason> {
    for (i, entry) in wanted {
        if let Some(stop) = budget.refuses() {
            return Some(stop);
        }
        let read = match tauri::async_runtime::block_on(archive.open_read_stream(entry)) {
            Ok(mut stream) => read_prefix(stream.as_mut(), budget),
            Err(_) => Err(PrefixStop::Unreadable),
        };
        match read {
            Ok(prefix) => outcomes[*i] = Some(outcome_of(prefix)),
            Err(PrefixStop::Unreadable) => outcomes[*i] = Some(Outcome::Unread(Unread::Unreadable)),
            Err(PrefixStop::Cancelled) => return Some(StopReason::TimeLimit),
        }
    }
    None
}

/// A sequential archive: ONE decode over every wanted entry, each read up to the prefix as
/// it goes by and the rest let go.
fn read_sequential(
    archive: &ArchiveVolume,
    wanted: &[(usize, AppPathBuf)],
    budget: &mut Budget,
    outcomes: &mut [Option<Outcome>],
) -> Option<StopReason> {
    let paths: Vec<AppPathBuf> = wanted.iter().map(|(_, entry)| entry.clone()).collect();
    let mut by_path: HashMap<String, usize> = wanted
        .iter()
        .map(|(i, entry)| (entry.wire().into_owned(), *i))
        .collect();
    let Ok(mut extract) = tauri::async_runtime::block_on(archive.open_sequential_extract(&paths)) else {
        for (i, _) in wanted {
            outcomes[*i] = Some(Outcome::Unread(Unread::Unreadable));
        }
        return None;
    };
    loop {
        if let Some(stop) = budget.refuses() {
            return Some(stop);
        }
        let step = unless_stopped(extract.step(), || budget.cancel.load(Ordering::Relaxed));
        let file = match tauri::async_runtime::block_on(step) {
            Some(Ok(ExtractStep::File(file))) => file,
            Some(Ok(ExtractStep::Draining)) => continue,
            Some(Ok(ExtractStep::Done) | Err(_)) => break,
            None => return Some(StopReason::TimeLimit),
        };
        // A member the decode yields that nobody asked for is let go by the next step.
        let Some(i) = by_path.remove(&*file.source_path.wire()) else {
            continue;
        };
        let mut stream = extract.current_stream();
        match read_prefix(stream.as_mut(), budget) {
            Ok(prefix) => outcomes[i] = Some(outcome_of(prefix)),
            Err(PrefixStop::Unreadable) => outcomes[i] = Some(Outcome::Unread(Unread::Unreadable)),
            Err(PrefixStop::Cancelled) => return Some(StopReason::TimeLimit),
        }
    }
    // What the decode never yielded (a damaged member ended it) wasn't read.
    for i in by_path.into_values() {
        outcomes[i] = Some(Outcome::Unread(Unread::Unreadable));
    }
    None
}

enum PrefixStop {
    Unreadable,
    Cancelled,
}

/// Up to the budget's prefix of `stream`, charged to the budget.
fn read_prefix(stream: &mut dyn VolumeReadStream, budget: &mut Budget) -> Result<Vec<u8>, PrefixStop> {
    let mut prefix = Vec::with_capacity(budget.prefix);
    while prefix.len() < budget.prefix {
        if budget.cancel.load(Ordering::Relaxed) {
            return Err(PrefixStop::Cancelled);
        }
        let next = unless_stopped(stream.next_chunk(), || budget.cancel.load(Ordering::Relaxed));
        let Some(next) = tauri::async_runtime::block_on(next) else {
            return Err(PrefixStop::Cancelled);
        };
        match next {
            Some(Ok(chunk)) => {
                let room = budget.prefix - prefix.len();
                prefix.extend_from_slice(&chunk[..chunk.len().min(room)]);
            }
            Some(Err(_)) => return Err(PrefixStop::Unreadable),
            None => break,
        }
    }
    budget.left = budget.left.saturating_sub(prefix.len() as u64);
    Ok(prefix)
}

fn outcome_of(prefix: Vec<u8>) -> Outcome {
    match read_photo(&mut Cursor::new(prefix)) {
        Ok(facts) => Outcome::Read(Box::new(facts)),
        Err(_) => Outcome::Nothing,
    }
}

// ── Shaping ─────────────────────────────────────────────────────────────────

/// The section from what the walk and the reads found. Pure.
fn shape(
    candidates: &[Candidate],
    outcomes: Vec<Option<Outcome>>,
    fields: Option<ExifFields>,
    stop: Option<StopReason>,
    limits: Limits,
) -> PhotoDates {
    let mut entries = Vec::with_capacity(candidates.len());
    let mut days: BTreeMap<jiff::civil::Date, usize> = BTreeMap::new();
    let (mut from_name, mut from_exif, mut never_read) = (0, 0, 0);
    for (candidate, outcome) in candidates.iter().zip(outcomes) {
        let read = match &outcome {
            Some(Outcome::Read(facts)) => Some(facts.as_ref()),
            _ => None,
        };
        let (date_taken, source, day) = match (candidate.named, read.and_then(|facts| facts.taken)) {
            (Some(named @ NameDate::Moment(_)), _) | (Some(named @ NameDate::Day(_)), None) => {
                (Some(spoken_name_date(named)), Some(DateSource::Name), Some(named.day()))
            }
            (_, Some(taken)) => (Some(taken.to_string()), Some(DateSource::Exif), Some(taken.date())),
            (None, None) => (None, None, None),
        };
        match source {
            Some(DateSource::Name) => from_name += 1,
            Some(DateSource::Exif) => from_exif += 1,
            None => {}
        }
        if let Some(day) = day {
            *days.entry(day).or_default() += 1;
        }
        let unread = match outcome {
            Some(Outcome::Unread(why)) => Some(why),
            None if wants_read(candidate, fields) => Some(Unread::Stopped),
            _ => None,
        }
        // An entry its name dates needs no excuse for its bytes.
        .filter(|_| candidate.named.is_none());
        if unread == Some(Unread::Stopped) {
            never_read += 1;
        }
        let exif = fields
            .filter(|f| f.wants_more_than_the_date())
            .zip(read)
            .and_then(|(fields, facts)| {
                let without_date = ExifFields::of(
                    ExifField::ALL
                        .into_iter()
                        .filter(|f| *f != ExifField::DateTaken && fields.contains(*f)),
                );
                exif_facts(facts).and_then(|shaped| without_date.keep(shaped))
            });
        entries.push(PhotoEntry {
            path: candidate.relative.clone(),
            date_taken,
            source,
            unread,
            exif,
        });
    }
    let earliest = days.keys().next().map(ToString::to_string);
    let latest = days.keys().next_back().map(ToString::to_string);
    let days_truncated = days.len() > limits.days;
    let mut section = PhotoDates {
        media: candidates.len(),
        dated: from_name + from_exif,
        from_name,
        from_exif,
        earliest,
        latest,
        days: days
            .into_iter()
            .take(limits.days)
            .map(|(day, count)| DayCount {
                date: day.to_string(),
                count,
            })
            .collect(),
        days_truncated,
        entries: Vec::new(),
        returned: 0,
        truncated: false,
        stopped: stop.map(|reason| Stopped {
            reason,
            unread: never_read,
        }),
    };
    fit_entries(&mut section, entries, limits.chars);
    section
}

/// A name's date as the entry speaks it: the moment, or the day alone.
fn spoken_name_date(named: NameDate) -> String {
    match named {
        NameDate::Day(day) => day.to_string(),
        NameDate::Moment(moment) => moment.to_string(),
    }
}

/// Keep the entries, in order, that fit the section's character budget, and say how many.
fn fit_entries(section: &mut PhotoDates, entries: Vec<PhotoEntry>, chars: usize) {
    let total = entries.len();
    // The counts' final digits and `truncated`'s word are a few characters longer than
    // the zeros measured here.
    let mut used = json_len(section) + 16;
    for entry in entries {
        // Its JSON plus the comma before it.
        let cost = json_len(&entry) + 1;
        if used + cost > chars {
            break;
        }
        used += cost;
        section.entries.push(entry);
    }
    section.returned = section.entries.len();
    section.truncated = section.returned < total;
}

fn json_len(value: &impl Serialize) -> usize {
    serde_json::to_string(value).map_or(0, |json| json.chars().count())
}
