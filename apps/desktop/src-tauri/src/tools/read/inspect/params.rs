//! `inspect_file`'s parameters: the schema the model sees, and the parse into the [`Ask`]
//! every path's read takes (its text or PDF window, or `find`; and the media half, `fields`
//! and `photoDates`).

use std::sync::Arc;

use serde_json::Value;

use super::exif::{ExifField, ExifFields};
use super::find::{find_schema, parse_find};
use super::held::Held;
use super::pdf::{DEFAULT_MAX_PAGES, MAX_MAX_PAGES};
use super::{DEFAULT_MAX_LINES, MAX_MAX_LINES, MAX_PATHS};
use crate::file_viewer::Matcher;
use crate::tools::ToolError;

pub fn inspect_file_schema() -> Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "paths": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Absolute file paths (~ ok), at most 200; check returned, total, truncated, and unanswered."
            },
            "startLine": {
                "type": "integer", "minimum": 1,
                "description": "Text: first window line; spreadsheet: first row (1-based, default 1)."
            },
            "startChar": {
                "type": "integer", "minimum": 1,
                "description": "Text: first character within startLine, to read on in a cut line from cutAt (default 1)."
            },
            "maxLines": {
                "type": "integer", "minimum": 1, "maximum": MAX_MAX_LINES,
                "description": "Text: window lines; spreadsheet: rows (default 200)."
            },
            "sheet": {
                "type": "string",
                "description": "Spreadsheet: the sheet to read or search, from its sheets (default: the first one, or all for find)."
            },
            "find": find_schema(),
            "pageStart": {
                "type": "integer", "minimum": 1,
                "description": "PDF: first page to read (default 1)."
            },
            "maxPages": {
                "type": "integer", "minimum": 1, "maximum": MAX_MAX_PAGES,
                "description": "PDF: pages to read (default 3)."
            },
            "fields": {
                "type": "array",
                "items": { "type": "string", "enum": ExifField::ALL.map(ExifField::wire) },
                "description": "Images and photoDates entries: keep only these EXIF keys (default: all on an image, the date alone on an entry)."
            },
            "offset": {
                "type": "integer", "minimum": 0,
                "description": "Archive: entries or name matches to skip; resume with offset + returned."
            },
            "photoDates": {
                "type": "boolean",
                "description": "An archive, or a folder inside one: date every photo and video under it in one call: a camera name's date and time, else its EXIF, else a messaging app's day-only name (the day it arrived), with a count per day. Never GPS unless fields names it."
            }
        },
        "required": ["paths"],
        "additionalProperties": false
    })
}

/// Which lines a text row's window covers (a spreadsheet's rows), and which pages a PDF row's.
/// Copied into every path's read; a text file ignores the page half and a PDF the line half.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowOpts {
    /// 1-based.
    pub start_line: usize,
    /// 1-based, within `start_line`. Past 1 the call reads on in a line that was cut.
    pub start_char: usize,
    pub max_lines: usize,
    /// 1-based.
    pub page_start: usize,
    pub max_pages: usize,
}

impl Default for WindowOpts {
    /// The window the tool reads when the caller says nothing.
    fn default() -> Self {
        Self {
            start_line: 1,
            start_char: 1,
            max_lines: DEFAULT_MAX_LINES,
            page_start: 1,
            max_pages: DEFAULT_MAX_PAGES,
        }
    }
}

/// What every text and PDF row in the call carries: its window, or the lines matching
/// `find`.
#[derive(Debug, Clone)]
pub(crate) enum TextAsk {
    Window(WindowOpts),
    /// One matcher for the whole call, shared by every path, as the viewer builds one per
    /// search: the regex compiles once.
    Find(Arc<Matcher>),
}

/// What every row in the call carries beyond its text or PDF window: the caller's EXIF
/// filter, and whether an archive row sums up its photos' dates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MediaAsk {
    /// `fields`: the EXIF keys an image row (and a `photoDates` entry) keeps. `None` keeps
    /// every key, as a call without `fields` always has.
    pub fields: Option<ExifFields>,
    /// `photoDates`: an archive row (the archive, or a folder inside it) adds
    /// [`PhotoDates`](super::photo_dates::PhotoDates) over every photo and video under it.
    pub photo_dates: bool,
}

/// The whole ask, as every path's read takes it.
#[derive(Debug, Clone)]
pub(crate) struct Ask {
    pub text: TextAsk,
    pub media: MediaAsk,
    /// `sheet`: the one sheet a spreadsheet row reads or searches. Other kinds ignore it.
    pub sheet: Option<Arc<str>>,
    /// `offset`: how many of an archive row's entries, listed or matched by name, to skip.
    /// Other kinds ignore it.
    pub offset: usize,
    /// Every file opened where the caller's grant holds it. `None` for a caller without one, and for a temp of
    /// Cmdr's own.
    pub held: Option<Held>,
}

impl Ask {
    /// The same ask of a temp copy, which Cmdr made and no grant covers.
    pub(super) fn of_a_temp(&self) -> Self {
        Self {
            held: None,
            ..self.clone()
        }
    }
}

