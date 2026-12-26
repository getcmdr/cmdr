//! Pins every context menu's rows (`file.rs`, `popups.rs`) and what a pick of each asks for
//! (`click.rs`), on every host.
//!
//! A real `muda::Menu` panics off the main thread, so no unit test can build a popup and read it
//! back; the rows are the menu, so a snapshot of them pins what the user sees. `render` writes one
//! line per row, so a change shows up here as a diff to review.

use super::click::{ContextClick, ViewerEditActionKind, VolumeAction, context_click};
use super::file::{
    FILENAME_MAX_CHARS, FileMenuFacts, PaneFacts, SELECTION_ROWS, SelectionRow, TargetFacts, file_menu, header_label,
};
use super::image_index::ImageIndexMenuState;
use super::popups::{
    BreadcrumbVolume, DetachWord, HeaderColumnPick, HeaderColumns, PaneSide, QueueRowMenuAction, QueueRowMenuEntry,
    breadcrumb_menu, date_sort_pick, function_key_bar_menu, header_column_pick, header_sort_menu, parent_row_menu,
    queue_row_menu, tab_menu, viewer_text_menu,
};
use super::{ContextLabel, ContextMenuShortcuts, ContextRow, Shortcut, Slot, truncate_for_menu_label};
use crate::columns::{FullColumn, FullColumnSet};
use crate::ids::{
    CONTEXT_MENU_TARGET_ID, FAVORITES_ADD_CONTEXT_ID, FILE_COPY_ID, FILE_VIEW_ID, SORT_BY_ADDED_ID, SORT_BY_CREATED_ID,
    SORT_BY_MODIFIED_ID, TOGGLE_SELECTION_ID, menu_id_to_command,
};
use crate::labels::SameKindTarget;
use crate::spec::Platform;
use cmdr_sort::SortColumn;

fn label(label: &ContextLabel) -> String {
    match label {
        ContextLabel::Key(text) if text.args.is_empty() => text.key.to_string(),
        ContextLabel::Key(text) => {
            let args: Vec<String> = text.args.iter().map(|(k, v)| format!("{k}={v}")).collect();
            format!("{}({})", text.key, args.join(","))
        }
        ContextLabel::Text(text) => format!("\"{text}\""),
    }
}

fn shortcut(shortcut: Shortcut, id: &str) -> String {
    match shortcut {
        Shortcut::None => String::new(),
        Shortcut::OfMenuId(own) if own == id.strip_prefix(crate::ids::CONTEXT_ROW_PREFIX).unwrap_or(id) => {
            " [own]".to_string()
        }
        Shortcut::OfMenuId(other) => format!(" [of {other}]"),
        Shortcut::OfCommand(command) => format!(" [command {command}]"),
        Shortcut::Fixed(accelerator) => format!(" [{accelerator}]"),
    }
}

/// `kind id label [shortcut] state`, nested submenus indented under their row.
fn render(rows: &[ContextRow]) -> String {
    let mut out = String::new();
    render_into(rows, 0, &mut out);
    out
}

fn render_into(rows: &[ContextRow], depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    for row in rows {
        let line = match row {
            ContextRow::Item(item) => format!(
                "item {} {}{}{}",
                item.id,
                label(&item.label),
                shortcut(item.shortcut, &item.id),
                if item.enabled { "" } else { " disabled" }
            ),
            ContextRow::Check { item, checked } => format!(
                "check {} {}{}{}",
                item.id,
                label(&item.label),
                shortcut(item.shortcut, &item.id),
                if *checked { " checked" } else { "" }
            ),
            ContextRow::Submenu { id, label: text, .. } => {
                format!("submenu {} {}", id.unwrap_or("-"), label(text))
            }
            ContextRow::Header(text) => format!("header \"{text}\""),
            ContextRow::Separator => "separator".to_string(),
            ContextRow::Slot(slot) => format!("slot {slot:?}"),
        };
        out.push_str(&pad);
        out.push_str(&line);
        out.push('\n');
        if let ContextRow::Submenu { rows, .. } = row {
            render_into(rows, depth + 1, out);
        }
    }
}

const EVERY_PANE_FACT: PaneFacts = PaneFacts {
    restrict_destination_actions: false,
    can_show_in_folder: false,
    can_open_terminal_here: true,
    can_share: true,
    can_tag: true,
    can_favorite: true,
    can_share_link: true,
    can_open_in_new_tab: true,
    can_change_attributes: true,
};

fn facts<'a>(filename: &'a str, is_directory: bool, pane: PaneFacts) -> FileMenuFacts<'a> {
    FileMenuFacts {
        filename,
        is_directory,
        is_archive: false,
        rule_app_name: None,
        pane,
        image_index: ImageIndexMenuState::default(),
        target: TargetFacts {
            count: 1,
            count_text: None,
            size_text: Some("2.1 MB"),
            holds_archive: false,
        },
        same_kind: None,
    }
}

const MAC_FILE_ROW: &str = "\
header \"photo.jpg · 2.1 MB\"
separator
item ctx:open menu.file.open
slot OpenWith
item ctx:file_view menu.file.view [own]
item ctx:edit menu.context.edit [own]
separator
submenu - menu.context.selection
  item ctx:toggle_selection menu.context.toggleSelection [own]
  item ctx:select_all_files menu.select.all [own]
  item ctx:deselect_all menu.select.deselectAll [own]
  item ctx:select_same_kind menu.select.sameExtension(extension=jpg) [own]
  item ctx:invert_selection menu.select.invert [own]
  separator
  item ctx:select_files menu.select.files [own]
  item ctx:deselect_files menu.select.deselectFiles [own]
