//! The menu bar item (a tray icon on Windows and Linux) background mode puts up: that Cmdr is
//! running, what it's doing, and the ways back in and out. Approved rows (#1991), top to bottom:
//!
//! 1. The license line, greyed: the title bar's own string (`Cmdr – Personal use only`, or
//!    plain `Cmdr` when licensed). It's the tooltip too.
//! 2. Up to three transfers (`rows.rs`), then `{count} more…`; `No transfers running` when idle.
//!    A click opens Cmdr on the operation queue.
//! 3. (#1994 adds the agent rows here, between the transfers and Open Cmdr, and a dot on the icon
//!    while something waits for a person.)
//! 4. Open Cmdr, Search files…, Settings…
//! 5. Quit Cmdr, through the quit gate. With work the gate asks about, it opens the window first,
//!    so the question has somewhere to show.
//!
//! Fed like `shell_progress`: `host_wiring::operations` hands every snapshot and tick to `note_*`, which
//! fold into `rows::Transfers`, and a worker thread redraws at most every [`MIN_UPDATE_GAP`],
//! woken only when the rows changed. No polling. With no item up (the mode off and a window open), the
//! fold is all a tick costs.
//!
//! macOS shows the menu on any click. Windows follows the tray's own convention: a left click
//! opens the window, a right click the menu. Linux's indicator shows the menu on a click and
//! reports no click events (Tauri's `tray-icon` on libayatana-appindicator).

use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use cmdr_operations::{OperationSnapshot, WriteProgressEvent};
use tauri::menu::{IsMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime, Wry};

use super::rows::{TransferRows, Transfers, transfer_label};
use super::{LOG_TARGET, WhenReady};
use crate::ignore_poison::IgnorePoison;
use crate::intl::{menu_t, menu_t_with};

/// The tray icon's id, and the prefix every one of its menu ids carries.
pub(crate) const TRAY_ID: &str = "cmdr-background";
/// Every menu id here starts with this, so the app-wide menu handler can tell them apart.
pub(crate) const ID_PREFIX: &str = "cmdr-background.";

const ID_LICENSE: &str = "cmdr-background.license";
/// A transfer row's id prefix; each row adds its position.
const ID_TRANSFER: &str = "cmdr-background.transfer.";
const ID_MORE: &str = "cmdr-background.more";
const ID_NO_TRANSFERS: &str = "cmdr-background.noTransfers";
const ID_OPEN: &str = "cmdr-background.open";
const ID_SEARCH: &str = "cmdr-background.search";
const ID_SETTINGS: &str = "cmdr-background.settings";
const ID_QUIT: &str = "cmdr-background.quit";

/// The shortest gap between two redraws: a row's percent moves at most about once a second
/// anyway, and many operations starting together shouldn't rebuild the menu for each.
const MIN_UPDATE_GAP: Duration = Duration::from_millis(1_000);

/// What a row click asks the main window to run, as registry command ids.
///
/// ⚠️ A place Rust names frontend command ids, like `dock/menu/rows.rs`'s `command_id`.
/// `rust-command-id-drift.test.ts` scans this function's `Some("…")` literals.
fn command_id(menu_id: &str) -> Option<&'static str> {
    match menu_id {
        ID_SEARCH => Some("search.open"),
        ID_SETTINGS => Some("app.settings"),
        id if id == ID_MORE || id.starts_with(ID_TRANSFER) => Some("queue.show"),
        _ => None,
    }
}

/// The fold, the drawn menu, and the worker's wake-up line, in Tauri's managed state.
struct TrayHub {
    state: Mutex<HubState>,
    wake: Sender<()>,
}

struct HubState {
    transfers: Transfers,
    /// The rows as of the last fact, so a tick that changes nothing visible wakes nobody.
    rows: TransferRows,
}

/// The drawn menu's live items, so a redraw that keeps the menu's shape only retitles them: an
/// open menu updates in place, where a rebuilt one would only show on the next click.
#[derive(Default)]
struct Drawn {
    shape: Option<(usize, bool)>,
    license: Option<MenuItem<Wry>>,
    transfers: Vec<MenuItem<Wry>>,
    more: Option<MenuItem<Wry>>,
}

static DRAWN: Mutex<Option<Drawn>> = Mutex::new(None);

/// Manages the hub and starts its worker. Runs in `setup()` before `host_wiring::operations::install`,
/// so no fact arrives before it, whether or not the mode is on.
pub(crate) fn install(app: &AppHandle<Wry>) {
    let woken = connect(app);
    let worker_app = app.clone();
    if let Err(e) = thread::Builder::new()
        .name("background-tray".into())
        .spawn(move || run_worker(&worker_app, &woken))
    {
        log::warn!(target: LOG_TARGET, "couldn't start the menu bar item's worker, so its transfer rows won't move: {e}");
    }
}

