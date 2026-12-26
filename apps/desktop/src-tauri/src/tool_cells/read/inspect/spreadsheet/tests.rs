//! Tests for the spreadsheet kind, over small workbooks built in memory: the window, its cuts, the
//! stored values, `find`, the private-key check, and what a hostile or broken file answers.
//! They read the wire JSON, which is what the model gets.

#![cfg(unix)] // The routed cells need `LocalPosixVolume` (see `archive_tests.rs`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::test_support::TestDir;
use crate::volume_registry::get_volume_manager;
use cmdr_archive::test_fixtures::{build_zip, deflated};
use cmdr_local::LocalPosixVolume;
use cmdr_tools::testing::read::inspect::fixture::assert_text_only;
use cmdr_tools::testing::read::inspect::params::parse_params;
use cmdr_tools::testing::read::inspect::spreadsheet::{Caps, read_plain_with};
use cmdr_tools::testing::read::inspect::*;

const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// A workbook as its parts. `sheets` are `(name, extra attributes, sheetData body)`.
pub(super) struct Book {
    sheets: Vec<(String, String, String)>,
    strings: String,
    styles: String,
    workbook_extra: String,
}

impl Book {
    pub(super) fn new(sheets: &[(&str, &str)]) -> Self {
        Self {
            sheets: sheets
                .iter()
                .map(|(name, body)| ((*name).into(), String::new(), (*body).into()))
                .collect(),
            strings: String::new(),
            styles: String::new(),
            workbook_extra: String::new(),
        }
    }

    pub(super) fn strings(mut self, strings: &[&str]) -> Self {
        self.strings = strings
            .iter()
            .map(|s| format!("<si><t xml:space=\"preserve\">{s}</t></si>"))
            .collect();
        self
    }

    fn parts(&self) -> Vec<(String, String)> {
        let mut parts = vec![
            (
                "[Content_Types].xml".to_string(),
                "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>".to_string(),
            ),
            (
                "_rels/.rels".to_string(),
                format!(
                    "<Relationships><Relationship Id=\"rId1\" Type=\"{RELS}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"
                ),
            ),
        ];
        let mut listed = String::new();
        let mut rels = format!(
            "<Relationship Id=\"rIdS\" Type=\"{RELS}/sharedStrings\" Target=\"sharedStrings.xml\"/>\
             <Relationship Id=\"rIdT\" Type=\"{RELS}/styles\" Target=\"/xl/styles.xml\"/>"
        );
        for (i, (name, extra, body)) in self.sheets.iter().enumerate() {
            let n = i + 1;
            listed.push_str(&format!(
                "<sheet name=\"{name}\" sheetId=\"{n}\" {extra} r:id=\"rId{n}\"/>"
            ));
            rels.push_str(&format!(
                "<Relationship Id=\"rId{n}\" Type=\"{RELS}/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"
            ));
            parts.push((
                format!("xl/worksheets/sheet{n}.xml"),
                format!("<?xml version=\"1.0\"?><worksheet xmlns=\"{MAIN}\"><sheetData>{body}</sheetData></worksheet>"),
            ));
        }
        parts.push((
            "xl/workbook.xml".into(),
            format!(
                "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELS}\">{}<sheets>{listed}</sheets></workbook>",
                self.workbook_extra
            ),
        ));
        parts.push((
            "xl/_rels/workbook.xml.rels".into(),
            format!("<Relationships>{rels}</Relationships>"),
        ));
        parts.push((
            "xl/sharedStrings.xml".into(),
            format!("<sst xmlns=\"{MAIN}\">{}</sst>", self.strings),
        ));
        parts.push((
            "xl/styles.xml".into(),
            format!("<styleSheet xmlns=\"{MAIN}\">{}</styleSheet>", self.styles),
        ));
        parts
    }

    pub(super) fn bytes(&self) -> Vec<u8> {
        zip_of(&self.parts())
    }
}

fn zip_of(parts: &[(String, String)]) -> Vec<u8> {
    let files: Vec<_> = parts
        .iter()
        .map(|(name, body)| deflated(name.clone(), body.clone().into_bytes()))
        .collect();
    build_zip(&files)
}

/// Shared-string and number cells: `("A1", s(0))`.
fn row(n: usize, cells: &str) -> String {
    format!("<row r=\"{n}\">{cells}</row>")
}

