//! The spreadsheet kind (`.xlsx` and its macro and template twins): the sheet names, and a window
//! of one sheet's rows as text, or with `find` the matching rows of every sheet.
//!
//! - **Stored values only.** ❌ A formula is never computed and its text never handed over; one
//!   nobody saved a result for is counted. ❌ Nothing outside the file is opened: a part is looked
//!   up in the package's own index, and an external relationship is skipped.
//! - **Which bytes are a workbook** is the package's own answer: its root relationship names a part
//!   whose root element is `workbook`. The name plays no part, so a `.docx` stays an archive row.
//! - **Everything streams** through [`package::Package`], which charges one budget for every byte
//!   unpacked. A cap, the deadline, or damage stops the read, and the row says which (`stoppedBy`).
//! - ❗ **A private key refuses the whole workbook**, so every string on every sheet passes the check
//!   under the deadline, whatever the ask shows. A cell the read didn't reach is never handed over.

mod dates;
mod package;
mod sheet;
#[cfg(test)]
mod tests;
mod workbook;

use crate::tools::from_app::from_app;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::PathArithmetic as _;
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_local::LocalVolume;
use serde::Serialize;

use self::package::{Halt, Package};
use self::sheet::{Finder, Goal, RowWindow};
use self::workbook::{Sheet, Workbook};
use super::Ask;
use super::find::FindHits;
use super::held::HeldDisk;
use super::params::TextAsk;
use crate::tools::read::is_false;
use crate::tools::sensitive::{Protected, refuse_private_key_text};

/// The most sheet names a row carries.
const MAX_SHEET_NAMES: usize = 200;
/// Excel's own limit is 31 characters.
const MAX_SHEET_NAME_CHARS: usize = 100;
/// How the window reads, once per row: the model can't tell a stored value from a shown one.
const NOTE: &str = "Each line is a row number, then the cells from column A, tab-separated. Values as stored: formulas aren't computed, and number formats like % or currency aren't shown.";

/// What one workbook may cost, as values so the tests can shrink them.
#[derive(Debug, Clone, Copy)]
pub(super) struct Caps {
    /// Bytes unpacked from the package in all: the zip-bomb guard.
    pub unpacked: u64,
    /// Bytes of text the shared table keeps in memory.
    pub shared_text: usize,
    /// Strings it keeps: a million empty ones cost memory too.
    pub shared_strings: usize,
    /// Bytes of one tag or one run of text. Excel's longest cell is 32,767 characters.
    pub token: usize,
}

impl Caps {
    const DEFAULT: Self = Self {
        unpacked: 256 * 1024 * 1024,
        shared_text: 64 * 1024 * 1024,
        shared_strings: 4_000_000,
        token: 1024 * 1024,
    };
}

/// Why a workbook's rows aren't in the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SpreadsheetTextUnavailable {
    /// Its list of sheets is damaged, so there's nothing to look up rows by.
    Unparseable,
    /// That list alone runs past a cap.
    TooLarge,
    /// The path's deadline passed before the list was read.
    TimedOut,
}

impl From<StoppedBy> for SpreadsheetTextUnavailable {
    fn from(stop: StoppedBy) -> Self {
        match stop {
            StoppedBy::Time => Self::TimedOut,
            StoppedBy::Size => Self::TooLarge,
            StoppedBy::Damage => Self::Unparseable,
        }
    }
}

/// What stopped a read before the end of a sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StoppedBy {
    /// The path's deadline.
    Time,
    /// One of [`Caps`]: asking again stops at the same place.
    Size,
    /// The file is damaged from there on.
    Damage,
}