separator
slot TagColors
item ctx:tags_edit menu.file.tags [own]
separator
item ctx:file_copy menu.file.copy [own]
item ctx:file_move menu.file.move [own]
item ctx:file_duplicate menu.file.duplicate [own]
item ctx:file_compress menu.file.compress [own]
item ctx:rename menu.file.rename [own]
item ctx:change_attributes menu.file.changeAttributes [own]
separator
item ctx:file_new_folder menu.file.newFolder [own]
item ctx:file_new_file menu.file.newFile [own]
separator
item ctx:file_delete menu.file.delete [own]
separator
item ctx:show_in_finder menu.file.showInFileManager [own]
item ctx:open_terminal_here menu.file.openTerminalHere [own]
slot Share
item ctx:copy_filename menu.context.copyNamed(name=photo.jpg) [own]
item ctx:copy_path menu.edit.copyPath [own]
submenu share_link_submenu menu.context.copyShareLink
  item ctx:share_link_seven_days menu.context.shareLinkSevenDays [own]
  item ctx:share_link_one_day menu.context.shareLinkOneDay [own]
  item ctx:share_link_one_hour menu.context.shareLinkOneHour [own]
slot GoogleDrive
slot ICloudEviction
slot FileProvider
separator
item ctx:get_info menu.file.getInfo [own]
item ctx:tell_me_about menu.file.tellMeAbout [own]
item ctx:quick_look menu.file.quickLook
slot Services
";

#[test]
fn a_mac_file_row_reads_top_to_bottom() {
    let same_kind = SameKindTarget::SameExtension {
        extension: "jpg".to_string(),
    };
    let facts = FileMenuFacts {
        same_kind: Some(&same_kind),
        ..facts("photo.jpg", false, EVERY_PANE_FACT)
    };
    assert_eq!(render(&file_menu(&facts, Platform::MacOs)), MAC_FILE_ROW);
}

/// On an archive, Open follows the Enter setting, so the two explicit ones sit right under it with
/// their own keys; on a plain file they'd only repeat Open.
#[test]
fn an_archive_row_offers_browse_inside_and_open_in_default_app_under_open() {
    let archive = FileMenuFacts {
        is_archive: true,
        ..facts("comic.cbz", false, EVERY_PANE_FACT)
    };
    let rendered = render(&file_menu(&archive, Platform::MacOs));
    assert!(
        rendered.contains(
            "item ctx:open menu.file.open\n\
             item ctx:browse_inside menu.context.browseInside [own]\n\
             item ctx:open_in_default_app menu.context.openInDefaultApp [own]\n\
             slot OpenWith\n"
        ),
        "{rendered}"
    );
    assert_eq!(
        menu_id_to_command("browse_inside").map(|(id, _)| id),
        Some("nav.browseInside")
    );
    assert_eq!(
        menu_id_to_command("open_in_default_app").map(|(id, _)| id),
        Some("nav.openInDefaultApp")
    );

    let plain = render(&file_menu(&facts("notes.txt", false, EVERY_PANE_FACT), Platform::MacOs));
    assert!(
        !plain.contains("browse_inside") && !plain.contains("open_in_default_app"),
        "{plain}"
    );
}

/// The open follows Cmdr's rules, so with a rule for the type the item names the rule's app:
/// "Open in default app" would promise the system's app and launch another (#1778).
#[test]
fn an_archive_a_rule_covers_names_the_rule_app_on_open_in_default_app() {
    let archive = FileMenuFacts {
        is_archive: true,
        rule_app_name: Some("Comic Reader"),
        ..facts("comic.cbz", false, EVERY_PANE_FACT)
    };
    let rendered = render(&file_menu(&archive, Platform::MacOs));
    assert!(
        rendered.contains("item ctx:open_in_default_app menu.context.openInRuleApp(appName=Comic Reader) [own]\n"),
        "{rendered}"
    );

    // A rule on a plain file changes nothing: the item exists only on an archive.
    let plain = FileMenuFacts {
        rule_app_name: Some("foobar2000"),
        ..facts("song.flac", false, EVERY_PANE_FACT)
    };
    assert!(!render(&file_menu(&plain, Platform::MacOs)).contains("open_in_default_app"));
}

const WINDOWS_AND_LINUX_FOLDER_ROW: &str = "\
header \"Photos\"
separator
item ctx:open_in_new_tab menu.context.openInNewTab [own]
submenu - menu.context.selection
  item ctx:toggle_selection menu.context.toggleSelection [own]
  item ctx:select_all_files menu.select.all [own]
  item ctx:deselect_all menu.select.deselectAll [own]
  item ctx:select_same_kind menu.select.sameKind [own]
  item ctx:invert_selection menu.select.invert [own]
  separator
  item ctx:select_files menu.select.files [own]
  item ctx:deselect_files menu.select.deselectFiles [own]
separator
item ctx:file_copy menu.file.copy [own]
item ctx:file_move menu.file.move [own]
item ctx:file_duplicate menu.file.duplicate [own]
item ctx:file_compress menu.file.compress [own]
item ctx:rename menu.file.rename [own]
item ctx:change_attributes menu.file.changeAttributes [own]
separator
item ctx:file_new_folder menu.file.newFolder [own]
item ctx:file_new_file menu.file.newFile [own]
separator
item ctx:file_delete menu.file.delete [own]
separator
item ctx:show_in_finder menu.file.showInFileManager [own]
item ctx:copy_filename menu.context.copyNamed(name=Photos) [own]
item ctx:copy_path menu.edit.copyPath [own]
separator
item favorites_add_context menu.context.addToFavorites
separator
item media_index_add_folder menu.mediaIndex.addFolder
item media_index_exclude_folder menu.mediaIndex.excludeFolder
separator
item ctx:tell_me_about menu.file.tellMeAbout [own]
";

