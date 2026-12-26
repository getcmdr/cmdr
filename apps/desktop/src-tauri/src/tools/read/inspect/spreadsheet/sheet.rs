//! One sheet's rows, streamed: each cell's stored value as text, for a window, a `find`, or the
//! private-key check alone.

use std::borrow::Cow;
use std::ops::ControlFlow;

use quick_xml::events::{BytesStart, Event};

use super::dates::{Kind, spoken};
use super::package::{Halt, Package, attribute, push_text};
use super::workbook::{Lookup, Sheet};
use super::{SheetWindow, StoppedBy};
use crate::tools::read::inspect::find::{FIND_SNIPPET_CHARS, FindHits, FindLine, MAX_FIND_LINES, snippet_around_byte};
use crate::tools::read::inspect::text::cut_chars;
use crate::tools::read::inspect::{MAX_LINE_CHARS, MAX_WINDOW_CHARS};
use crate::tools::sensitive::{Protected, refuse_private_key_text};
use cmdr_viewer::{MAX_SEARCH_MATCHES, Matcher};

/// Columns a window's row shows (A to CV).
const MAX_COLUMNS: usize = 100;
/// The most columns a sheet has in Excel (XFD). A cell past it is no cell.
const LAST_COLUMN: usize = 16_384;
/// What a cell reads as when its text can't be looked up.
const UNREADABLE: &str = "[unreadable]";