/// Text written in the cell itself, no shared table.
fn inline(at: &str, text: &str) -> String {
    format!("<c r=\"{at}\" t=\"inlineStr\"><is><t>{text}</t></is></c>")
}

fn write(dir: &TestDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// Asks as the model does, through the parameter parse, and answers the file's row.
fn ask(path: &Path, more: Value) -> Value {
    ask_until(path, more, &AtomicBool::new(false))
}

fn ask_until(path: &Path, more: Value, cancel: &AtomicBool) -> Value {
    get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(LocalPosixVolume::local_folder(
            "Test root",
            "/",
            crate::volume_host::host(),
        )),
    );
    let at = crate::test_support::native_app_path(path).wire().into_owned();
    let mut params = more;
    params["paths"] = json!([at]);
    let parsed = parse_params(&params).expect("the parameters parse");
    let row = inspect_path_asking(&at, &parsed.into_ask(), cancel);
    let json = serde_json::to_value(row).unwrap();
    assert_text_only(&json, "row");
    json
}

/// An ordinary budget: text, numbers, a formula's stored result, a gap, and two sheets.
fn budget() -> Book {
    Book::new(&[
        (
            "Plan",
            &[
                row(1, "<c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\" t=\"s\"><v>1</v></c>"),
                row(
                    2,
                    "<c r=\"A2\" t=\"s\"><v>2</v></c><c r=\"B2\"><v>12.5</v></c><c r=\"D2\" t=\"b\"><v>1</v></c>",
                ),
                row(
                    5,
                    "<c r=\"A5\"><f>B2*2</f><v>25</v></c><c r=\"B5\" t=\"e\"><v>#REF!</v></c>",
                ),
            ]
            .concat(),
        ),
        ("Notes &amp; more", &row(1, &inline("A1", "second sheet"))),
    ])
    .strings(&["Item", "Cost", "Tea &amp; cake"])
}

#[test]
fn a_workbook_reads_as_its_sheet_names_and_first_rows() {
    let dir = TestDir::new("inspect_xlsx");
    let row = ask(&write(&dir, "budget.xlsx", &budget().bytes()), json!({}));
    assert_eq!(row["status"], "ok", "{row}");
    let content = &row["content"];
    assert_eq!(content["kind"], "spreadsheet", "{content}");
    assert_eq!(content["sheets"], json!(["Plan", "Notes & more"]));
    let window = &content["window"];
    assert_eq!(window["sheet"], "Plan");
    assert_eq!(
        window["content"], "1\tItem\tCost\n2\tTea & cake\t12.5\t\tTRUE\n5\t25\t#REF!",
        "row numbers lead, a gap keeps its place, and a formula shows its stored result"
    );
    assert_eq!(window["returnedRows"], 3);
    assert_eq!(window["lastRow"], 5);
    assert_eq!(window["truncated"], false);
    assert!(window.get("nextRow").is_none());
}

/// A macro workbook isn't one of the names Cmdr browses as an archive, and a workbook can wear
/// any name: the bytes decide.
#[test]
fn a_workbook_under_another_name_reads_the_same() {
    let dir = TestDir::new("inspect_xlsm");
    for name in ["budget.xlsm", "budget", "budget.dat"] {
        let row = ask(&write(&dir, name, &budget().bytes()), json!({}));
        assert_eq!(row["content"]["window"]["returnedRows"], 3, "{name}: {row}");
    }
}

#[test]
fn a_workbook_inside_a_zip_reads_as_a_workbook() {
    let dir = TestDir::new("inspect_xlsx_in_zip");
    let zip = build_zip(&[deflated("docs/budget.xlsx", budget().bytes())]);
    let path = write(&dir, "bundle.zip", &zip).join("docs/budget.xlsx");
    let row = ask(&path, json!({}));
    assert_eq!(row["content"]["window"]["sheet"], "Plan", "{row}");
}

/// Other zip-container documents still list their parts, and so does a workbook's inside.
#[test]
fn a_word_file_and_a_workbooks_own_parts_still_list_as_an_archive() {
    let dir = TestDir::new("inspect_docx");
    let parts = [
        (
            "_rels/.rels".to_string(),
            format!(
                "<Relationships><Relationship Id=\"rId1\" Type=\"{RELS}/officeDocument\" Target=\"word/document.xml\"/></Relationships>"
            ),
        ),
        (
            "word/document.xml".to_string(),
            "<w:document xmlns:w=\"x\"/>".to_string(),
        ),
    ];
    let row = ask(&write(&dir, "letter.docx", &zip_of(&parts)), json!({}));
    assert_eq!(row["content"]["kind"], "archive", "{row}");
    let book = write(&dir, "budget.xlsx", &budget().bytes());
    let row = ask(&book.join("xl"), json!({}));
    assert_eq!(row["content"]["kind"], "archive", "{row}");
}