/// Windows and Linux have none of the macOS rows and no slot (no OS hook to fill one); a folder
/// has no Open group and no share link, and gets favorites and the image-search group. Tell me
/// about this ends the menu on every OS.
#[test]
fn a_windows_or_linux_folder_row_has_no_mac_rows() {
    let facts = FileMenuFacts {
        image_index: ImageIndexMenuState {
            enabled: true,
            ..ImageIndexMenuState::default()
        },
        target: TargetFacts::default(),
        ..facts("Photos", true, EVERY_PANE_FACT)
    };
    for platform in [Platform::Windows, Platform::Linux] {
        assert_eq!(
            render(&file_menu(&facts, platform)),
            WINDOWS_AND_LINUX_FOLDER_ROW,
            "on {platform:?}"
        );
    }
}

/// The search-results snapshot: no Rename, Duplicate, or create items, plus Show in folder keyed
/// like Go to parent; Share and Services stay, Open terminal here greys.
#[test]
fn a_search_result_row_drops_the_destination_actions() {
    let pane = PaneFacts {
        restrict_destination_actions: true,
        can_show_in_folder: true,
        can_open_terminal_here: false,
        can_share: true,
        ..PaneFacts::default()
    };
    let rendered = render(&file_menu(&facts("a.txt", false, pane), Platform::MacOs));
    for absent in [
        "file_duplicate",
        "rename",
        "file_new_folder",
        "file_new_file",
        "TagColors",
        "share_link",
    ] {
        assert!(!rendered.contains(absent), "{absent} in\n{rendered}");
    }
    assert!(rendered.contains("item show_search_result_in_folder menu.context.showInFolder [of go_parent]\n"));
    assert!(rendered.contains("item ctx:open_terminal_here menu.file.openTerminalHere [own] disabled\n"));
    assert!(rendered.contains("slot Share\n") && rendered.contains("slot Services\n"));
}

/// Extract sits right below Compress over an archive, on every platform and on a pane that can't
/// be written to, since it reads the source. Without an archive there's no row.
#[test]
fn an_archive_row_offers_extract_right_below_compress() {
    let restricted = PaneFacts {
        restrict_destination_actions: true,
        ..PaneFacts::default()
    };
    for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
        for pane in [EVERY_PANE_FACT, restricted] {
            let mut archive = facts("photos.zip", false, pane);
            assert!(!render(&file_menu(&archive, platform)).contains("file_extract"));
            archive.target.holds_archive = true;
            let rendered = render(&file_menu(&archive, platform));
            assert!(
                rendered.contains(
                    "item ctx:file_compress menu.file.compress [own]\nitem ctx:file_extract menu.file.extract [own]\n"
                ),
                "{rendered}"
            );
        }
    }
}

/// A surface that can't answer anything (`PaneFacts::default()`) offers nothing that needs a yes.
#[test]
fn the_default_pane_offers_nothing_gated() {
    let rows = file_menu(&facts("a", true, PaneFacts::default()), Platform::MacOs);
    let rendered = render(&rows);
    for absent in [
        "slot TagColors",
        "tags_edit",
        "slot Share",
        "slot Services",
        "favorites_add_context",
        "show_search_result",
        "open_in_new_tab",
        "change_attributes",
    ] {
        assert!(!rendered.contains(absent), "{absent} in\n{rendered}");
    }
}

/// The order David settled on. A submenu is cheap to reorder by accident and expensive to notice.
#[test]
fn the_selection_submenu_splits_act_now_from_the_dialogs() {
    assert!(matches!(SELECTION_ROWS[0], SelectionRow::Item(TOGGLE_SELECTION_ID, _)));
    assert!(matches!(SELECTION_ROWS[5], SelectionRow::Separator));
}

/// Every row the crate builds, in every menu, on every platform.
fn every_menu() -> Vec<Vec<ContextRow>> {
    let mut menus = Vec::new();
    for platform in Platform::ALL {
        let image_index = ImageIndexMenuState {
            enabled: true,
            ..ImageIndexMenuState::default()
        };
        for is_directory in [false, true] {
            for pane in [
                EVERY_PANE_FACT,
                PaneFacts {
                    restrict_destination_actions: true,
                    can_show_in_folder: true,
                    ..EVERY_PANE_FACT
                },
            ] {
                menus.push(file_menu(
                    &FileMenuFacts {
                        image_index,
                        ..facts("f", is_directory, pane)
                    },
                    platform,
                ));
            }
        }
        for chosen in [false, true] {
            menus.push(file_menu(
                &FileMenuFacts {
                    image_index: ImageIndexMenuState { chosen, ..image_index },
                    ..facts("f", true, EVERY_PANE_FACT)
                },
                platform,
            ));
            menus.push(file_menu(
                &FileMenuFacts {
                    image_index: ImageIndexMenuState {
                        excluded: true,
                        ..image_index
                    },
                    ..facts("f", true, EVERY_PANE_FACT)
                },
                platform,
            ));
        }
        menus.push(viewer_text_menu(true, platform));
    }
    menus.push(parent_row_menu());
    menus.push(function_key_bar_menu());
    menus.push(breadcrumb_menu(Some(BreadcrumbVolume {
        name: "Backup",
        busy: false,
        word: DetachWord::Eject,
        offer_eject_all: true,
    })));
    menus.push(tab_menu(false, true, true));
    for pane in [PaneSide::Left, PaneSide::Right] {
        menus.push(header_sort_menu(
            pane,
            None,
            Some(full_columns(true, FullColumnSet::DEFAULT)),
        ));
    }
    menus.push(queue_row_menu(
        &QueueRowMenuAction::ALL.map(|action| QueueRowMenuEntry::Item { action, enabled: true }),
    ));
    menus
}

