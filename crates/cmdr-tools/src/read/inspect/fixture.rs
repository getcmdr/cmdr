//! What the inspect cells share, here and in the app: the rule every row keeps, and authored PDFs.

use std::sync::atomic::AtomicBool;

use cmdr_fs::volume::VolumeId;
use pdf_extract::content::{Content as PdfOps, Operation};
use pdf_extract::{Document, Object, Stream, dictionary};
use serde_json::Value;

use super::place::{InspectRow, PlacedRows};
use super::{Ask, FileRow, ReadFailure, ok_row, parse_params, read_content, shape_ok, status_for};
use crate::standalone::Contents;
use crate::{ToolError, ToolResult, sensitive};

/// Every leaf of `value` is a string, a number, or a flag: nowhere for bytes to hide.
pub fn assert_text_only(value: &Value, at: &str) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                assert_text_only(v, &format!("{at}.{key}"));
            }
        }
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                assert_text_only(v, &format!("{at}[{i}]"));
            }
        }
        Value::String(_) | Value::Number(_) | Value::Bool(_) => {}
        Value::Null => panic!("{at} is null: optionals must be skipped, not nulled"),
    }
}

/// A page that draws `text` in Helvetica at the top left.
pub fn text_page(text: &str) -> PdfOps {
    PdfOps {
        operations: vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 12.into()]),
            Operation::new("Td", vec![72.into(), 720.into()]),
            Operation::new("Tj", vec![Object::string_literal(text)]),
            Operation::new("ET", vec![]),
        ],
    }
}

/// A page with a filled rectangle and no text at all: a drawing, or a scan's shape.
pub fn rectangle_page() -> PdfOps {
    PdfOps {
        operations: vec![
            Operation::new("re", vec![100.into(), 100.into(), 200.into(), 200.into()]),
            Operation::new("f", vec![]),
        ],
    }
}

/// A PDF 1.5 with one page per entry of `pages`, and an Info dictionary when asked.
pub fn author_pdf(pages: &[PdfOps], info: Option<(&str, &str)>) -> Document {
    let mut doc = Document::new();
    doc.version = "1.5".to_string();
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let kids: Vec<Object> = pages
        .iter()
        .map(|ops| {
            let content_id = doc.add_object(Stream::new(
                dictionary! {},
                ops.encode().expect("an authored PDF encodes"),
            ));
            doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "Contents" => content_id,
            })
            .into()
        })
        .collect();
    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => count,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    // A file ID pair, which the standard security handler's key derivation needs.
    doc.trailer.set(
        "ID",
        vec![
            Object::string_literal(vec![7u8; 16]),
            Object::string_literal(vec![9u8; 16]),
        ],
    );
    if let Some((title, author)) = info {
        let info_id = doc.add_object(dictionary! {
            "Title" => Object::string_literal(title),
            "Author" => Object::string_literal(author),
        });
        doc.trailer.set("Info", info_id);
    }
    doc
}

/// The bytes of `doc`.
pub fn pdf_bytes(mut doc: Document) -> Vec<u8> {
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("an authored PDF encodes");
    out
}

/// Page one greets, page two names the tenant. Title and author set.
pub fn two_page_pdf() -> Vec<u8> {
    pdf_bytes(author_pdf(
        &[
            text_page("Hello from page one"),
            text_page("Second page mentions the tenant Acme"),
        ],
        Some(("Quarterly report", "Acme Finance")),
    ))
}

/// `inspect_file` over files that stand in for the ones the call names: `contents` answers what's at a path. The
/// params, the protected names, the readers, and the answer's shape are the tool's own; an archive reads as a binary,
/// since only a volume route opens one.
///
/// # Errors
///
/// What the params refused.
pub(crate) fn inspect_over(
    params: &Value,
    volume_id: &VolumeId,
    contents: &(dyn Fn(&str) -> Contents + Sync),
) -> ToolResult {
    let params = parse_params(params)?;
    let paths = params.paths.clone();
    let ask = params.into_ask();
    let rows = paths
        .iter()
        .map(|path| {
            Some(InspectRow {
                volume_id: Some(volume_id.clone()),
                row: row_over(path, &ask, contents(path)),
            })
        })
        .collect();
    let answer = shape_ok(&paths, PlacedRows { rows, nearby: None });
    serde_json::to_value(answer).map_err(|e| ToolError::internal(e.to_string()))
}

fn row_over(path: &str, ask: &Ask, contents: Contents) -> FileRow {
    let owned = path.to_string();
    if let Err(reason) = sensitive::rules_gate(path) {
        return FileRow::protected(owned, reason);
    }
    let Ok(at) = cmdr_fs::app_path::app_text::parse_on_volume(path) else {
        return FileRow::Missing { path: owned };
    };
    let (copy, modified) = match contents {
        Contents::Nothing => return FileRow::Missing { path: owned },
        Contents::Folder => return FileRow::Folder { path: owned },
        Contents::File { copy, modified } => (copy, modified),
    };
    let size = match std::fs::metadata(&copy) {
        Ok(metadata) => metadata.len(),
        Err(error) => return status_for(owned, ReadFailure::Io(error)),
    };
    match read_content(&copy, size, ask, &AtomicBool::new(false)) {
        Ok(content) => ok_row(owned, &at, Some(size), modified, content),
        Err(failure) => status_for(owned, failure),
    }
}