impl From<TextAsk> for Ask {
    /// A text ask with no media ask: every EXIF key, no photo dates, whichever sheet is first,
    /// an archive's entries from the start.
    fn from(text: TextAsk) -> Self {
        Self {
            text,
            media: MediaAsk::default(),
            sheet: None,
            offset: 0,
            held: None,
        }
    }
}

#[derive(Debug)]
pub(super) struct Params {
    pub paths: Vec<String>,
    pub ask: TextAsk,
    pub media: MediaAsk,
    pub sheet: Option<Arc<str>>,
    pub offset: usize,
}

impl Params {
    /// What every path's read takes.
    pub(super) fn into_ask(self) -> Ask {
        Ask {
            text: self.ask,
            media: self.media,
            sheet: self.sheet,
            offset: self.offset,
            held: None,
        }
    }
}

pub(super) fn parse_params(params: &Value) -> Result<Params, ToolError> {
    let raw = params
        .get("paths")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ToolError::invalid_params("Missing 'paths' parameter (an array of absolute file paths)"))?;
    if raw.is_empty() {
        return Err(ToolError::invalid_params("'paths' must list at least one file"));
    }
    if raw.len() > MAX_PATHS {
        return Err(ToolError::invalid_params(format!(
            "'paths' holds {} files, more than the {MAX_PATHS} this answers at once. Ask about them in batches.",
            raw.len()
        )));
    }
    let paths = raw
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(crate::tools::read::expand_tilde)
                .ok_or_else(|| ToolError::invalid_params("Every entry in 'paths' must be a non-empty file path"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let start_line =
        match params.get("startLine") {
            None | Some(Value::Null) => 1,
            Some(v) => v.as_u64().filter(|n| *n >= 1).map(|n| n as usize).ok_or_else(|| {
                ToolError::invalid_params("'startLine' must be a positive integer (lines are 1-based)")
            })?,
        };
    let start_char = match params.get("startChar") {
        None | Some(Value::Null) => 1,
        Some(v) => v.as_u64().filter(|n| *n >= 1).map(|n| n as usize).ok_or_else(|| {
            ToolError::invalid_params("'startChar' must be a positive integer (characters are 1-based)")
        })?,
    };
    let max_lines = match params.get("maxLines") {
        None | Some(Value::Null) => DEFAULT_MAX_LINES,
        Some(v) => v
            .as_u64()
            .filter(|n| *n >= 1)
            .map(|n| (n as usize).min(MAX_MAX_LINES))
            .ok_or_else(|| ToolError::invalid_params("'maxLines' must be a positive integer"))?,
    };
    let page_start =
        match params.get("pageStart") {
            None | Some(Value::Null) => 1,
            Some(v) => v.as_u64().filter(|n| *n >= 1).map(|n| n as usize).ok_or_else(|| {
                ToolError::invalid_params("'pageStart' must be a positive integer (pages are 1-based)")
            })?,
        };
    let max_pages = match params.get("maxPages") {
        None | Some(Value::Null) => DEFAULT_MAX_PAGES,
        Some(v) => v
            .as_u64()
            .filter(|n| *n >= 1)
            .map(|n| (n as usize).min(MAX_MAX_PAGES))
            .ok_or_else(|| ToolError::invalid_params("'maxPages' must be a positive integer"))?,
    };
    let ask = match parse_find(params)? {
        Some(matcher) => TextAsk::Find(matcher),
        None => TextAsk::Window(WindowOpts {
            start_line,
            start_char,
            max_lines,
            page_start,
            max_pages,
        }),
    };
    let media = MediaAsk {
        fields: parse_fields(params)?,
        photo_dates: match params.get("photoDates") {
            None | Some(Value::Null) => false,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| ToolError::invalid_params("'photoDates' must be true or false"))?,
        },
    };
    let sheet = match params.get("sheet") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_str()
                .filter(|name| !name.is_empty())
                .map(Arc::from)
                .ok_or_else(|| ToolError::invalid_params("'sheet' must be a sheet's name"))?,
        ),
    };
    let offset = match params.get("offset") {
        None | Some(Value::Null) => 0,
        Some(v) => v
            .as_u64()
            .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
            .ok_or_else(|| ToolError::invalid_params("'offset' must be zero or a positive integer"))?,
    };
    Ok(Params {
        paths,
        ask,
        media,
        sheet,
        offset,
    })
}

/// `fields`: the EXIF keys to keep, each by its `ExifFacts` name. Absent keeps every key;
/// an empty list or an unknown name is refused (naming the valid ones), never a silent
/// empty `exif`.
fn parse_fields(params: &Value) -> Result<Option<ExifFields>, ToolError> {
    let valid = || ExifField::ALL.map(ExifField::wire).join(", ");
    let raw = match params.get("fields") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(raw)) if !raw.is_empty() => raw,
        Some(_) => {
            return Err(ToolError::invalid_params(format!(
                "'fields' must list at least one of: {}",
                valid()
            )));
        }
    };
    let fields = raw
        .iter()
        .map(|v| {
            v.as_str()
                .and_then(ExifField::parse)
                .ok_or_else(|| ToolError::invalid_params(format!("'fields' takes only these names: {}", valid())))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(ExifFields::of(fields)))
}