/// A window of one sheet's rows, the spreadsheet twin of `TextWindow`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetWindow {
    pub sheet: String,
    /// How many rows `content` holds. Blank rows are skipped, so their numbers are too.
    pub returned_rows: usize,
    /// One line per row ([`NOTE`]).
    pub content: String,
    /// `true` when rows exist past the window, or the read stopped before the sheet's end.
    pub truncated: bool,
    /// The first row past the window, as `startLine`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_row: Option<usize>,
    /// The sheet's last row that holds anything. Absent when the read stopped before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_row: Option<usize>,
    /// `true` when a cell's text was cut. `find` reads around a match in the whole cell.
    #[serde(skip_serializing_if = "is_false")]
    pub cells_cut: bool,
    /// `true` when a row goes on past the last column shown. `find` searches every column.
    #[serde(skip_serializing_if = "is_false")]
    pub columns_cut: bool,
    /// Cells in the window whose formula has no saved result, so they read blank.
    #[serde(skip_serializing_if = "is_zero")]
    pub formulas_without_result: usize,
    /// Cells in the window whose text couldn't be looked up; they read `[unreadable]`.
    #[serde(skip_serializing_if = "is_zero")]
    pub unreadable_cells: usize,
    /// `true` when the read stopped inside the rows asked for, so some of them are missing.
    #[serde(skip_serializing_if = "is_false")]
    pub scan_incomplete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<StoppedBy>,
}

/// A workbook: its sheets, and the rows asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpreadsheetContent {
    /// Every sheet with rows, in the workbook's order, hidden ones included.
    pub sheets: Vec<String>,
    /// Of them, the ones the workbook hides.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden_sheets: Vec<String>,
    /// Sheets that hold a chart alone, and no rows to read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub chart_sheets: Vec<String>,
    /// How many sheet names were left out, past [`MAX_SHEET_NAMES`].
    #[serde(skip_serializing_if = "is_zero")]
    pub sheets_left_out: usize,
    /// The `sheet` asked for, when the workbook has none of that name with rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet_not_found: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_unavailable: Option<SpreadsheetTextUnavailable>,
    /// The row window. Absent with `find`, and when there's no sheet to read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<SheetWindow>,
    /// The matching rows, each with its `sheet`; `line` is the row number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub find: Option<FindHits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

