//! The viewer window's native menu bar (`build_viewer_menu`), macOS only: everywhere else the
//! viewer page draws its bar from its own state (`get_viewer_menu_bar`, `cmdr_menu::page::viewer`).
//! Every context menu is data in `cmdr_menu::context`, built by `context_rows.rs`; the main menu
//! bar is `cmdr_menu::bar`.

#![cfg(target_os = "macos")]

use cmdr_menu::context::popups::{viewer_copy_accelerator, viewer_select_all_accelerator};
use cmdr_menu::spec::Platform;
use tauri::{
    AppHandle, Runtime,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
};

use crate::intl::menu_t;

use super::HELP_MENU_ID;
use super::menu_items::APP_MENU_TITLE;
use super::{
    EDIT_MENU_ID, VIEWER_EDIT_COPY_ID, VIEWER_EDIT_CUT_ID, VIEWER_EDIT_PASTE_ID, VIEWER_GO_BACK_ID,
    VIEWER_GO_FORWARD_ID, VIEWER_NEXT_FILE_ID, VIEWER_PREVIOUS_FILE_ID, VIEWER_SELECT_ALL_ID, VIEWER_WORD_WRAP_ID,
};

/// The viewer Edit menu's Cut and Paste accelerators (Custom items here), in Tauri's syntax. Copy
/// and Select all share theirs with the viewer's text menu (`cmdr_menu::context::popups`).
const VIEWER_CUT_ACCELERATOR: &str = "Cmd+X";
const VIEWER_PASTE_ACCELERATOR: &str = "Cmd+V";

/// The viewer menu plus the item refs captured at build time.
///
/// The viewer menu is built once at startup and shared across all viewer windows. Holding the refs
/// lets `viewer_set_word_wrap` update the checkbox, and `apply_menu_item_states` grey the Edit and
/// Go items, in O(1) instead of walking the menu tree.
pub struct ViewerMenuItems<R: Runtime> {
    pub menu: Menu<R>,
    pub word_wrap: CheckMenuItem<R>,
    pub go: ViewerGoItems<R>,
    /// The Edit submenu's Cut and Paste: Custom items, forwarding the native selector themselves.
    pub edit_cut: MenuItem<R>,
    pub edit_paste: MenuItem<R>,
}

/// The Go submenu's items, greyed with where the front viewer can go (`ViewerGoEnabled`).
pub struct ViewerGoItems<R: Runtime> {
    /// Through the documents its Markdown links led to.
    pub back: MenuItem<R>,
    pub forward: MenuItem<R>,
    /// Through the files of its folder.
    pub previous_file: MenuItem<R>,
    pub next_file: MenuItem<R>,
}

/// By hand: the derive would ask `R` to be `Clone`, which a runtime isn't.
impl<R: Runtime> Clone for ViewerGoItems<R> {
    fn clone(&self) -> Self {
        Self {
            back: self.back.clone(),
            forward: self.forward.clone(),
            previous_file: self.previous_file.clone(),
            next_file: self.next_file.clone(),
        }
    }
}

