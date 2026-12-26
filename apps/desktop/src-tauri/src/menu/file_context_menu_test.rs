//! The file menu's labels show an escaped name as the pane draws it (`menu_label_name`).

use cmdr_fs::app_path::AppNameBuf;
use cmdr_menu::context::file::{FileMenuFacts, PaneFacts, TargetFacts, file_menu};
use cmdr_menu::context::{ContextLabel, ContextRow};
use cmdr_menu::spec::Platform;

use super::{ImageIndexMenuState, menu_label_name};

/// Every word a row shows: the header's text and each label's tokens, submenus included.
fn shown_texts(rows: &[ContextRow], out: &mut Vec<String>) {
    for row in rows {
        match row {
            ContextRow::Header(text) => out.push(text.clone()),
            ContextRow::Item(item) | ContextRow::Check { item, .. } => label_texts(&item.label, out),
            ContextRow::Submenu { label, rows, .. } => {
                label_texts(label, out);
                shown_texts(rows, out);
            }
            ContextRow::Separator | ContextRow::Slot(_) => {}
        }
    }
}

fn label_texts(label: &ContextLabel, out: &mut Vec<String>) {
    match label {
        ContextLabel::Key(text) => out.extend(text.args.iter().map(|(_, value)| value.clone())),
        ContextLabel::Text(text) => out.push(text.clone()),
    }
}

/// A right-click on a name no text spells (a raw byte) labels the header and Copy "name" with
/// U+FFFD per escape, ❌ never the plane-16 escape the frontend sent as the row's address.
#[test]
fn an_escaped_name_labels_the_file_menu_as_shown() {
    let address = AppNameBuf::from_native_bytes(b"caf\xe9.txt")
        .expect("one plain name")
        .wire()
        .into_owned();
    assert!(
        address.contains('\u{10FEE9}'),
        "the address holds an escape: {address:?}"
    );

    let label_name = menu_label_name(&address);
    let facts = FileMenuFacts {
        filename: &label_name,
        is_directory: false,
        is_archive: false,
        rule_app_name: None,
        pane: PaneFacts::default(),
        image_index: ImageIndexMenuState::default(),
        target: TargetFacts {
            count: 1,
            count_text: None,
            size_text: None,
            holds_archive: false,
        },
        same_kind: None,
    };
    let mut texts = Vec::new();
    shown_texts(&file_menu(&facts, Platform::MacOs), &mut texts);

    assert!(
        texts.iter().any(|text| text == "caf\u{FFFD}.txt"),
        "the header names the row as shown: {texts:?}"
    );
    assert!(
        texts.iter().all(|text| !text.chars().any(cmdr_fs::app_path::is_escape)),
        "no label shows an escape: {texts:?}"
    );
}

/// A name with no escape labels the menu exactly as sent.
#[test]
fn a_plain_name_labels_the_file_menu_as_sent() {
    assert_eq!(menu_label_name("photo.jpg"), "photo.jpg");
}