/// What the read is for. The check runs in every case.
pub(super) enum Goal<'a, 'm> {
    Window(&'a mut RowWindow),
    /// With the sheet's name, for its hits.
    Find(&'a mut Finder<'m>, String),
    CheckOnly,
}

/// One row's cells that hold something, in the file's order.
#[derive(Default)]
struct Row {
    number: usize,
    /// 0-based column and text.
    cells: Vec<(usize, String)>,
    bytes: usize,
    without_result: usize,
    unreadable: usize,
}

/// A cell being read.
#[derive(Default)]
struct Cell {
    column: usize,
    /// `t`: how `value` is stored. Absent means a number.
    stored_as: Option<String>,
    style: usize,
    value: String,
    has_formula: bool,
}

/// Read `sheet` for `goal`. Answers what stopped it short of the end, if anything did.
pub(super) fn read_sheet(
    package: &Package<'_>,
    sheet: &Sheet,
    lookup: &Lookup,
    goal: &mut Goal<'_, '_>,
) -> Result<Option<StoppedBy>, Protected> {
    match stream(package, sheet, lookup, goal) {
        Ok(()) => Ok(None),
        Err(Halt::Stopped(by)) => Ok(Some(by)),
        Err(Halt::Protected(reason)) => Err(reason),
    }
}

fn stream(package: &Package<'_>, sheet: &Sheet, lookup: &Lookup, goal: &mut Goal<'_, '_>) -> Result<(), Halt> {
    let Some(mut xml) = package.part(&sheet.part)? else {
        return Err(Halt::Stopped(StoppedBy::Damage));
    };
    let mut row = Row::default();
    let mut cell = Cell::default();
    let mut next_column = 0;
    // Inside the element whose text is the cell's value (`v`, or an inline string's `t`).
    let (mut in_value, mut in_hint) = (false, false);
    while let Some(event) = xml.next()? {
        match &event {
            Event::Start(start) => match start.local_name().as_ref() {
                "row" => {
                    row = Row {
                        number: row_number(start, row.number),
                        ..Row::default()
                    };
                    next_column = 0;
                }
                "c" => cell = open_cell(start, next_column),
                "f" => cell.has_formula = true,
                "v" => in_value = true,
                "t" => in_value = !in_hint,
                "rPh" => in_hint = true,
                _ => {}
            },
            Event::Empty(start) => match start.local_name().as_ref() {
                // An empty row still moves the count.
                "row" => row.number = row_number(start, row.number),
                "c" => next_column = column_of(start).unwrap_or(next_column) + 1,
                "f" => cell.has_formula = true,
                _ => {}
            },
            Event::End(end) => match end.local_name().as_ref() {
                "v" | "t" => in_value = false,
                "rPh" => in_hint = false,
                "c" => {
                    next_column = cell.column + 1;
                    if row.bytes <= package.caps.token {
                        take_cell(&mut row, std::mem::take(&mut cell), lookup, goal)?;
                    } else {
                        return Err(Halt::Stopped(StoppedBy::Size));
                    }
                }
                "row" => goal.row(&row),
                // What follows the rows is layout, links, and drawings.
                "sheetData" => return Ok(()),
                _ => {}
            },
            event if in_value => {
                push_text(event, &mut cell.value);
                if cell.value.len() > package.caps.token {
                    return Err(Halt::Stopped(StoppedBy::Size));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn row_number(start: &BytesStart<'_>, before: usize) -> usize {
    attribute(start, "r")
        .and_then(|number| number.parse().ok())
        .unwrap_or_else(|| before.saturating_add(1))
}

fn open_cell(start: &BytesStart<'_>, next_column: usize) -> Cell {
    Cell {
        column: column_of(start).unwrap_or(next_column),
        stored_as: attribute(start, "t"),
        style: attribute(start, "s").and_then(|style| style.parse().ok()).unwrap_or(0),
        ..Cell::default()
    }
}

/// The 0-based column of a cell's `r` (`C5` is 2). `None` when it has none, or nonsense.
fn column_of(start: &BytesStart<'_>) -> Option<usize> {
    let at = attribute(start, "r")?;
    let letters = at.bytes().take_while(u8::is_ascii_alphabetic);
    let column = letters.fold(0usize, |column, letter| {
        column
            .saturating_mul(26)
            .saturating_add(usize::from(letter.to_ascii_uppercase() - b'A') + 1)
    });
    (1..=LAST_COLUMN).contains(&column).then(|| column - 1)
}

/// Check a finished cell, and keep its text when the goal shows or searches this row.
fn take_cell(row: &mut Row, cell: Cell, lookup: &Lookup, goal: &Goal<'_, '_>) -> Result<(), Protected> {
    let stored_as = cell.stored_as.as_deref().unwrap_or("n");
    // The shared table was checked as it was read.
    if !matches!(stored_as, "s" | "n" | "b") {
        refuse_private_key_text(&cell.value)?;
    }
    if cell.value.is_empty() {
        row.without_result += usize::from(cell.has_formula);
        return Ok(());
    }
    if cell.column >= LAST_COLUMN {
        row.unreadable += 1;
        return Ok(());
    }
    if !goal.wants(row.number) {
        // Only that the row holds something.
        row.cells.push((cell.column, String::new()));
        row.bytes += 1;
        return Ok(());
    }
    let text = match stored_as {
        "s" => match cell.value.trim().parse().ok().and_then(|index| lookup.string(index)) {
            Some(text) => Cow::Borrowed(text),
            None => {
                row.unreadable += 1;
                Cow::Borrowed(UNREADABLE)
            }
        },
        "b" => Cow::Borrowed(if cell.value.trim() == "1" { "TRUE" } else { "FALSE" }),
        "n" => number_text(cell.value.trim(), lookup.kind(cell.style), lookup.from_1904),
        // A string in the cell, a formula's text result, an error (`#REF!`), or an ISO date.
        _ => Cow::Borrowed(cell.value.as_str()),
    };
    let text = one_line(&text);
    if !text.is_empty() {
        row.bytes += text.len();
        row.cells.push((cell.column, text));
    }
    Ok(())
}

/// A stored number: a moment or a duration spoken, else the shortest digits that mean it (files
/// spell 0.1 as `0.10000000000000001`).
fn number_text(stored: &str, kind: Kind, from_1904: bool) -> Cow<'_, str> {
    let Ok(number) = stored.parse::<f64>() else {
        return Cow::Borrowed(stored);
    };
    if let Some(text) = spoken(number, kind, from_1904) {
        return Cow::Owned(text);
    }
    match stored.contains('.') && !stored.contains(['e', 'E']) {
        true => Cow::Owned(number.to_string()),
        false => Cow::Borrowed(stored),
    }
}

/// `text` on one line, so no cell can look like another cell or another row: every run of
/// whitespace and control characters is one space. `_x000D_` is how a workbook spells a character
/// XML can't hold.
pub(super) fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut gap = false;
    while let Some(c) = rest.chars().next() {
        let (c, len) = match escaped(rest) {
            Some(c) => (c, "_x000D_".len()),
            None => (c, c.len_utf8()),
        };
        rest = &rest[len..];
        if c.is_control() || matches!(c, ' ' | '\u{2028}' | '\u{2029}') {
            gap = true;
            continue;
        }
        if gap && !out.is_empty() {
            out.push(' ');
        }
        gap = false;
        out.push(c);
    }
    out
}

/// The character `_xHHHH_` at the start of `text` spells.
fn escaped(text: &str) -> Option<char> {
    let digits = text.strip_prefix("_x")?.get(..5)?.strip_suffix('_')?;
    digits
        .bytes()
        .all(|b| b.is_ascii_hexdigit())
        .then(|| u32::from_str_radix(digits, 16).ok().and_then(char::from_u32))
        .flatten()
}

impl Goal<'_, '_> {
    /// Whether this row's text is worth building.
    fn wants(&self, row: usize) -> bool {
        match self {
            Self::Window(window) => row >= window.from && !window.full,
            Self::Find(finder, _) => !finder.hits.matches_capped,
            Self::CheckOnly => false,
        }
    }

    fn row(&mut self, row: &Row) {
        match self {
            Self::Window(window) => window.row(row),
            Self::Find(finder, sheet) => finder.row(row, sheet),
            Self::CheckOnly => {}
        }
    }
}

/// The window, as the rows go by.
pub(super) struct RowWindow {
    from: usize,
    max_rows: usize,
    /// Every row asked for is in, or the next one doesn't fit.
    full: bool,
    chars: usize,
    window: SheetWindow,
}

impl RowWindow {
    pub(super) fn new(from: usize, max_rows: usize) -> Self {
        Self {
            from,
            max_rows,
            full: false,
            chars: 0,
            window: SheetWindow {
                sheet: String::new(),
                returned_rows: 0,
                content: String::new(),
                truncated: false,
                next_row: None,
                last_row: None,
                cells_cut: false,
                columns_cut: false,
                formulas_without_result: 0,
                unreadable_cells: 0,
                scan_incomplete: false,
                stopped_by: None,
            },
        }
    }

    fn row(&mut self, row: &Row) {
        let window = &mut self.window;
        let in_reach = row.number >= self.from && window.next_row.is_none();
        if in_reach && !self.full {
            window.formulas_without_result += row.without_result;
        }
        if row.cells.is_empty() && row.unreadable == 0 {
            return;
        }
        window.last_row = Some(row.number);
        if !in_reach {
            return;
        }
        if self.full {
            window.next_row = Some(row.number);
            return;
        }
        let mut cells_cut = false;
        let mut line = row.number.to_string();
        let columns_cut = push_cells(&mut line, &row.cells, |text| {
            let (kept, cut) = cut_chars(text, MAX_LINE_CHARS);
            cells_cut |= cut;
            kept
        });
        // The first row always goes, cut to the window when it's wider than all of it.
        if window.returned_rows == 0 {
            let (kept, cut) = cut_chars(&line, MAX_WINDOW_CHARS);
            cells_cut |= cut;
            line = kept.to_string();
        }
        let chars = line.chars().count() + 1;
        if window.returned_rows > 0 && self.chars + chars > MAX_WINDOW_CHARS {
            self.full = true;
            window.next_row = Some(row.number);
            return;
        }
        if window.returned_rows > 0 {
            window.content.push('\n');
        }
        window.content.push_str(&line);
        self.chars += chars;
        window.returned_rows += 1;
        window.cells_cut |= cells_cut;
        window.columns_cut |= columns_cut;
        window.unreadable_cells += row.unreadable;
        self.full = window.returned_rows >= self.max_rows;
    }

    /// `stop` cut the rows short; `lookup_stop` left some cells with nothing to look up.
    pub(super) fn finish(self, sheet: String, stop: Option<StoppedBy>, lookup_stop: Option<StoppedBy>) -> SheetWindow {
        let mut window = self.window;
        window.sheet = sheet;
        window.truncated = window.next_row.is_some();
        window.stopped_by = stop.or(lookup_stop);
        if stop.is_some() {
            window.truncated = true;
            window.last_row = None;
            window.scan_incomplete = !self.full;
        }
        window
    }
}

/// Appends the cells tab-separated, each in its column's place, and says whether any sat past the
/// last column shown.
fn push_cells<'a>(line: &mut String, cells: &'a [(usize, String)], mut cut: impl FnMut(&'a str) -> &'a str) -> bool {
    let mut at = 0;
    let mut past = false;
    for (column, text) in cells {
        if *column >= MAX_COLUMNS {
            past = true;
            continue;
        }
        // A cell out of order still gets a tab of its own.
        for _ in at..(*column + 1).max(at + 1) {
            line.push('\t');
        }
        at = (*column + 1).max(at + 1);
        line.push_str(cut(text));
    }
    past
}

/// `find` over the rows of every sheet it's given.
pub(super) struct Finder<'a> {
    matcher: &'a Matcher,
    matching_rows: usize,
    hits: FindHits,
}

impl<'a> Finder<'a> {
    pub(super) fn new(matcher: &'a Matcher) -> Self {
        Self {
            matcher,
            matching_rows: 0,
            hits: FindHits::default(),
        }
    }

    fn row(&mut self, row: &Row, sheet: &str) {
        if self.hits.matches_capped || row.cells.is_empty() {
            return;
        }
        // Every column, so a match far to the right still counts: past the window's columns the
        // cells follow each other with one tab.
        let mut text = String::new();
        if push_cells(&mut text, &row.cells, |text| text) {
            for (_, cell) in row.cells.iter().filter(|(column, _)| *column >= MAX_COLUMNS) {
                text.push('\t');
                text.push_str(cell);
            }
        }
        let text = text.strip_prefix('\t').unwrap_or(&text);
        let mut on_row = 0;
        let mut first = None;
        self.matcher.find_matches(text, |start, _end| {
            if self.hits.total_matches >= MAX_SEARCH_MATCHES {
                self.hits.matches_capped = true;
                return ControlFlow::Break(());
            }
            self.hits.total_matches += 1;
            on_row += 1;
            first.get_or_insert(start);
            ControlFlow::Continue(())
        });
        let Some(first) = first else {
            return;
        };
        self.matching_rows += 1;
        if self.hits.lines.len() < MAX_FIND_LINES {
            self.hits.lines.push(FindLine {
                page: None,
                sheet: Some(sheet.to_string()),
                line: row.number,
                matches: on_row,
                text: snippet_around_byte(text, first, FIND_SNIPPET_CHARS),
            });
        }
    }

    /// The read stopped before the end of a sheet it searches.
    pub(super) fn incomplete(&mut self) {
        self.hits.scan_incomplete = true;
    }

    pub(super) fn finish(mut self) -> FindHits {
        self.hits.returned_lines = self.hits.lines.len();
        self.hits.truncated = self.hits.returned_lines < self.matching_rows;
        self.hits
    }
}