/// Manages the hub, has it hear every license change, and answers its worker's end: one message per
/// wake-up.
fn connect<R: Runtime>(app: &AppHandle<R>) -> Receiver<()> {
    let (wake, woken) = mpsc::channel();
    app.manage(TrayHub {
        state: Mutex::new(HubState {
            transfers: Transfers::default(),
            rows: TransferRows::default(),
        }),
        wake,
    });
    // The first row and the tooltip name the license. Before anything in `setup` can change it.
    let listening_app = app.clone();
    crate::licensing::on_status_changed(move || refresh(&listening_app));
    woken
}

/// An `operations-changed` snapshot.
pub(crate) fn note_operations(app: &AppHandle<Wry>, operations: &[OperationSnapshot]) {
    update(app, |transfers| transfers.note_operations(operations));
}

/// A `write-progress` tick.
pub(crate) fn note_progress(app: &AppHandle<Wry>, event: &WriteProgressEvent) {
    update(app, |transfers| transfers.note_progress(event));
}

fn update(app: &AppHandle<Wry>, apply: impl FnOnce(&mut Transfers)) {
    let Some(hub) = app.try_state::<TrayHub>() else {
        return;
    };
    let changed = {
        let mut state = hub.state.lock_ignore_poison();
        apply(&mut state.transfers);
        let rows = state.transfers.rows();
        let changed = rows != state.rows;
        state.rows = rows;
        changed
    };
    if changed {
        // A send fails only once the worker is gone, and then there's no one to tell.
        let _ = hub.wake.send(());
    }
}

/// Redraws on demand (the license changed, the window came or went).
pub(crate) fn refresh<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(test)]
    crate::test_support::note_effect("menu bar item refreshed");
    if let Some(hub) = app.try_state::<TrayHub>() {
        let _ = hub.wake.send(());
    }
}

fn run_worker(app: &AppHandle<Wry>, woken: &Receiver<()>) {
    let mut last_update: Option<Instant> = None;
    while woken.recv().is_ok() {
        if let Some(at) = last_update {
            let wait = MIN_UPDATE_GAP.saturating_sub(at.elapsed());
            if !wait.is_zero() {
                thread::sleep(wait);
            }
        }
        // Every wake-up that landed meanwhile is answered by this one redraw.
        while woken.try_recv().is_ok() {}
        if app.tray_by_id(TRAY_ID).is_some() {
            draw(app);
            last_update = Some(Instant::now());
        }
    }
}

/// Puts the item up or takes it down (`super::shows_item` decides).
pub(crate) fn follow(app: &AppHandle<Wry>, shown: bool) {
    let present = app.tray_by_id(TRAY_ID).is_some();
    if shown && !present {
        if !super::platform::tray_available() {
            return; // It said so itself, once.
        }
        if let Err(e) = put_up(app) {
            log::warn!(target: LOG_TARGET, "couldn't put the menu bar item up: {e}");
        }
    } else if !shown && present {
        let _ = app.remove_tray_by_id(TRAY_ID);
        *DRAWN.lock_ignore_poison() = None;
        log::info!(target: LOG_TARGET, "the menu bar item is down");
    }
}

fn put_up(app: &AppHandle<Wry>) -> tauri::Result<()> {
    let menu = Menu::new(app)?;
    let tooltip = license_line(app);
    let style = super::platform::tray_style();
    let builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(&tooltip)
        .menu(&menu)
        .show_menu_on_left_click(style.menu_on_left_click)
        .on_menu_event(|app, event| on_menu_click(app, event.id().as_ref()))
        .on_tray_icon_event(move |tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && style.left_click_opens_window
            {
                super::when_frontend_ready(tray.app_handle(), WhenReady::Show);
            }
        });
    let builder = if style.template_icon {
        builder.icon_templated(tauri::include_image!("icons/tray/menu-bar.png"))
    } else if let Some(icon) = app.default_window_icon() {
        builder.icon(icon.clone())
    } else {
        builder
    };
    builder.build(app)?;
    *DRAWN.lock_ignore_poison() = Some(Drawn::default());
    draw(app);
    log::info!(target: LOG_TARGET, "the menu bar item is up");
    Ok(())
}

/// The title bar's own string, which is also the item's first row and its tooltip.
fn license_line(app: &AppHandle<Wry>) -> String {
    crate::licensing::get_window_title(&crate::licensing::get_app_status(app))
}