#[test]
fn the_window_says_what_it_cut_and_reads_on_by_row_and_sheet() {
    let dir = TestDir::new("inspect_xlsx_window");
    let rows: String = (1..=30)
        .map(|n| row(n, &format!("<c r=\"A{n}\"><v>{}</v></c>", n * 10)))
        .collect();
    let path = write(
        &dir,
        "long.xlsx",
        &Book::new(&[("Data", &rows), ("Other", &row(3, &inline("B3", "here")))]).bytes(),
    );

    let window = ask(&path, json!({ "maxLines": 2 }))["content"]["window"].clone();
    assert_eq!(window["content"], "1\t10\n2\t20");
    assert_eq!(window["truncated"], true);
    assert_eq!(window["nextRow"], 3);
    assert_eq!(window["lastRow"], 30);

    let window = ask(&path, json!({ "startLine": 29 }))["content"]["window"].clone();
    assert_eq!(window["content"], "29\t290\n30\t300");
    assert_eq!(window["truncated"], false);

    let window = ask(&path, json!({ "sheet": "other" }))["content"]["window"].clone();
    assert_eq!(
        window["sheet"], "Other",
        "a sheet's name matches in any case, as in Excel"
    );
    assert_eq!(window["content"], "3\t\there");

    let content = ask(&path, json!({ "sheet": "Nope" }))["content"].clone();
    assert_eq!(content["sheetNotFound"], "Nope");
    assert_eq!(content["sheets"], json!(["Data", "Other"]));
    assert!(content.get("window").is_none());
}

#[test]
fn a_hidden_first_sheet_is_named_but_not_the_one_shown() {
    let dir = TestDir::new("inspect_xlsx_hidden");
    let mut book = Book::new(&[
        ("Lookup", &row(1, &inline("A1", "internal"))),
        ("Front", &row(1, &inline("A1", "shown"))),
    ]);
    book.sheets[0].1 = "state=\"hidden\"".into();
    let content = ask(&write(&dir, "h.xlsx", &book.bytes()), json!({}))["content"].clone();
    assert_eq!(content["hiddenSheets"], json!(["Lookup"]));
    assert_eq!(content["window"]["sheet"], "Front");
}

/// Dates are stored as day counts; the cell's format says which numbers are dates.
#[test]
fn dates_and_times_come_out_readable_and_other_numbers_stay_as_stored() {
    let dir = TestDir::new("inspect_xlsx_dates");
    let cell = |at: &str, style: usize, v: &str| format!("<c r=\"{at}\" s=\"{style}\"><v>{v}</v></c>");
    let body = row(
        1,
        &[
            cell("A1", 1, "46378"),
            cell("B1", 2, "46378.75"),
            cell("C1", 3, "0.5"),
            cell("D1", 4, "1.5"),
            cell("E1", 5, "46378"),
            cell("F1", 0, "46378"),
            cell("G1", 0, "0.10000000000000001"),
            cell("H1", 1, "60"),
            cell("I1", 1, "61"),
        ]
        .concat(),
    );
    let mut book = Book::new(&[("Days", &body)]);
    book.styles = "<numFmts><numFmt numFmtId=\"164\" formatCode=\"yyyy\\-mm\\-dd\\ hh:mm\"/>\
                   <numFmt numFmtId=\"165\" formatCode=\"[h]:mm:ss\"/>\
                   <numFmt numFmtId=\"166\" formatCode=\"[Red]&quot;days&quot;\\ 0.00\"/></numFmts>\
                   <cellStyleXfs><xf numFmtId=\"14\"/></cellStyleXfs>\
                   <cellXfs><xf numFmtId=\"0\"/><xf numFmtId=\"14\"/><xf numFmtId=\"164\"/><xf numFmtId=\"20\"/>\
                   <xf numFmtId=\"165\"/><xf numFmtId=\"166\"/></cellXfs>"
        .into();
    let window =
        |book: &Book| ask(&write(&dir, "d.xlsx", &book.bytes()), json!({}))["content"]["window"]["content"].clone();
    assert_eq!(
        window(&book),
        "1\t2026-12-22\t2026-12-22 18:00\t12:00\t36:00:00\t46378\t46378\t0.1\t1900-02-29\t1900-03-01"
    );
    // Old Mac workbooks count from 1904.
    book.workbook_extra = "<workbookPr date1904=\"1\"/>".into();
    assert!(
        window(&book).as_str().unwrap().starts_with("1\t2030-12-23\t"),
        "{}",
        window(&book)
    );
}