impl SpreadsheetContent {
    fn without_rows(why: SpreadsheetTextUnavailable) -> Self {
        Self {
            sheets: Vec::new(),
            hidden_sheets: Vec::new(),
            chart_sheets: Vec::new(),
            sheets_left_out: 0,
            sheet_not_found: None,
            text_unavailable: Some(why),
            window: None,
            find: None,
            note: None,
        }
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Read `archive` as a workbook, or `None` when its package isn't one. Blocking.
pub(super) fn read(
    archive: &ArchiveVolume,
    ask: &Ask,
    cancel: &AtomicBool,
) -> Result<Option<SpreadsheetContent>, Protected> {
    read_with(archive, ask, cancel, Caps::DEFAULT)
}

/// Read a local file no route serves as a workbook (`.xlsm`, or any other name), or `None` when
/// it's no workbook. `head` is the classifier's head buffer. Blocking.
pub(super) fn read_plain(
    path: &Path,
    head: &[u8],
    ask: &Ask,
    cancel: &AtomicBool,
) -> Result<Option<SpreadsheetContent>, Protected> {
    if !head.starts_with(b"PK\x03\x04") {
        return Ok(None);
    }
    read_plain_with(path, head, ask, cancel, Caps::DEFAULT)
}

/// [`read_plain`] with the caps injected, and no look at the signature.
///
/// The archive layer reads the package, so a hostile directory meets its caps, as a pane's does.
pub(super) fn read_plain_with(
    path: &Path,
    head: &[u8],
    ask: &Ask,
    cancel: &AtomicBool,
    caps: Caps,
) -> Result<Option<SpreadsheetContent>, Protected> {
    let Some(at) = cmdr_fs::app_path::app_text::of_native(path)
        .and_then(|text| cmdr_fs::app_path::app_text::parse_on_volume(&text).ok())
    else {
        return Ok(None);
    };
    // Rooted at the file's own folder: a Windows volume at `/` opens nothing.
    let Some(folder) = at.parent().map(ToOwned::to_owned) else {
        return Ok(None);
    };
    let disk: Arc<dyn Volume> = match &ask.held {
        Some(held) => Arc::new(HeldDisk::new(held.clone(), folder)),
        None => Arc::new(LocalVolume::local_folder_at("Disk", folder, VolumeHost::detached())),
    };
    let archive = ArchiveVolume::new_at(disk, at, ArchiveFormat::Ooxml, (from_app().engines.volume_host)());
    if let Some(content) = read_with(&archive, ask, cancel, caps)? {
        return Ok(Some(content));
    }
    // A package too damaged to open still names its parts in the clear.
    let names_a_workbook = head.windows(12).any(|w| w == b"xl/workbook.");
    let opens = tauri::async_runtime::block_on(archive.index()).is_ok();
    Ok((names_a_workbook && !opens).then(|| SpreadsheetContent::without_rows(SpreadsheetTextUnavailable::Unparseable)))
}

fn read_with(
    archive: &ArchiveVolume,
    ask: &Ask,
    cancel: &AtomicBool,
    caps: Caps,
) -> Result<Option<SpreadsheetContent>, Protected> {
    let Some(package) = Package::open(archive, cancel, caps) else {
        return Ok(None);
    };
    let book = match workbook::read_workbook(&package) {
        Ok(Some(book)) => book,
        Ok(None) => return Ok(None),
        Err(Halt::Protected(reason)) => return Err(reason),
        Err(Halt::Stopped(by)) => return Ok(Some(SpreadsheetContent::without_rows(by.into()))),
    };
    for sheet in book.sheets.iter().chain(&book.charts) {
        refuse_private_key_text(&sheet.name)?;
    }
    answer(&package, &book, ask).map(Some)
}

/// The rows asked for, and the check over every other sheet.
fn answer(package: &Package<'_>, book: &Workbook, ask: &Ask) -> Result<SpreadsheetContent, Protected> {
    let names = |sheets: &mut dyn Iterator<Item = &Sheet>| -> Vec<String> {
        sheets
            .take(MAX_SHEET_NAMES)
            .map(|sheet| shown_name(&sheet.name))
            .collect()
    };
    let mut content = SpreadsheetContent {
        sheets: names(&mut book.sheets.iter()),
        hidden_sheets: names(&mut book.sheets.iter().filter(|sheet| sheet.hidden)),
        chart_sheets: names(&mut book.charts.iter()),
        sheets_left_out: book.sheets.len().saturating_sub(MAX_SHEET_NAMES),
        sheet_not_found: None,
        text_unavailable: None,
        window: None,
        find: None,
        note: None,
    };
    let asked = match ask.sheet.as_deref() {
        Some(name) => {
            let found = book
                .sheets
                .iter()
                .position(|sheet| sheet.name.to_lowercase() == name.to_lowercase());
            if found.is_none() {
                content.sheet_not_found = Some(shown_name(name));
                return Ok(content);
            }
            found
        }
        None => None,
    };
    // The first sheet a person sees, as Excel opens on.
    let shown = asked.or_else(|| book.sheets.iter().position(|sheet| !sheet.hidden).or(Some(0)));
    let Some(target) = shown.and_then(|index| book.sheets.get(index)) else {
        return Ok(content);
    };

    let lookup = workbook::read_lookup(package, book)?;
    let others = book.sheets.iter().filter(|sheet| !std::ptr::eq(*sheet, target));
    match &ask.text {
        TextAsk::Window(opts) => {
            let mut window = RowWindow::new(opts.start_line, opts.max_lines);
            let stop = sheet::read_sheet(package, target, &lookup, &mut Goal::Window(&mut window))?;
            let window = window.finish(shown_name(&target.name), stop, lookup.stop);
            // Cells apart in the file can sit side by side here.
            refuse_private_key_text(&window.content)?;
            for sheet in others {
                sheet::read_sheet(package, sheet, &lookup, &mut Goal::CheckOnly)?;
            }
            content.window = Some(window);
            content.note = Some(NOTE);
        }
        TextAsk::Find(matcher) => {
            let mut finder = Finder::new(matcher);
            for sheet in &book.sheets {
                let searched = asked.is_none() || std::ptr::eq(sheet, target);
                let mut goal = match searched {
                    true => Goal::Find(&mut finder, shown_name(&sheet.name)),
                    false => Goal::CheckOnly,
                };
                let stop = sheet::read_sheet(package, sheet, &lookup, &mut goal)?;
                if searched && stop.is_some() {
                    finder.incomplete();
                }
            }
            if lookup.stop.is_some() {
                finder.incomplete();
            }
            content.find = Some(finder.finish());
        }
    }
    Ok(content)
}

/// A sheet's name as the row carries it: one line, at most [`MAX_SHEET_NAME_CHARS`].
fn shown_name(name: &str) -> String {
    sheet::one_line(name).chars().take(MAX_SHEET_NAME_CHARS).collect()
}