fn item_ids(rows: &[ContextRow], out: &mut Vec<String>) {
    for row in rows {
        match row {
            ContextRow::Item(item) | ContextRow::Check { item, .. } => out.push(item.id.clone()),
            ContextRow::Submenu { rows, .. } => item_ids(rows, out),
            ContextRow::Header(_) | ContextRow::Separator | ContextRow::Slot(_) => {}
        }
    }
}

/// ❗ A row whose pick resolves to nothing draws, looks clickable, and does nothing, on both hosts.
#[test]
fn every_row_the_crate_builds_has_a_click() {
    for menu in every_menu() {
        let mut ids = Vec::new();
        item_ids(&menu, &mut ids);
        for id in ids {
            assert!(context_click(&id).is_some(), "the `{id}` row does nothing when picked");
        }
    }
}

/// Every row a native menu has, minus the OS-filled slots, in the same order and state.
fn native_rows(rows: &[ContextRow], out: &mut Vec<String>) {
    for row in rows {
        match row {
            ContextRow::Item(item) => out.push(format!("item {} {}", item.id, item.enabled)),
            ContextRow::Check { item, checked } => out.push(format!("check {} {} {checked}", item.id, item.enabled)),
            ContextRow::Submenu { rows, .. } => {
                out.push("submenu".to_string());
                native_rows(rows, out);
            }
            ContextRow::Header(text) => out.push(format!("header {text}")),
            ContextRow::Separator => out.push("separator".to_string()),
            ContextRow::Slot(_) => {}
        }
    }
}

fn page_drawn(rows: &[crate::page::Row], out: &mut Vec<String>) {
    use crate::page::{Row, RowLabel};
    for row in rows {
        match row {
            Row::Item { id, enabled, .. } => out.push(format!("item {id} {enabled}")),
            Row::Check {
                id, enabled, checked, ..
            } => out.push(format!("check {id} {enabled} {checked}")),
            Row::Submenu { rows, .. } => {
                out.push("submenu".to_string());
                page_drawn(rows, out);
            }
            Row::Header {
                label: RowLabel::Text { text },
            } => out.push(format!("header {text}")),
            Row::Separator => out.push("separator".to_string()),
            other => out.push(format!("unexpected {other:?}")),
        }
    }
}

/// A page draws each right-click menu with the native menu's rows (Windows' in-page menus, the
/// demo): every row but the OS's slots, in order, enabled and checked alike, and exactly the
/// enabled ids are pickable.
#[test]
fn a_page_draws_every_menu_with_the_native_rows() {
    for menu in every_menu() {
        let mut live = std::collections::HashSet::new();
        let drawn =
            crate::page::context::page_rows(&menu, &ContextMenuShortcuts::default(), Platform::Windows, &mut live);
        let (mut native, mut page) = (Vec::new(), Vec::new());
        native_rows(&menu, &mut native);
        page_drawn(&drawn, &mut page);
        assert_eq!(page, native);
        let enabled: std::collections::HashSet<String> = native
            .iter()
            .filter_map(|line| line.strip_prefix("item ").or_else(|| line.strip_prefix("check ")))
            .filter_map(|rest| {
                let mut parts = rest.split(' ');
                let id = parts.next()?;
                (parts.next() == Some("true")).then(|| id.to_string())
            })
            .collect();
        assert_eq!(live, enabled);
    }
}

/// Every lane that isn't a command, read off its id.
#[test]
fn the_special_lanes_read_off_their_ids() {
    assert_eq!(context_click(FAVORITES_ADD_CONTEXT_ID), Some(ContextClick::AddFavorite));
    assert_eq!(context_click("tab_pin"), Some(ContextClick::Tab("tab_pin")));
    assert_eq!(
        context_click("eject_all_volumes"),
        Some(ContextClick::Volume(VolumeAction::EjectAll))
    );
    assert_eq!(
        context_click("viewer_context_copy"),
        Some(ContextClick::ViewerText(ViewerEditActionKind::Copy))
    );
    assert_eq!(
        context_click("queue_row_pause"),
        Some(ContextClick::QueueRow(QueueRowMenuAction::Pause))
    );
    assert_eq!(
        context_click("date_sort_menu_right_added"),
        Some(ContextClick::DateSort {
            pane: PaneSide::Right,
            column: SortColumn::Added
        })
    );
    // A command row carries the right-click prefix and says so; the bar's bare id is no
    // context row, so a pick of it can't pass for a right-click.
    assert_eq!(
        context_click("ctx:tell_me_about"),
        Some(ContextClick::RowCommand {
            command_id: "file.tellMeAbout",
            scope: crate::ids::CommandScope::FileScoped,
        })
    );
    assert_eq!(context_click(FILE_COPY_ID), None);
    // A row with its own lane keeps its bare id: the prefix is for command rows only.
    assert_eq!(context_click("ctx:tab_pin"), None);
    // A slot's rows are the host's: they never classify here.
    assert_eq!(context_click("tag-color:1"), None);
    assert_eq!(context_click("open-with:com.apple.Preview"), None);
}

/// A click on the header does nothing, on top of the item being disabled: a stray mapping would
/// fire a real command from a line that is only a label.
#[test]
fn the_header_maps_to_no_command() {
    assert!(context_click(CONTEXT_MENU_TARGET_ID).is_none());
}

// --- Accelerators ---

fn shortcuts(pairs: &[(&str, &str)]) -> ContextMenuShortcuts {
    ContextMenuShortcuts::from_pairs(pairs.iter().copied())
}

