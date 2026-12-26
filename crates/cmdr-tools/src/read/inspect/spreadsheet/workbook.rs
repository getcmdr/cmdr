//! The parts every sheet leans on: the workbook's sheet list, the shared strings, and which cell
//! styles are dates.

use std::collections::HashMap;

use quick_xml::events::Event;

use super::StoppedBy;
use super::dates::{Formats, Kind, kind_of_format};
use super::package::{DAMAGED, Halt, Package, attribute, push_text};
use crate::sensitive::{Protected, refuse_private_key_text};

/// Excel caps a workbook at 65,490 cell styles.
const MAX_STYLES: usize = 100_000;
/// More sheets than any workbook has, and few enough to list.
const MAX_SHEETS: usize = 10_000;
/// Relationships kept per part: a workbook has one per sheet, and a few of its own.
const MAX_RELATIONSHIPS: usize = 20_000;

pub(super) struct Sheet {
    pub(super) name: String,
    pub(super) hidden: bool,
    /// Its part in the package.
    pub(super) part: String,
}

pub(super) struct Workbook {
    /// The sheets with rows.
    pub(super) sheets: Vec<Sheet>,
    pub(super) charts: Vec<Sheet>,
    /// Day 0 is 1904-01-01 (an old Mac workbook), not 1899-12-30.
    pub(super) from_1904: bool,
    strings: Option<String>,
    styles: Option<String>,
}

/// One relationship to a part inside the package. An external one is never kept.
struct Relationship {
    id: String,
    /// The last step of its type's URL: `worksheet`, `sharedStrings`, ... It's the same in the
    /// transitional and the strict namespace.
    kind: String,
    part: String,
}

/// The relationships of the part at `part` (`""` for the package's own).
fn relationships(package: &Package<'_>, part: &str) -> Result<Vec<Relationship>, Halt> {
    let (folder, name) = part.rsplit_once('/').unwrap_or(("", part));
    let rels = match folder {
        "" => format!("_rels/{name}.rels"),
        _ => format!("{folder}/_rels/{name}.rels"),
    };
    let mut found = Vec::new();
    let Some(mut xml) = package.part(&rels)? else {
        return Ok(found);
    };
    while let Some(event) = xml.next()? {
        let (Event::Start(start) | Event::Empty(start)) = &event else {
            continue;
        };
        if found.len() >= MAX_RELATIONSHIPS {
            return Err(Halt::Stopped(StoppedBy::Size));
        }
        if start.local_name().as_ref() != "Relationship"
            || attribute(start, "TargetMode").is_some_and(|mode| mode.eq_ignore_ascii_case("external"))
        {
            continue;
        }
        let (Some(id), Some(kind), Some(target)) = (
            attribute(start, "Id"),
            attribute(start, "Type"),
            attribute(start, "Target"),
        ) else {
            continue;
        };
        found.push(Relationship {
            id,
            kind: kind.rsplit('/').next().unwrap_or_default().to_string(),
            part: resolve(folder, &target),
        });
    }
    Ok(found)
}

/// `target` as a name in the package: from its root with a leading `/`, else from `folder`.
fn resolve(folder: &str, target: &str) -> String {
    let from = if target.starts_with('/') { "" } else { folder };
    let mut steps: Vec<&str> = Vec::new();
    for step in from.split('/').chain(target.split('/')) {
        match step {
            "" | "." => {}
            ".." => {
                steps.pop();
            }
            step => steps.push(step),
        }
    }
    steps.join("/")
}

/// The workbook, or `None` when the package's main part isn't one.
pub(super) fn read_workbook(package: &Package<'_>) -> Result<Option<Workbook>, Halt> {
    let main = relationships(package, "")?
        .into_iter()
        .find(|rel| rel.kind == "officeDocument")
        .map_or_else(|| "xl/workbook.xml".to_string(), |rel| rel.part);
    let Some(mut xml) = package.part(&main)? else {
        return Ok(None);
    };
    let mut rooted = false;
    let mut from_1904 = false;
    let mut listed: Vec<(String, bool, String)> = Vec::new();
    while let Some(event) = xml.next()? {
        let (Event::Start(start) | Event::Empty(start)) = &event else {
            continue;
        };
        let element = start.local_name();
        match element.as_ref() {
            "workbook" if !rooted => rooted = true,
            _ if !rooted => return Ok(None),
            "workbookPr" => {
                from_1904 = attribute(start, "date1904").is_some_and(|on| matches!(on.as_str(), "1" | "true"));
            }
            "sheet" if listed.len() < MAX_SHEETS => {
                let hidden = attribute(start, "state").is_some_and(|state| state != "visible");
                if let (Some(name), Some(id)) = (attribute(start, "name"), attribute(start, "id")) {
                    listed.push((name, hidden, id));
                }
            }
            _ => {}
        }
    }
    if !rooted {
        return Ok(None);
    }
    let rels = relationships(package, &main)?;
    let part_of = |kind: &str| rels.iter().find(|rel| rel.kind == kind).map(|rel| rel.part.clone());
    let mut book = Workbook {
        sheets: Vec::new(),
        charts: Vec::new(),
        from_1904,
        strings: part_of("sharedStrings"),
        styles: part_of("styles"),
    };
    let by_id: HashMap<&str, &Relationship> = rels.iter().map(|rel| (rel.id.as_str(), rel)).collect();
    for (name, hidden, id) in listed {
        let Some(rel) = by_id.get(id.as_str()) else {
            return Err(DAMAGED);
        };
        let sheet = Sheet {
            name,
            hidden,
            part: rel.part.clone(),
        };
        match rel.kind.as_str() {
            "worksheet" => book.sheets.push(sheet),
            _ => book.charts.push(sheet),
        }
    }
    Ok(Some(book))
}