/// ❗ Nothing is computed: a formula nobody saved a result for is counted, never guessed.
#[test]
fn a_formula_with_no_stored_result_is_said_not_computed() {
    let dir = TestDir::new("inspect_xlsx_formula");
    let body = row(1, "<c r=\"A1\"><v>2</v></c><c r=\"B1\"><f>A1*21</f></c>")
        + &row(2, "<c r=\"A2\"><f>[1]Other!A1</f><v>7</v></c>");
    let row = ask(&write(&dir, "f.xlsx", &Book::new(&[("S", &body)]).bytes()), json!({}));
    let window = &row["content"]["window"];
    assert_eq!(window["content"], "1\t2\n2\t7");
    assert_eq!(window["formulasWithoutResult"], 1);
    assert!(
        !row.to_string().contains("A1*21"),
        "a formula's own text stays home: {row}"
    );
}

#[test]
fn long_cells_and_wide_rows_are_cut_and_say_so() {
    let dir = TestDir::new("inspect_xlsx_wide");
    let long = "x".repeat(5_000);
    let body = row(1, &inline("A1", &long)) + &row(2, &inline("ALL2", "far right"));
    let path = write(&dir, "w.xlsx", &Book::new(&[("S", &body)]).bytes());
    let window = ask(&path, json!({}))["content"]["window"].clone();
    assert_eq!(window["cellsCut"], true);
    assert_eq!(window["columnsCut"], true);
    assert!(window["content"].as_str().unwrap().chars().count() < 1_200);
    // `find` still reaches both.
    let hit = ask(&path, json!({ "find": { "query": "FAR" } }))["content"]["find"].clone();
    assert_eq!(hit["lines"][0]["line"], 2);
}

#[test]
fn a_cells_line_breaks_and_tabs_never_look_like_another_cell_or_row() {
    let dir = TestDir::new("inspect_xlsx_breaks");
    let body = row(1, &inline("A1", "one&#10;2\tfake_x000D_\nrow")) + &row(2, &inline("A2", "real"));
    let path = write(&dir, "b.xlsx", &Book::new(&[("S", &body)]).bytes());
    let window = ask(&path, json!({}))["content"]["window"].clone();
    assert_eq!(window["content"], "1\tone 2 fake row\n2\treal");
}

#[test]
fn rich_text_joins_and_phonetic_hints_stay_out() {
    let dir = TestDir::new("inspect_xlsx_rich");
    let mut book = Book::new(&[("S", &row(1, "<c r=\"A1\" t=\"s\"><v>0</v></c>"))]);
    book.strings = "<si><r><t>Kyo</t></r><r><t>to</t></r><rPh sb=\"0\" eb=\"1\"><t>HINT</t></rPh></si>".into();
    let window = ask(&write(&dir, "r.xlsx", &book.bytes()), json!({}))["content"]["window"].clone();
    assert_eq!(window["content"], "1\tKyoto");
}

#[test]
fn find_answers_matching_rows_with_their_sheet() {
    let dir = TestDir::new("inspect_xlsx_find");
    let path = write(&dir, "budget.xlsx", &budget().bytes());
    let content = ask(&path, json!({ "find": { "query": "se" } }))["content"].clone();
    assert!(content.get("window").is_none());
    assert_eq!(content["find"]["totalMatches"], 1, "{content}");
    let hit = &content["find"]["lines"][0];
    assert_eq!(
        (&hit["sheet"], &hit["line"], &hit["text"]),
        (&json!("Notes & more"), &json!(1), &json!("second sheet"))
    );
    let content = ask(&path, json!({ "find": { "query": "12.5" }, "sheet": "Plan" }))["content"].clone();
    assert_eq!(content["find"]["lines"][0]["text"], "Tea & cake\t12.5\t\tTRUE");
}