/// Rebind Copy in Settings and the right-click menu says the new key, in the spelling the
/// frontend captures on each platform.
#[test]
fn a_rebound_command_shows_the_new_key() {
    let map = shortcuts(&[("file.copy", "⌘⇧K")]);
    assert_eq!(
        map.for_menu_item(FILE_COPY_ID, Platform::MacOs).as_deref(),
        Some("Cmd+Shift+K")
    );
    let map = shortcuts(&[("file.copy", "Ctrl+Shift+K")]);
    for platform in [Platform::Windows, Platform::Linux] {
        assert_eq!(
            map.for_menu_item(FILE_COPY_ID, platform).as_deref(),
            Some("Ctrl+Shift+K"),
            "on {platform:?}"
        );
    }
}

/// A bare key stays a real label here, where the menu bar would refuse one: a popup accelerator
/// is never registered, so it can't swallow the key app-wide. Space is the only place the
/// toggle-selection shortcut is discoverable.
#[test]
fn a_bare_key_still_labels_a_popup_item() {
    let map = shortcuts(&[("selection.toggle", "Space")]);
    assert_eq!(
        map.for_menu_item(TOGGLE_SELECTION_ID, Platform::MacOs),
        Some("Space".to_string())
    );
}

/// An unbound command shows no label, and an item with no command behind it can't resolve one.
#[test]
fn an_unbound_or_commandless_item_shows_nothing() {
    let map = shortcuts(&[("file.copy", "F5"), ("favorites.add", "⌘D")]);
    assert_eq!(map.for_menu_item(FILE_VIEW_ID, Platform::MacOs), None);
    assert_eq!(map.for_menu_item(FAVORITES_ADD_CONTEXT_ID, Platform::MacOs), None);
}