/// Every shared string in one buffer: a `String` each would cost more than most of them hold.
#[derive(Default)]
struct Strings {
    text: String,
    /// Where each ends.
    ends: Vec<usize>,
}

/// What turns a cell's stored value into text.
pub(super) struct Lookup {
    strings: Strings,
    styles: Vec<Kind>,
    pub(super) from_1904: bool,
    /// What cut the shared strings or the styles short: a cell past it can't be read.
    pub(super) stop: Option<StoppedBy>,
}

impl Lookup {
    pub(super) fn string(&self, index: usize) -> Option<&str> {
        let end = *self.strings.ends.get(index)?;
        let start = index.checked_sub(1).map_or(0, |before| self.strings.ends[before]);
        self.strings.text.get(start..end)
    }

    pub(super) fn kind(&self, style: usize) -> Kind {
        self.styles.get(style).copied().unwrap_or(Kind::Number)
    }
}

/// The styles and the shared strings, as far as they read. Every string kept passed the check.
pub(super) fn read_lookup(package: &Package<'_>, book: &Workbook) -> Result<Lookup, Protected> {
    let mut lookup = Lookup {
        strings: Strings::default(),
        styles: Vec::new(),
        from_1904: book.from_1904,
        stop: None,
    };
    let styles = read_styles(package, book.styles.as_deref(), &mut lookup.styles);
    let strings = read_strings(package, book.strings.as_deref(), &mut lookup.strings);
    for outcome in [styles, strings] {
        match outcome {
            Ok(()) => {}
            Err(Halt::Protected(reason)) => return Err(reason),
            Err(Halt::Stopped(by)) => lookup.stop = Some(by),
        }
    }
    Ok(lookup)
}

fn read_strings(package: &Package<'_>, part: Option<&str>, into: &mut Strings) -> Result<(), Halt> {
    let Some(mut xml) = part.map(|part| package.part(part)).transpose()?.flatten() else {
        return Ok(());
    };
    let mut item = String::new();
    let (mut in_text, mut in_hint) = (false, false);
    while let Some(event) = xml.next()? {
        let mut ended = false;
        match &event {
            Event::Start(start) => match start.local_name().as_ref() {
                "si" => item.clear(),
                "t" => in_text = !in_hint,
                // How to pronounce the text, beside it.
                "rPh" => in_hint = true,
                _ => {}
            },
            Event::Empty(start) if start.local_name().as_ref() == "si" => {
                item.clear();
                ended = true;
            }
            Event::End(end) => match end.local_name().as_ref() {
                "t" => in_text = false,
                "rPh" => in_hint = false,
                "si" => ended = true,
                _ => {}
            },
            event if in_text => push_text(event, &mut item),
            _ => {}
        }
        if item.len() > package.caps.token {
            return Err(Halt::Stopped(StoppedBy::Size));
        }
        if ended {
            refuse_private_key_text(&item)?;
            if into.text.len() + item.len() > package.caps.shared_text || into.ends.len() >= package.caps.shared_strings
            {
                return Err(Halt::Stopped(StoppedBy::Size));
            }
            into.text.push_str(&item);
            into.ends.push(into.text.len());
        }
    }
    Ok(())
}

/// Which of the cell styles (`cellXfs`, by position) show a day, a time, or a duration.
fn read_styles(package: &Package<'_>, part: Option<&str>, into: &mut Vec<Kind>) -> Result<(), Halt> {
    let Some(mut xml) = part.map(|part| package.part(part)).transpose()?.flatten() else {
        return Ok(());
    };
    let mut custom: Formats = Formats::new();
    // `cellStyleXfs` holds `xf`s too, and cells don't point there.
    let mut in_cell_styles = false;
    while let Some(event) = xml.next()? {
        match &event {
            Event::Start(start) | Event::Empty(start) => match start.local_name().as_ref() {
                "cellXfs" => in_cell_styles = matches!(event, Event::Start(_)),
                "numFmt" if custom.len() < MAX_STYLES => {
                    let id = attribute(start, "numFmtId").and_then(|id| id.parse().ok());
                    if let (Some(id), Some(code)) = (id, attribute(start, "formatCode")) {
                        custom.insert(id, kind_of_format(&code));
                    }
                }
                "xf" if in_cell_styles && into.len() < MAX_STYLES => {
                    let id: u32 = attribute(start, "numFmtId").and_then(|id| id.parse().ok()).unwrap_or(0);
                    into.push(Kind::of_id(id, &custom));
                }
                _ => {}
            },
            Event::End(end) if end.local_name().as_ref() == "cellXfs" => in_cell_styles = false,
            _ => {}
        }
    }
    Ok(())
}