/// ❗ The gate: a private key anywhere in the workbook refuses all of it, on any sheet, in the
/// shared table or in a cell, split over rich-text runs, whatever was asked for.
#[test]
fn a_private_key_in_any_sheet_refuses_the_whole_workbook() {
    let dir = TestDir::new("inspect_xlsx_key");
    let armor = "-----BEGIN OPENSSH PRIVATE KEY-----";
    let shared = Book::new(&[("S", &row(1, "<c r=\"A1\"><v>1</v></c>"))]).strings(&["fine", armor]);
    let second = Book::new(&[
        ("S", &row(1, "<c r=\"A1\"><v>1</v></c>")),
        ("Backup", &row(900, &inline("C900", armor))),
    ]);
    let computed = Book::new(&[(
        "S",
        &row(1, &format!("<c r=\"A1\" t=\"str\"><f>A2</f><v>{armor}</v></c>")),
    )]);
    let mut split = Book::new(&[("S", "")]);
    split.strings = "<si><r><t>-----BEGIN RSA PRIV</t></r><r><t>ATE KEY-----</t></r></si>".into();
    let name = Book::new(&[("BEGIN PRIVATE KEY", "")]);
    for (which, book) in [
        ("shared", shared),
        ("second", second),
        ("computed", computed),
        ("split", split),
        ("name", name),
    ] {
        for file in ["k.xlsx", "k.xlsm"] {
            let path = write(&dir, file, &book.bytes());
            for more in [json!({}), json!({ "find": { "query": "1" } }), json!({ "sheet": "S" })] {
                let row = ask(&path, more.clone());
                assert_eq!(row["status"], "protected", "{which} {file} {more}: {row}");
            }
        }
    }
}

/// A protected place stays closed before a byte is read, like every other kind.
#[test]
fn a_workbook_in_a_protected_folder_is_refused() {
    let dir = TestDir::new("inspect_xlsx_protected");
    std::fs::create_dir(dir.join(".ssh")).unwrap();
    let row = ask(&write(&dir, ".ssh/hosts.xlsx", &budget().bytes()), json!({}));
    assert_eq!(row["status"], "protected");
}

/// ❗ Broken input answers, and never as an empty sheet.
#[test]
fn a_broken_workbook_says_so() {
    let dir = TestDir::new("inspect_xlsx_broken");
    let replaced = |part: &str, body: &str| {
        let mut parts = budget().parts();
        parts.iter_mut().find(|(name, _)| name == part).expect("a part").1 = body.into();
        zip_of(&parts)
    };
    for file in ["b.xlsx", "b.xlsm"] {
        let path = write(
            &dir,
            file,
            &replaced("xl/workbook.xml", "<workbook><sheets><sheet name="),
        );
        assert_eq!(
            ask(&path, json!({}))["content"]["textUnavailable"],
            "unparseable",
            "{file}"
        );

        // The rows before the damage are good, and the row says where it ended.
        let cut = format!(
            "<worksheet><sheetData>{}<row r=\"2\"><c r=\"A2\"><v>5</c>",
            row(1, "<c><v>4</v></c>")
        );
        let path = write(&dir, file, &replaced("xl/worksheets/sheet1.xml", &cut));
        let window = ask(&path, json!({}))["content"]["window"].clone();
        assert_eq!(window["content"], "1\t4", "{file}");
        assert_eq!(
            (&window["scanIncomplete"], &window["stoppedBy"]),
            (&json!(true), &json!("damage"))
        );

        // No strings to look up: the cells say they couldn't be read, ❌ never blank.
        let path = write(
            &dir,
            file,
            &replaced("xl/sharedStrings.xml", "<sst><si><t>Item</t></si><si><t"),
        );
        let window = ask(&path, json!({}))["content"]["window"].clone();
        assert_eq!(window["unreadableCells"], 2, "{file}: {window}");
        assert!(window["content"].as_str().unwrap().starts_with("1\tItem\t"), "{window}");
    }
    let whole = budget().bytes();
    let path = write(&dir, "half.xlsx", &whole[..whole.len() / 2]);
    assert_ne!(ask(&path, json!({}))["status"], "missing");
    let path = write(&dir, "half.xlsm", &whole[..whole.len() / 2]);
    assert_eq!(ask(&path, json!({}))["status"], "ok");
}

