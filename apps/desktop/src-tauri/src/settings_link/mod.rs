//! `cmdr://settings/…` links: a link in a support reply, the docs, or the release notes opens
//! Settings at one setting.
//!
//! [`open_settings_link`] is the one door on every OS. It takes the link's raw text, and each OS
//! only has to carry that text here: macOS through `RunEvent::Opened` (`reveal::on_urls_opened`),
//! Windows and Linux as an argument of the launch their handler starts (`shell_open`).
//!
//! ❗ Any web page can fire one, so a link can only SHOW Settings (`CLAUDE.md`).

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Wry};
use tauri_specta::Event;

use crate::ignore_poison::IgnorePoison;

pub(crate) mod parse;

const LOG_TARGET: &str = "settings_link";

/// `open-settings-link`: show Settings for a link from outside Cmdr. Emitted to the main window,
/// which owns the settings registry and so resolves the ID
/// (`apps/desktop/src/lib/settings/settings-link.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenSettingsLink {
    /// The setting the link names, checked for shape only: it can be one this build doesn't
    /// know. `None` for a link to Settings itself.
    pub setting_id: Option<String>,
}

/// The one park, and process-global on purpose: macOS delivers a cold launch's link BEFORE
/// `setup`, when no `app.manage`d state exists (`reveal/DETAILS.md` § "How a cold-launch reveal
/// arrives").
static PARK: LinkPark = LinkPark::new();

/// Holds a link while no main window can act on it.
struct LinkPark(Mutex<Parked>);

struct Parked {
    /// The main window whose frontend listens, by `background::windows_sent_away` when it drained:
    /// `None` until the first drain, and stale once a background close sent that window away.
    listening: Option<u32>,
    /// One slot, newest wins: there's one Settings window, and it can show one setting.
    link: Option<OpenSettingsLink>,
}

impl LinkPark {
    const fn new() -> Self {
        Self(Mutex::new(Parked {
            listening: None,
            link: None,
        }))
    }

    /// Hands `link` back when the frontend of the `current` window can take it now, else parks it.
    fn accept(&self, link: OpenSettingsLink, current: u32) -> Option<OpenSettingsLink> {
        let mut parked = self.0.lock_ignore_poison();
        if parked.listening == Some(current) {
            return Some(link);
        }
        parked.link = Some(link);
        None
    }

    /// The `current` window's frontend listens from here on; takes what waited for it.
    fn drain(&self, current: u32) -> Option<OpenSettingsLink> {
        let mut parked = self.0.lock_ignore_poison();
        parked.listening = Some(current);
        parked.link.take()
    }
}

/// Opens Settings for a `cmdr://` link, given its raw text, or refuses it with a log line.
///
/// Safe at any moment, a cold launch included: with no frontend to act on it yet, the link parks
/// until the main window drains it, and the window isn't raised early (startup shows it when it's
/// ready). With the window sent away in the background, this rebuilds it. Doesn't block.
pub(crate) fn open_settings_link(app: &AppHandle<Wry>, raw: &str) {
    let link = match parse::parse_settings_link(raw) {
        Ok(link) => link,
        Err(refusal) => {
            log::warn!(target: LOG_TARGET, "Refused a settings link: {refusal:?}");
            return;
        }
    };
    let ready = PARK.accept(link, crate::background::windows_sent_away());
    if (ready.is_some() || crate::main_window_visibility::is_windowless())
        && let Err(err) = crate::background::open_main_window(app)
    {
        log::warn!(target: LOG_TARGET, "Couldn't open the main window for a settings link: {err}");
    }
    if let Some(link) = ready {
        show(app, link);
    }
}

/// The main window listens now: show the link that waited for it, and later ones as they arrive.
/// Called once per main-window lifetime, after `onOpenSettingsLink` is subscribed.
#[tauri::command]
#[specta::specta]
pub async fn drain_pending_settings_link(app: AppHandle) {
    if let Some(link) = PARK.drain(crate::background::windows_sent_away()) {
        show(&app, link);
    }
}

fn show(app: &AppHandle<Wry>, link: OpenSettingsLink) {
    log::info!(
        target: LOG_TARGET,
        "Opening Settings for a link ({})",
        if link.setting_id.is_some() { "one setting" } else { "no setting named" }
    );
    if let Err(err) = link.emit_to(app, "main") {
        log::warn!(target: LOG_TARGET, "Couldn't hand a settings link to the main window: {err}");
    }
}

#[cfg(test)]
mod claim_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn link(id: &str) -> OpenSettingsLink {
        OpenSettingsLink {
            setting_id: Some(id.to_string()),
        }
    }

    #[test]
    fn a_link_waits_for_the_frontend_and_goes_out_once() {
        let park = LinkPark::new();
        assert_eq!(park.accept(link("a.b"), 0), None);
        assert_eq!(park.drain(0), Some(link("a.b")));
        assert_eq!(park.drain(0), None);
    }

    #[test]
    fn the_newest_waiting_link_wins() {
        let park = LinkPark::new();
        park.accept(link("a.b"), 0);
        park.accept(link("c.d"), 0);
        assert_eq!(park.drain(0), Some(link("c.d")));
    }

    #[test]
    fn a_live_frontend_gets_a_link_straight_away() {
        let park = LinkPark::new();
        assert_eq!(park.drain(0), None);
        assert_eq!(park.accept(link("a.b"), 0), Some(link("a.b")));
        assert_eq!(park.drain(0), None, "a delivered link isn't kept too");
    }

    #[test]
    fn a_window_sent_away_makes_links_wait_for_the_rebuilt_one() {
        let park = LinkPark::new();
        park.drain(0);
        assert_eq!(park.accept(link("a.b"), 1), None);
        assert_eq!(park.drain(1), Some(link("a.b")));
    }
}