/// Brings the menu in line with the rows and the license: retitles the live items when the
/// shape holds, rebuilds the menu when it doesn't.
fn draw(app: &AppHandle<Wry>) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let rows = app
        .try_state::<TrayHub>()
        .map(|hub| hub.state.lock_ignore_poison().rows.clone())
        .unwrap_or_default();
    let license = license_line(app);
    let labels: Vec<String> = rows
        .shown
        .iter()
        .map(|row| transfer_label(row, &|key, args| menu_t_with(key, args)))
        .collect();
    let more = (rows.more > 0).then(|| menu_t_with("menu.tray.moreTransfers", &[("count", &rows.more.to_string())]));
    let shape = (labels.len(), more.is_some());

    let mut drawn_slot = DRAWN.lock_ignore_poison();
    let Some(drawn) = drawn_slot.as_mut() else {
        return;
    };
    if drawn.shape == Some(shape) {
        if let Some(item) = &drawn.license {
            let _ = item.set_text(&license);
        }
        for (item, label) in drawn.transfers.iter().zip(&labels) {
            let _ = item.set_text(label);
        }
        if let (Some(item), Some(label)) = (&drawn.more, &more) {
            let _ = item.set_text(label);
        }
    } else {
        match build_menu(app, &license, &labels, more.as_deref()) {
            Ok((menu, fresh)) => {
                if let Err(e) = tray.set_menu(Some(menu)) {
                    log::warn!(target: LOG_TARGET, "couldn't redraw the menu bar item's menu: {e}");
                    return;
                }
                *drawn = Drawn {
                    shape: Some(shape),
                    ..fresh
                };
            }
            Err(e) => {
                log::warn!(target: LOG_TARGET, "couldn't build the menu bar item's menu: {e}");
                return;
            }
        }
    }
    let _ = tray.set_tooltip(Some(&license));
}

fn build_menu(
    app: &AppHandle<Wry>,
    license: &str,
    transfers: &[String],
    more: Option<&str>,
) -> tauri::Result<(Menu<Wry>, Drawn)> {
    let mut drawn = Drawn::default();
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();

    let license_item = MenuItem::with_id(app, ID_LICENSE, license, false, None::<&str>)?;
    drawn.license = Some(license_item.clone());
    items.push(Box::new(license_item));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));

    if transfers.is_empty() {
        items.push(Box::new(MenuItem::with_id(
            app,
            ID_NO_TRANSFERS,
            menu_t("menu.tray.noTransfers"),
            false,
            None::<&str>,
        )?));
    }
    for (position, label) in transfers.iter().enumerate() {
        let item = MenuItem::with_id(app, format!("{ID_TRANSFER}{position}"), label, true, None::<&str>)?;
        drawn.transfers.push(item.clone());
        items.push(Box::new(item));
    }
    if let Some(label) = more {
        let item = MenuItem::with_id(app, ID_MORE, label, true, None::<&str>)?;
        drawn.more = Some(item.clone());
        items.push(Box::new(item));
    }

    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.push(Box::new(MenuItem::with_id(
        app,
        ID_OPEN,
        menu_t("menu.dock.openCmdr"),
        true,
        None::<&str>,
    )?));
    items.push(Box::new(MenuItem::with_id(
        app,
        ID_SEARCH,
        menu_t("menu.dock.searchFiles"),
        true,
        None::<&str>,
    )?));
    items.push(Box::new(MenuItem::with_id(
        app,
        ID_SETTINGS,
        menu_t("menu.app.settings"),
        true,
        None::<&str>,
    )?));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    // Where Quit has a key, it shows beside the row as a reminder of the app's own shortcut; the
    // item's menu only takes the key while it's open.
    items.push(Box::new(MenuItem::with_id(
        app,
        ID_QUIT,
        menu_t("menu.tray.quit"),
        true,
        cmdr_menu::bar::TRAY_QUIT_ACCELERATOR.current(),
    )?));

    let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|item| item.as_ref()).collect();
    let menu = Menu::with_items(app, &refs)?;
    Ok((menu, drawn))
}

fn on_menu_click(app: &AppHandle<Wry>, id: &str) {
    match id {
        ID_OPEN => super::when_frontend_ready(app, WhenReady::Show),
        ID_QUIT => quit(app),
        other => match command_id(other) {
            Some(command) => super::when_frontend_ready(app, WhenReady::Command(command)),
            None => log::debug!(target: LOG_TARGET, "a menu bar item row with no action: {other}"),
        },
    }
}

/// Quit through the gate. With no window and work the gate would ask about, open the window
/// first and ask once it can show the question: a held quit with nowhere to ask would quit by
/// itself 15 s later, unasked.
fn quit(app: &AppHandle<Wry>) {
    if crate::main_window_visibility::is_windowless() && crate::quit::would_hold(app) {
        super::when_frontend_ready(app, WhenReady::Quit);
    } else {
        super::quit_through_gate(app);
    }
}

#[cfg(test)]
#[path = "tray_license_test.rs"]
mod license_tests;