/// A sheet that unpacks to far more than its zip, a runaway shared table, one endless token, and
/// endless nesting each stop at a cap with a typed reason.
#[test]
fn a_hostile_workbook_stops_at_a_cap() {
    let dir = TestDir::new("inspect_xlsx_bomb");
    let caps = Caps {
        unpacked: 200_000,
        shared_text: 10_000,
        shared_strings: 1_000,
        token: 50_000,
    };
    let read = |book: &Book| {
        let path = write(&dir, "bomb.xlsm", &book.bytes());
        let content = read_plain_with(
            &path,
            &[],
            &Ask::from(TextAsk::Window(WindowOpts::default())),
            &AtomicBool::new(false),
            caps,
        )
        .expect("no refusal")
        .expect("a workbook");
        serde_json::to_value(content).unwrap()
    };
    let first = row(1, &inline("A1", "before"));

    let rows = first.clone() + &"<row><c><v>1</v></c></row>".repeat(100_000);
    let content = read(&Book::new(&[("S", &rows)]));
    assert_eq!(
        content["window"]["returnedRows"], 200,
        "the window is whole: {}",
        content["window"]
    );
    assert!(content["window"].get("lastRow").is_none(), "but nobody saw the end");

    let blank = first.clone() + &"<row></row>".repeat(100_000);
    let window = read(&Book::new(&[("S", &blank)]))["window"].clone();
    assert_eq!(
        (&window["content"], &window["stoppedBy"]),
        (&json!("1\tbefore"), &json!("size"))
    );

    let token = first.clone() + &format!("<row r=\"2\"><c t=\"str\"><v>{}</v></c></row>", "y".repeat(120_000));
    let window = read(&Book::new(&[("S", &token)]))["window"].clone();
    assert_eq!(
        (&window["content"], &window["stoppedBy"]),
        (&json!("1\tbefore"), &json!("size"))
    );

    let nested = first.clone() + &"<a>".repeat(20_000);
    let window = read(&Book::new(&[("S", &nested)]))["window"].clone();
    assert_eq!(
        (&window["content"], &window["stoppedBy"]),
        (&json!("1\tbefore"), &json!("damage"))
    );

    let mut strings = Book::new(&[("S", &(first + &row(2, "<c t=\"s\"><v>4000</v></c>")))]);
    strings.strings = "<si/>".repeat(5_000);
    let window = read(&strings)["window"].clone();
    assert_eq!(
        (&window["returnedRows"], &window["unreadableCells"]),
        (&json!(2), &json!(1))
    );
    assert_eq!((&window["stoppedBy"], &window["lastRow"]), (&json!("size"), &json!(2)));
}

/// A document type that spells itself out in entities is never expanded.
#[test]
fn a_custom_entity_expands_to_nothing() {
    let dir = TestDir::new("inspect_xlsx_entity");
    let mut parts = budget().parts();
    let sheet = parts
        .iter_mut()
        .find(|(name, _)| name == "xl/worksheets/sheet1.xml")
        .expect("a sheet");
    sheet.1 = format!(
        "<!DOCTYPE x [<!ENTITY big \"boom\"><!ENTITY f SYSTEM \"file:///etc/hosts\">]><worksheet><sheetData>{}</sheetData></worksheet>",
        row(1, &inline("A1", "a&big;&f;b"))
    );
    let row = ask(&write(&dir, "e.xlsx", &zip_of(&parts)), json!({}));
    assert_eq!(row["content"]["window"]["content"], "1\tab", "{row}");
}

#[test]
fn a_cancelled_read_hands_over_nothing_it_did_not_check() {
    let dir = TestDir::new("inspect_xlsx_cancel");
    let path = write(&dir, "budget.xlsm", &budget().bytes());
    let row = ask_until(&path, json!({}), &AtomicBool::new(true));
    assert!(!row.to_string().contains("Item"), "{row}");
    assert_eq!(row["content"]["textUnavailable"], "timedOut", "{row}");
}

/// Damage at every spot of a small workbook: each answers a row, none panics or hangs.
#[test]
fn no_flipped_byte_panics() {
    let dir = TestDir::new("inspect_xlsx_flips");
    let plain: Vec<_> = budget()
        .parts()
        .into_iter()
        .map(|(name, body)| cmdr_archive::test_fixtures::stored(name, body.into_bytes()))
        .collect();
    let whole = build_zip(&plain);
    for at in (0..whole.len()).step_by(7) {
        let mut bytes = whole.clone();
        bytes[at] ^= 0x15;
        ask(&write(&dir, "flip.xlsm", &bytes), json!({}));
    }
}
