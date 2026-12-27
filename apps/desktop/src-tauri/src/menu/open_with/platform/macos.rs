//! macOS: "Open with" is a native submenu (muda): the remembered "Send to" apps first, then
//! LaunchServices' candidates (minus any already above), then "Other…", an `NSOpenPanel` pick of
//! an app, and last the rule submenu. The OS default reads "{app} (default)" in whichever group
//! it's in, its words around the name dimmed by `context_menu_icons.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use tauri::menu::{CheckMenuItem, IsMenuItem, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Runtime};

use super::super::{OPEN_WITH_ID_PREFIX, OPEN_WITH_OTHER_ID, OPEN_WITH_SUBMENU_ID};
use crate::file_system::open_rules::platform::always::{
    self, ALWAYS_CURRENT_ID, ALWAYS_ID_PREFIX, ALWAYS_OTHER_ID, ALWAYS_STOP_ID, ALWAYS_SUBMENU_ID, AlwaysOpenOffer,
    AlwaysRow, ListedApp,
};
use crate::file_system::open_with::{AppCandidate, OpenWithLaunchError, OpenWithMenu};
use crate::file_system::tool_wiring::app_picker::platform::{OpenPanelFor, pick_app_via_open_panel};
use crate::intl::{menu_t, menu_t_with};
use crate::menu::MenuContext;
use crate::menu::context_menu_slots::Placeheld;

/// Menu item ID prefix for the remembered "Send to" apps, followed by the app's index in
/// `ClickTargets::send_to_apps`. Outside the `open-with:` family on purpose: an app with no
/// bundle id can be remembered, so the index, not an id, names it.
pub(crate) const OPEN_WITH_SEND_TO_ID_PREFIX: &str = "open-with-send-to:";

/// What a click in "Open with" resolves its app through, from the submenu as built or filled.
#[derive(Clone, Debug, Default)]
pub(crate) struct OpenWithPicks {
    /// `bundle_id → app_path` for every candidate (the rule submenu offers them all).
    pub listed: HashMap<String, PathBuf>,
    /// The "Send to" items' apps, by index.
    pub send_to: Vec<PathBuf>,
    /// Whether a row is a folder (`OpenWithMenu::rows_hold_a_folder`).
    pub rows_hold_a_folder: bool,
}

impl OpenWithPicks {
    /// Stores these for the clicks to come, replacing the last menu's.
    pub(crate) fn store_in(self, context: &mut MenuContext) {
        context.open_with_apps = self.listed;
        context.macos.send_to_apps = self.send_to;
        context.macos.rows_hold_a_folder = self.rows_hold_a_folder;
    }
}

/// An app to open the files in: macOS has no open-with dialog of its own, so "Other…" picks one
/// in a panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenWithTarget {
    app_path: PathBuf,
}

impl OpenWithTarget {
    pub(crate) fn app(app_path: PathBuf) -> Self {
        Self { app_path }
    }

    pub(crate) fn app_path(&self) -> Option<&Path> {
        Some(&self.app_path)
    }

    pub(crate) fn app_name(&self) -> Option<String> {
        Some(crate::file_system::open_with::app_display_name(&self.app_path))
    }

    pub(crate) fn launch(&self, paths: &[PathBuf]) -> Result<(), OpenWithLaunchError> {
        crate::file_system::open_with::open_paths_with(paths, &self.app_path)
    }
}

/// "Other…" on macOS: an `NSOpenPanel` pick, `None` when cancelled, its message saying "items"
/// when a row is a folder. Runs on the main thread, where muda delivers the click.
pub(crate) fn other_target(app: &AppHandle<tauri::Wry>) -> Option<OpenWithTarget> {
    use crate::ignore_poison::IgnorePoison;
    use tauri::Manager as _;

    let rows_hold_a_folder = app
        .state::<crate::menu::MenuState<tauri::Wry>>()
        .context
        .lock_ignore_poison()
        .macos
        .rows_hold_a_folder;
    other_target_for(rows_hold_a_folder)
}

/// [`other_target`] for a menu that knows its own rows: the pane's "Open with" menu.
pub(crate) fn other_target_for(rows_hold_a_folder: bool) -> Option<OpenWithTarget> {
    let purpose = if rows_hold_a_folder {
        OpenPanelFor::Items
    } else {
        OpenPanelFor::Files
    };
    pick_app_via_open_panel(purpose).map(OpenWithTarget::app)
}