/// The queue's single-letter keys show beside their items, bare, the way the row's chips print them.
#[test]
fn a_bare_queue_key_labels_its_item() {
    let map: ContextMenuShortcuts =
        serde_json::from_str(r#"{"queue.cancel": "C", "queue.toggleSelected": "Space", "queue.moveEarlier": "⌥↑"}"#)
            .expect("shortcuts parse");
    let resolve = |action: QueueRowMenuAction| Shortcut::OfCommand(action.command_id()).resolve(&map, Platform::MacOs);
    assert_eq!(resolve(QueueRowMenuAction::Cancel).as_deref(), Some("C"));
    assert_eq!(resolve(QueueRowMenuAction::Select).as_deref(), Some("Space"));
    assert_eq!(resolve(QueueRowMenuAction::MoveEarlier).as_deref(), Some("Alt+Up"));
}

// --- The small menus ---

#[test]
fn the_small_menus_read_top_to_bottom() {
    assert_eq!(
        render(&breadcrumb_menu(Some(BreadcrumbVolume {
            name: "Backup",
            busy: true,
            word: DetachWord::Eject,
            offer_eject_all: true,
        }))),
        "\
item ctx:copy_current_dir_path menu.breadcrumb.copyPath [own]
item eject_volume menu.volume.ejectBusy(name=Backup) disabled
item eject_all_volumes menu.volume.ejectAllBusy disabled
"
    );
    assert_eq!(
        render(&breadcrumb_menu(Some(BreadcrumbVolume {
            name: "Pixel 8",
            busy: false,
            word: DetachWord::Disconnect,
            offer_eject_all: false,
        }))),
        "\
item ctx:copy_current_dir_path menu.breadcrumb.copyPath [own]
item eject_volume menu.network.disconnect
"
    );
    assert_eq!(
        render(&tab_menu(true, false, false)),
        "\
item tab_pin menu.tab.unpinTab
separator
item tab_close_others menu.tab.closeOtherTabs disabled
item tab_close menu.tab.closeTab disabled
"
    );
    assert_eq!(
        render(&viewer_text_menu(false, Platform::MacOs)),
        "\
item viewer_context_copy menu.edit.copy [Cmd+C] disabled
item viewer_context_select_all menu.select.all [Cmd+A]
"
    );
    for platform in [Platform::Windows, Platform::Linux] {
        assert_eq!(
            render(&viewer_text_menu(true, platform)),
            "\
item viewer_context_copy menu.edit.copy [Ctrl+C]
item viewer_context_select_all menu.select.all [Ctrl+A]
",
            "on {platform:?}"
        );
    }
    assert_eq!(
        render(&parent_row_menu()),
        "item favorites_add_context menu.context.addToFavorites\n"
    );
    assert_eq!(
        render(&function_key_bar_menu()),
        "item function_key_bar_hide menu.context.hideFunctionKeyBar\n"
    );
}

#[test]
fn the_date_popup_checks_the_requested_date_only() {
    assert_eq!(
        render(&header_sort_menu(PaneSide::Right, Some(SortColumn::Created), None)),
        "\
check date_sort_menu_right_modified menu.sort.dateModified
check date_sort_menu_right_created menu.sort.dateCreated checked
check date_sort_menu_right_added menu.sort.dateAdded
"
    );
    // A Name sort, or a search pane in its ranked order, asked for no date.
    for requested in [Some(SortColumn::Name), Some(SortColumn::Size), None] {
        assert!(!render(&header_sort_menu(PaneSide::Left, requested, None)).contains("checked"));
    }
}

/// ❗ A bar id here would route the pick through `menu-sort`, sorting the FOCUSED pane; the pick
/// carries the pane the menu opened over instead.
#[test]
fn every_date_id_reads_back_as_its_pane_and_never_a_bar_id() {
    for pane in [PaneSide::Left, PaneSide::Right] {
        let mut ids = Vec::new();
        item_ids(&header_sort_menu(pane, None, None), &mut ids);
        for id in ids {
            assert!(![SORT_BY_MODIFIED_ID, SORT_BY_CREATED_ID, SORT_BY_ADDED_ID].contains(&id.as_str()));
            assert_eq!(menu_id_to_command(&id), None, "{id}");
            assert_eq!(date_sort_pick(&id).map(|(p, _)| p), Some(pane));
        }
    }
    assert_eq!(date_sort_pick("sort_by_added"), None);
    assert_eq!(date_sort_pick("date_sort_menu_left_name"), None);
}

fn full_columns(auto_widths: bool, visible: FullColumnSet) -> HeaderColumns {
    HeaderColumns { auto_widths, visible }
}

/// A Full file pane's popup adds the four column checks and "Automatic column widths" below the
/// dates, checked by the pane's tab; Brief and search results (`None`) leave them out.
#[test]
fn the_header_popup_carries_the_column_rows_where_asked() {
    let visible: FullColumnSet = [FullColumn::Tags, FullColumn::Date].into_iter().collect();
    assert_eq!(
        render(&header_sort_menu(
            PaneSide::Left,
            None,
            Some(full_columns(true, visible))
        )),
        "\
check date_sort_menu_left_modified menu.sort.dateModified
check date_sort_menu_left_created menu.sort.dateCreated
check date_sort_menu_left_added menu.sort.dateAdded
separator
check header_column_tags_left menu.view.column.tags checked
check header_column_size_left menu.view.column.size
check header_column_date_left menu.view.column.date checked
check header_column_attributes_left menu.view.column.attributes
separator
check auto_column_widths_left menu.view.autoColumnWidths checked
"
    );
    let manual = render(&header_sort_menu(
        PaneSide::Left,
        None,
        Some(full_columns(false, visible)),
    ));
    assert!(!manual.contains("autoColumnWidths checked"));
    let brief = render(&header_sort_menu(PaneSide::Left, None, None));
    assert!(!brief.contains("auto_column_widths") && !brief.contains("header_column"));
}

/// Every column row's pick names the popup's pane and what it does, and none runs a bar command
/// (which would act on the focused pane instead).
#[test]
fn every_header_column_row_picks_its_pane_and_action() {
    for pane in [PaneSide::Left, PaneSide::Right] {
        let rows = header_sort_menu(pane, None, Some(full_columns(true, FullColumnSet::DEFAULT)));
        let mut ids = Vec::new();
        item_ids(&rows, &mut ids);
        let picks: Vec<_> = ids.iter().filter_map(|id| header_column_pick(id)).collect();
        let expected: Vec<_> = FullColumn::ALL
            .into_iter()
            .map(|column| (pane, HeaderColumnPick::Toggle { column }))
            .chain([(pane, HeaderColumnPick::AutoWidths)])
            .collect();
        assert_eq!(picks, expected);
        for id in ids.iter().filter(|id| header_column_pick(id).is_some()) {
            assert_eq!(menu_id_to_command(id), None, "{id}");
            let (pane, pick) = header_column_pick(id).unwrap();
            assert_eq!(context_click(id), Some(ContextClick::FullColumns { pane, pick }));
        }
    }
    assert_eq!(header_column_pick("column_tags"), None);
}

/// The pick crosses IPC as a tagged union the frontend switches on.
#[test]
fn a_header_column_pick_crosses_the_wire_tagged() {
    let toggle = HeaderColumnPick::Toggle {
        column: FullColumn::Attributes,
    };
    assert_eq!(
        serde_json::to_string(&toggle).unwrap(),
        r#"{"kind":"toggle","column":"attributes"}"#
    );
    assert_eq!(
        serde_json::to_string(&HeaderColumnPick::AutoWidths).unwrap(),
        r#"{"kind":"autoWidths"}"#
    );
    let columns: HeaderColumns = serde_json::from_str(r#"{"autoWidths":false,"visible":["size"]}"#).unwrap();
    assert_eq!(columns, full_columns(false, [FullColumn::Size].into_iter().collect()));
}

#[test]
fn every_queue_action_round_trips_and_owns_its_id() {
    for action in QueueRowMenuAction::ALL {
        assert_eq!(QueueRowMenuAction::from_menu_id(action.menu_id()), Some(action));
        assert_eq!(menu_id_to_command(action.menu_id()), None, "{action:?}");
    }
    assert_eq!(QueueRowMenuAction::from_menu_id("tab_close"), None);
}

#[test]
fn queue_entries_read_the_window_s_wire_shape() {
    let entries: Vec<QueueRowMenuEntry> = serde_json::from_str(
        r#"[{"kind": "item", "action": "moveEarlier", "enabled": false}, {"kind": "separator"},
            {"kind": "check", "action": "select", "enabled": true, "checked": true}]"#,
    )
    .expect("entries parse");
    assert_eq!(
        render(&queue_row_menu(&entries)),
        "\
item queue_row_move_earlier menu.queue.moveUp [command queue.moveEarlier] disabled
separator
check queue_row_select menu.queue.select [command queue.toggleSelected] checked
"
    );
}

/// The pane facts read the frontend's `pane` payload, extra fields and all.
#[test]
fn pane_facts_read_the_frontend_s_payload() {
    let pane: PaneFacts = serde_json::from_str(
        r#"{"restrictDestinationActions": true, "listingId": "l1", "canShare": true, "canTag": false}"#,
    )
    .expect("pane facts parse");
    assert_eq!(
        pane,
        PaneFacts {
            restrict_destination_actions: true,
            can_share: true,
            ..PaneFacts::default()
        }
    );
}

/// macOS fills every slot; Windows only "Open with" (from the Shell's handlers, in the page);
/// Linux none.
#[test]
fn slots_appear_where_the_os_fills_them() {
    let slots = |platform| -> Vec<Slot> {
        file_menu(&facts("a", false, EVERY_PANE_FACT), platform)
            .into_iter()
            .filter_map(|row| match row {
                ContextRow::Slot(slot) => Some(slot),
                _ => None,
            })
            .collect()
    };
    assert_eq!(slots(Platform::Linux), Vec::<Slot>::new());
    assert_eq!(slots(Platform::Windows), vec![Slot::OpenWith]);
    let mac = slots(Platform::MacOs);
    assert!(mac.contains(&Slot::OpenWith) && mac.contains(&Slot::Services));
}

/// On macOS a folder offers "Open with" (#772: Finder's own list for a folder, plus the
/// remembered apps), first, in one group with `Selection`, so a host that leaves the slot out
/// (the demo, a folder only a route serves) leaves no separator behind. File Explorer has no
/// "Open with" for a folder, so Windows offers none; Linux has no slot at all.
#[test]
fn a_folder_offers_open_with_on_macos_only() {
    let rows = file_menu(&facts("Photos", true, EVERY_PANE_FACT), Platform::MacOs);
    let rendered = render(&rows);
    assert!(
        rendered.starts_with(
            "header \"Photos · 2.1 MB\"\n\
             separator\n\
             item ctx:open_in_new_tab menu.context.openInNewTab [own]\n\
             slot OpenWith\n\
             submenu - menu.context.selection\n"
        ),
        "{rendered}"
    );
    for platform in [Platform::Windows, Platform::Linux] {
        let rows = file_menu(&facts("Photos", true, EVERY_PANE_FACT), platform);
        assert!(!rows.contains(&ContextRow::Slot(Slot::OpenWith)), "on {platform:?}");
    }
}

/// A page draws a slot as the rows its host fills it with, their ids live; unfilled, it's left out.
#[test]
fn a_page_draws_a_slot_as_its_host_fills_it() {
    use crate::page::{Row, RowLabel};
    use std::collections::HashSet;

    let rows = file_menu(&facts("a", false, EVERY_PANE_FACT), Platform::Windows);
    let mut live = HashSet::new();
    let filled = crate::page::context::page_rows_with(
        &rows,
        &ContextMenuShortcuts::default(),
        Platform::Windows,
        &mut live,
        &mut |slot, live| {
            assert_eq!(slot, Slot::OpenWith);
            live.insert("open-with:test_app".to_string());
            vec![Row::Item {
                id: "open-with:test_app".to_string(),
                label: RowLabel::Text {
                    text: "Test app".to_string(),
                },
                shortcut: None,
                aria_keyshortcuts: None,
                enabled: true,
                icon: Some("data:image/webp;base64,AA".to_string()),
            }]
        },
    );
    assert!(live.contains("open-with:test_app"));
    assert!(
        filled
            .iter()
            .any(|row| matches!(row, Row::Item { id, .. } if id == "open-with:test_app"))
    );

    let mut live = HashSet::new();
    let unfilled =
        crate::page::context::page_rows(&rows, &ContextMenuShortcuts::default(), Platform::Windows, &mut live);
    assert_eq!(unfilled.len(), filled.len() - 1);
}

// --- The header line ---
// No locale pinning, and none needed: the words arrive over IPC, already in the user's language.

fn target<'a>(count: usize, count_text: Option<&'a str>, size_text: Option<&'a str>) -> TargetFacts<'a> {
    TargetFacts {
        count,
        count_text,
        size_text,
        holds_archive: false,
    }
}

#[test]
fn one_row_reads_its_name_then_its_size() {
    assert_eq!(
        header_label("photo.jpg", target(1, None, Some("2.1 MB"))),
        "photo.jpg · 2.1 MB"
    );
    // The folder case: no size to show, so no separator dangling after the name.
    assert_eq!(header_label("photo folder", target(1, None, None)), "photo folder");
}

#[test]
fn several_rows_read_as_the_count_the_frontend_worded_then_the_total() {
    assert_eq!(
        header_label("photo.jpg", target(3, Some("3 items"), Some("3.2 MB"))),
        "3 items · 3.2 MB"
    );
    // A selection holding a folder: the frontend can't total it honestly, so it sends `None`.
    assert_eq!(header_label("photo.jpg", target(3, Some("3 items"), None)), "3 items");
    // The count's WORDING is the frontend's; the count itself, which picks the branch, is ours.
    assert_eq!(
        header_label("photo.jpg", target(12_345, Some("12,345 items"), Some("9.9 GB"))),
        "12,345 items · 9.9 GB"
    );
}

/// `count` alone decides the branch, so a frontend that over-sends can't turn a name into a tally.
#[test]
fn one_row_shows_its_name_even_when_a_count_text_arrives() {
    assert_eq!(header_label("photo.jpg", target(1, Some("1 item"), None)), "photo.jpg");
}

/// No wording for several rows still says the menu acts on more than the row under the pointer:
/// ❗ never the primary filename, which restates the ambiguity this line exists to remove.
#[test]
fn several_rows_with_no_wording_still_say_how_many() {
    assert_eq!(header_label("photo.jpg", target(3, None, Some("3.2 MB"))), "3 · 3.2 MB");
    assert_eq!(header_label("photo.jpg", target(3, None, None)), "3");
}

/// An empty string is the same answer as `None` on either half, so no separator hangs off the end.
#[test]
fn an_empty_string_leaves_no_dangling_separator() {
    assert_eq!(header_label("photo.jpg", target(1, None, Some(""))), "photo.jpg");
    assert_eq!(header_label("photo.jpg", target(3, Some(""), None)), "3");
}

/// A pathological filename can't blow the menu's width; it middle-ellipsizes, keeping the extension.
#[test]
fn a_long_filename_is_truncated_in_the_middle() {
    let long = format!("{}.jpg", "a".repeat(80));
    let label = header_label(&long, target(1, None, Some("2.1 MB")));
    assert!(label.starts_with("aaa"), "{label}");
    assert!(label.contains('\u{2026}'), "{label}");
    assert!(label.ends_with(".jpg · 2.1 MB"), "{label}");
    let name = label.strip_suffix(" · 2.1 MB").expect("the size half is appended last");
    assert_eq!(name.chars().count(), FILENAME_MAX_CHARS);
}

/// Menu labels end with the U+2026 ellipsis character, never three periods: macOS kerns `...`
/// worse, and the desktop's SF Symbol pass finds an item by its title. The words live in the
/// catalog (guarded there); this keeps watch over any literal written in the menus' own source.
#[test]
fn the_menus_write_no_three_period_ellipsis() {
    for (name, source) in [
        ("file.rs", include_str!("file.rs")),
        ("popups.rs", include_str!("popups.rs")),
    ] {
        for (number, line) in source.lines().enumerate() {
            assert!(!line.contains("...\""), "{name}:{} ends a label with `...`", number + 1);
        }
    }
}

// --- truncate_for_menu_label ---

#[test]
fn truncate_passes_a_short_name_through() {
    assert_eq!(truncate_for_menu_label("hello.txt", 50), "hello.txt");
    assert_eq!(truncate_for_menu_label("", 50), "");
    let exactly_50 = "a".repeat(50);
    assert_eq!(truncate_for_menu_label(&exactly_50, 50), exactly_50);
}

#[test]
fn truncate_keeps_the_extension_of_a_long_name() {
    let long =
        "Obviously Awesome How to Nail Product Positioning so Customers Get It, Buy It, Love It Audiobook - m4b.epub";
    let truncated = truncate_for_menu_label(long, 50);
    assert!(truncated.chars().count() <= 50);
    assert!(truncated.ends_with(".epub"), "{truncated}");
    assert!(truncated.contains('\u{2026}'), "{truncated}");
    assert!(truncated.starts_with("Obviously"), "{truncated}");
}

#[test]
fn truncate_splits_a_name_without_an_extension_around_the_ellipsis() {
    let truncated = truncate_for_menu_label(&"a".repeat(100), 50);
    assert!(truncated.chars().count() <= 50);
    let parts: Vec<&str> = truncated.split('\u{2026}').collect();
    assert_eq!(parts.len(), 2);
    assert!(!parts[0].is_empty() && !parts[1].is_empty());
}

/// It counts chars, never splitting mid-byte.
#[test]
fn truncate_counts_chars_not_bytes() {
    let name = "🎉".repeat(40) + ".txt";
    let truncated = truncate_for_menu_label(&name, 20);
    assert!(truncated.chars().count() <= 20);
    assert!(truncated.contains('\u{2026}'));
    assert!(truncated.ends_with(".txt"));
    let accented = "ÁrvíztűrőTükörfúrógép".repeat(5);
    assert!(truncate_for_menu_label(&accented, 15).chars().count() <= 15);
}

/// An extension longer than the tail's budget falls back to a plain middle ellipsis.
#[test]
fn truncate_handles_a_budget_smaller_than_the_extension() {
    let truncated = truncate_for_menu_label("stem.verylongextension", 10);
    assert!(truncated.chars().count() <= 10);
    assert!(truncated.contains('\u{2026}'));
    assert_eq!(truncate_for_menu_label("anything.txt", 1), "\u{2026}");
    assert_eq!(truncate_for_menu_label("anything.txt", 0), "");
}

/// A folder row opens in a new tab of its pane (#160), first, where a file's Open sits; a file row
/// never offers it, and the pick runs the palette's command on the cursor row.
#[test]
fn a_folder_row_opens_in_a_new_tab() {
    let folder = render(&file_menu(&facts("Photos", true, EVERY_PANE_FACT), Platform::Linux));
    assert!(
        folder.contains("separator\nitem ctx:open_in_new_tab menu.context.openInNewTab [own]\nsubmenu"),
        "{folder}"
    );
    let file = render(&file_menu(&facts("a.txt", false, EVERY_PANE_FACT), Platform::Linux));
    assert!(!file.contains("open_in_new_tab"), "{file}");
    assert_eq!(
        menu_id_to_command("open_in_new_tab"),
        Some(("nav.openInNewTab", crate::ids::CommandScope::FileScoped))
    );
}

/// "Change attributes…" sits after Rename where the pane's volume can change attributes, and is
/// absent elsewhere (a phone, an archive's insides, the search-results snapshot).
#[test]
fn change_attributes_shows_only_where_the_volume_can() {
    let can = render(&file_menu(&facts("a.txt", false, EVERY_PANE_FACT), Platform::Linux));
    assert!(
        can.contains(
            "item ctx:rename menu.file.rename [own]\nitem ctx:change_attributes menu.file.changeAttributes [own]\n"
        ),
        "{can}"
    );
    let cannot = PaneFacts {
        can_change_attributes: false,
        ..EVERY_PANE_FACT
    };
    let rendered = render(&file_menu(&facts("a.txt", false, cannot), Platform::Linux));
    assert!(!rendered.contains("change_attributes"), "{rendered}");
    assert_eq!(
        menu_id_to_command("change_attributes"),
        Some(("file.changeAttributes", crate::ids::CommandScope::FileScoped))
    );
}