/// Builds the viewer windows' menu from scratch, plus the item refs the caller stores in
/// `MenuState`: the `Word wrap` CheckMenuItem, whose checked state then flips in O(1), and the
/// Edit > Cut / Paste items, which `apply_menu_item_states` greys with the viewer's search box. It's
/// installed app-level via `app.set_menu()` on the viewer's focus-gain.
pub fn build_viewer_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<ViewerMenuItems<R>> {
    let menu = Menu::new(app)?;

    {
        // --- cmdr app menu (minimal for viewer) ---
        let viewer_app_menu = Submenu::with_items(
            app,
            APP_MENU_TITLE,
            true,
            &[
                &PredefinedMenuItem::hide(app, Some(&menu_t("menu.app.hide")))?,
                &PredefinedMenuItem::hide_others(app, Some(&menu_t("menu.app.hideOthers")))?,
                &PredefinedMenuItem::show_all(app, Some(&menu_t("menu.app.showAll")))?,
                &PredefinedMenuItem::separator(app)?,
                &PredefinedMenuItem::quit(app, Some(&menu_t("menu.app.quit")))?,
            ],
        )?;
        menu.append(&viewer_app_menu)?;
    }

    // --- File menu ---
    let file_menu = Submenu::with_items(
        app,
        menu_t("menu.bar.file"),
        true,
        &[&PredefinedMenuItem::close_window(
            app,
            Some(&menu_t("menu.viewer.close")),
        )?],
    )?;
    menu.append(&file_menu)?;

    // --- Edit menu ---
    // A deliberate mix, because the two halves act on different things:
    //
    // - Cut and Paste belong to the search box, the only editable field in the window. On macOS
    //   they're Custom items that forward the native `cut:` / `paste:` selectors down the
    //   responder chain themselves (`edit_road`'s field road), which is what lets
    //   `apply_menu_item_states` grey them out while that box doesn't have focus.
    // - Copy and Select all are Custom items routed to the focused viewer's FRONTEND
    //   (`ViewerEditAction`). Their native selectors reach the DOM, and the viewed file isn't
    //   there: `.file-content` is `user-select: none` because the viewer owns an offset-based
    //   selection model, so `selectAll:` would highlight the status bar and `copy:` would copy
    //   it. The frontend runs the same two functions ⌘A / ⌘C already run.
    //
    // ❗ Their ids are VIEWER-specific, not the main bar's `EDIT_COPY_ID` / `SELECT_ALL_ID`: the
    // two bars share `EDIT_MENU_ID` and `handle_menu_event` tells the lanes apart by item id.
    //
    // The submenu carries the same ID as the main bar's Edit menu: `cleanup_macos_menus` runs
    // against whichever bar is installed, and AppKit injects its Writing Tools / AutoFill /
    // Dictation items into this one too. Only one of the two bars is ever installed at a time, so
    // the shared ID never collides.
    //
    // Cut and Paste come up disabled, matching a fresh `MenuState`: no search box has focus yet.
    let edit_cut = MenuItem::with_id(
        app,
        VIEWER_EDIT_CUT_ID,
        menu_t("menu.edit.cut"),
        false,
        Some(VIEWER_CUT_ACCELERATOR),
    )?;
    let edit_paste = MenuItem::with_id(
        app,
        VIEWER_EDIT_PASTE_ID,
        menu_t("menu.edit.paste"),
        false,
        Some(VIEWER_PASTE_ACCELERATOR),
    )?;

    let edit_menu = Submenu::with_id_and_items(
        app,
        EDIT_MENU_ID,
        menu_t("menu.bar.edit"),
        true,
        &[
            &edit_cut,
            &MenuItem::with_id(
                app,
                VIEWER_EDIT_COPY_ID,
                menu_t("menu.edit.copy"),
                true,
                Some(viewer_copy_accelerator(Platform::current())),
            )?,
            &edit_paste,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(
                app,
                VIEWER_SELECT_ALL_ID,
                menu_t("menu.select.all"),
                true,
                Some(viewer_select_all_accelerator(Platform::current())),
            )?,
        ],
    )?;
    menu.append(&edit_menu)?;

    // --- View menu ---
    // `word_wrap` is returned so the caller (and `viewer_set_word_wrap`) can flip its checked state
    // directly without a tree walk.
    let word_wrap = CheckMenuItem::with_id(
        app,
        VIEWER_WORD_WRAP_ID,
        menu_t("menu.viewer.wordWrap"),
        true,
        false,
        None::<&str>,
    )?;
    let view_submenu = Submenu::with_items(app, menu_t("menu.bar.view"), true, &[&word_wrap])?;
    menu.append(&view_submenu)?;

    // --- Go menu ---
    // Back / Forward through the documents Markdown links led to, in the viewer in front. They
    // come up disabled (a fresh viewer has no history) and `apply_menu_item_states` follows the
    // viewer's pushes (`viewer_set_history_state`). No accelerator, like Word wrap: the viewer's
    // keydown owns ⌘[ / ⌘] through the command registry, so a rebind stays honest and one press
    // can't step twice (a registered key equivalent can reach the webview as well).
    let go_back = MenuItem::with_id(app, VIEWER_GO_BACK_ID, menu_t("menu.go.back"), false, None::<&str>)?;
    let go_forward = MenuItem::with_id(
        app,
        VIEWER_GO_FORWARD_ID,
        menu_t("menu.go.forward"),
        false,
        None::<&str>,
    )?;
    // Previous file / Next file through the folder the viewer was opened from: disabled until the
    // viewer in front says which ways it can step (`viewer_set_step_state`). No accelerators, for
    // the same reason, and N and P are bare letters the search box has to be able to type.
    let previous_file = MenuItem::with_id(
        app,
        VIEWER_PREVIOUS_FILE_ID,
        menu_t("menu.viewer.previousFile"),
        false,
        None::<&str>,
    )?;
    let next_file = MenuItem::with_id(
        app,
        VIEWER_NEXT_FILE_ID,
        menu_t("menu.viewer.nextFile"),
        false,
        None::<&str>,
    )?;
    let go_submenu = Submenu::with_items(
        app,
        menu_t("menu.bar.go"),
        true,
        &[
            &go_back,
            &go_forward,
            &PredefinedMenuItem::separator(app)?,
            &previous_file,
            &next_file,
        ],
    )?;
    menu.append(&go_submenu)?;

    {
        // --- Window menu ---
        let window_menu = Submenu::with_items(
            app,
            menu_t("menu.bar.window"),
            true,
            &[
                &PredefinedMenuItem::minimize(app, Some(&menu_t("menu.window.minimize")))?,
                &PredefinedMenuItem::maximize(app, Some(&menu_t("menu.window.zoom")))?,
            ],
        )?;
        menu.append(&window_menu)?;

        // --- Help menu ---
        // Empty, but it still needs the ID: `cleanup_macos_menus` hands it to
        // `NSApplication.setHelpMenu:` so the viewer bar gets the search field too.
        let help_menu = Submenu::with_id_and_items(app, HELP_MENU_ID, menu_t("menu.bar.help"), true, &[])?;
        menu.append(&help_menu)?;
    }

    Ok(ViewerMenuItems {
        menu,
        word_wrap,
        go: ViewerGoItems {
            back: go_back,
            forward: go_forward,
            previous_file,
            next_file,
        },
        edit_cut,
        edit_paste,
    })
}