/// Builds the "Open with" submenu and returns it alongside what its clicks resolve through,
/// which the caller stores in `MenuState` ([`OpenWithPicks::store_in`]). The rule submenu comes
/// with `menu.always`, when the selection shares one extension.
pub(crate) fn build_open_with_submenu<R: Runtime>(
    app: &AppHandle<R>,
    menu: &OpenWithMenu,
) -> tauri::Result<(Submenu<R>, OpenWithPicks)> {
    let submenu = Submenu::with_id(app, OPEN_WITH_SUBMENU_ID, menu_t("menu.context.openWith"), true)?;
    // No apps at all (an empty intersection, nothing remembered) still gets "Other…", like
    // Finder, so the user can pick an app by hand.
    let (rows, picks) = app_rows(app, menu)?;
    for row in &rows {
        submenu.append(row.item())?;
    }
    if !rows.is_empty() {
        submenu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    submenu.append(&other_item(app)?)?;
    append_always_submenu(app, &submenu, menu.always.as_ref(), &menu.choices.candidates)?;
    Ok((submenu, picks))
}

/// The "Open with" submenu for a menu that went up before LaunchServices answered: a
/// disabled "Finding apps…" line, a separator, and "Other…", which works without the list.
pub(crate) fn build_pending_open_with_submenu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Placeheld<R>> {
    let submenu = Submenu::with_id(app, OPEN_WITH_SUBMENU_ID, menu_t("menu.context.openWith"), true)?;
    let placeholder = MenuItem::new(app, menu_t("menu.context.openWithLoading"), false, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    submenu.append(&placeholder)?;
    submenu.append(&separator)?;
    submenu.append(&other_item(app)?)?;
    Ok(Placeheld {
        submenu,
        placeholder,
        separator,
    })
}

/// Swaps the late app list into a pending submenu, which may be open on screen, leaving the
/// shape [`build_open_with_submenu`] would have built. Answers what its clicks resolve through,
/// for `MenuState`.
///
/// ❗ Runs while the menu tracks, so it touches only the submenu and its items, never the
/// context menu itself: muda holds that one borrowed for the whole popup.
pub(crate) fn fill_open_with_submenu<R: Runtime>(
    app: &AppHandle<R>,
    pending: &Placeheld<R>,
    menu: &OpenWithMenu,
) -> tauri::Result<OpenWithPicks> {
    let (rows, picks) = app_rows(app, menu)?;
    pending.submenu.remove(&pending.placeholder)?;
    if rows.is_empty() {
        pending.submenu.remove(&pending.separator)?;
    }
    for (position, row) in rows.iter().enumerate() {
        pending.submenu.insert(row.item(), position)?;
    }
    // Appended below "Other…", so nothing the pointer may be over moves.
    append_always_submenu(app, &pending.submenu, menu.always.as_ref(), &menu.choices.candidates)?;
    Ok(picks)
}

/// A separator and the "Cmdr rule for .ext files" submenu at the end of `submenu`, when `always`
/// says the selection has one extension. The rows are `open_rules::platform::always::rows`: the same
/// candidates (the rule's app checked), "Other…", and "Stop" when a rule has the extension. A
/// click's app resolves through the same `bundle_id → app_path` map as the plain list. No app
/// icons: a check mark takes the image's place.
fn append_always_submenu<R: Runtime>(
    app: &AppHandle<R>,
    submenu: &Submenu<R>,
    always: Option<&AlwaysOpenOffer>,
    candidates: &[AppCandidate],
) -> tauri::Result<()> {
    let Some(offer) = always else {
        return Ok(());
    };
    let ext = offer.extension.as_str();
    let always_submenu = Submenu::with_id(
        app,
        ALWAYS_SUBMENU_ID,
        menu_t_with("menu.context.openWithAlways", &[("ext", ext)]),
        true,
    )?;
    let listed: Vec<ListedApp<'_>> = candidates
        .iter()
        .map(|candidate| ListedApp {
            bundle_id: &candidate.bundle_id,
            name: &candidate.display_name,
            app_path: &candidate.app_path,
        })
        .collect();
    for row in always::rows(offer, &listed) {
        match row {
            AlwaysRow::App {
                bundle_id,
                name,
                checked,
            } => {
                let id = format!("{ALWAYS_ID_PREFIX}{bundle_id}");
                always_submenu.append(&CheckMenuItem::with_id(app, id, name, true, checked, None::<&str>)?)?;
            }
            AlwaysRow::Current { name } => always_submenu.append(&CheckMenuItem::with_id(
                app,
                ALWAYS_CURRENT_ID,
                name,
                true,
                true,
                None::<&str>,
            )?)?,
            AlwaysRow::Separator => always_submenu.append(&PredefinedMenuItem::separator(app)?)?,
            AlwaysRow::Other => always_submenu.append(&MenuItem::with_id(
                app,
                ALWAYS_OTHER_ID,
                menu_t("menu.context.openWithAlwaysOther"),
                true,
                None::<&str>,
            )?)?,
            AlwaysRow::Stop => always_submenu.append(&MenuItem::with_id(
                app,
                ALWAYS_STOP_ID,
                menu_t("menu.context.openWithAlwaysStop"),
                true,
                None::<&str>,
            )?)?,
        }
    }
    submenu.append(&PredefinedMenuItem::separator(app)?)?;
    submenu.append(&always_submenu)?;
    Ok(())
}

/// One row of the submenu's app part: an app, or the separator between "Send to" and the
/// candidates.
enum AppRow<R: Runtime> {
    App(MenuItem<R>),
    Separator(PredefinedMenuItem<R>),
}

impl<R: Runtime> AppRow<R> {
    fn item(&self) -> &dyn IsMenuItem<R> {
        match self {
            Self::App(item) => item,
            Self::Separator(separator) => separator,
        }
    }
}

/// The submenu's app rows, and what a click resolves its app through.
type AppRows<R> = (Vec<AppRow<R>>, OpenWithPicks);

/// The app rows in order: the "Send to" apps, a separator, then the candidates not already
/// above. The OS default is marked wherever it is.
fn app_rows<R: Runtime>(app: &AppHandle<R>, menu: &OpenWithMenu) -> tauri::Result<AppRows<R>> {
    let mut rows = Vec::new();
    for (index, remembered) in menu.send_to.iter().enumerate() {
        let id = format!("{OPEN_WITH_SEND_TO_ID_PREFIX}{index}");
        rows.push(AppRow::App(app_item(app, &id, remembered)?));
    }
    let listed = menu.listed();
    if !rows.is_empty() && !listed.is_empty() {
        rows.push(AppRow::Separator(PredefinedMenuItem::separator(app)?));
    }
    for candidate in listed {
        let id = format!("{OPEN_WITH_ID_PREFIX}{}", candidate.bundle_id);
        rows.push(AppRow::App(app_item(app, &id, candidate)?));
    }
    let picks = OpenWithPicks {
        listed: menu
            .choices
            .candidates
            .iter()
            .map(|candidate| (candidate.bundle_id.clone(), candidate.app_path.clone()))
            .collect(),
        send_to: menu
            .send_to
            .iter()
            .map(|remembered| remembered.app_path.clone())
            .collect(),
        rows_hold_a_folder: menu.rows_hold_a_folder,
    };
    Ok((rows, picks))
}

/// One app's item, "(default)" after the OS default's name.
fn app_item<R: Runtime>(app: &AppHandle<R>, id: &str, candidate: &AppCandidate) -> tauri::Result<MenuItem<R>> {
    let label = if candidate.is_default {
        default_label(&candidate.display_name)
            .into_iter()
            .map(|part| part.text)
            .collect()
    } else {
        candidate.display_name.clone()
    };
    MenuItem::with_id(app, id, &label, true, None::<&str>)
}

/// One stretch of the OS default's label: the app's name, or the words around it that say it's
/// the default, which draw dimmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LabelPart {
    pub text: String,
    pub dim: bool,
}

/// The OS default's label for `app` in the active language, in parts.
pub(crate) fn default_label(app: &str) -> Vec<LabelPart> {
    default_label_parts(&menu_t("menu.context.openWithDefault"), app)
}

/// `template` with each `{app}` as an undimmed part holding `app`, and the words between them
/// dimmed. The parts join into exactly what `menu_t_with` would make of it. A template with no
/// `{app}` (a translation that dropped it) comes back whole and undimmed.
fn default_label_parts(template: &str, app: &str) -> Vec<LabelPart> {
    const TOKEN: &str = "{app}";
    if !template.contains(TOKEN) {
        return vec![LabelPart {
            text: template.to_string(),
            dim: false,
        }];
    }
    let mut parts = Vec::new();
    for (index, words) in template.split(TOKEN).enumerate() {
        if index > 0 && !app.is_empty() {
            parts.push(LabelPart {
                text: app.to_string(),
                dim: false,
            });
        }
        if !words.is_empty() {
            parts.push(LabelPart {
                text: words.to_string(),
                dim: true,
            });
        }
    }
    parts
}

fn other_item<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<MenuItem<R>> {
    MenuItem::with_id(
        app,
        OPEN_WITH_OTHER_ID,
        menu_t("menu.context.openWithOther"),
        true,
        None::<&str>,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(text: &str, dim: bool) -> LabelPart {
        LabelPart {
            text: text.to_string(),
            dim,
        }
    }

    #[test]
    fn the_words_around_the_app_name_dim_and_the_name_does_not() {
        assert_eq!(
            default_label_parts("{app} (default)", "Preview"),
            vec![part("Preview", false), part(" (default)", true)]
        );
    }

    /// A language may put its words before the name, or on both sides.
    #[test]
    fn words_on_either_side_of_the_name_dim() {
        assert_eq!(
            default_label_parts("Standard: {app} ✓", "Vorschau"),
            vec![part("Standard: ", true), part("Vorschau", false), part(" ✓", true)]
        );
    }

    /// A translation that dropped `{app}` is a bug, but its label still shows as it's written,
    /// undimmed, rather than as one gray line.
    #[test]
    fn a_template_without_the_name_shows_plain() {
        assert_eq!(default_label_parts("Default", "Preview"), vec![part("Default", false)]);
    }

    /// The parts always join into exactly the label `menu_t_with` makes (a plain `{app}`
    /// replace), which is the title the icon pass matches the item by.
    #[test]
    fn the_parts_join_into_the_plain_label() {
        for template in ["{app} (default)", "{app}（默认）", "Default", "{app} and {app}"] {
            let joined: String = default_label_parts(template, "Preview")
                .into_iter()
                .map(|part| part.text)
                .collect();
            assert_eq!(joined, template.replace("{app}", "Preview"));
        }
    }
}
