//! What the app asks of the open rules: the rule's app for a file and a role (Enter, "View in
//! app", F4, the "Opening in …" toast),
//! the views Settings shows, a change (Settings and the "Cmdr rule for .ext files" menu), and the
//! editor's app chooser. Portable: each OS's answers come from `platform/`.

use std::path::PathBuf;
use std::time::Duration;

use crate::file_system::from_app::from_app;

use super::rules::extension_key;
use super::store::RuleStore;
use super::{
    OPEN_RULES, OpenRule, OpenRuleAppChoice, OpenRuleRefusal, OpenRuleView, RuleApp, RuleAppPlace, RuleOpen, RuleRole,
    platform,
};

const LOG_TARGET: &str = "open_rules";

/// How long Settings waits for the rules' apps to be found and their icons read. Each is a
/// LaunchServices lookup and a local `.icns` read; only an app saved on a stalled mount takes
/// longer, and then the list comes back with no app found rather than not at all.
const VIEWS_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the editor's app chooser waits for LaunchServices' handlers and their icons. Past it
/// the chooser offers only "Choose an app…".
const CHOICES_TIMEOUT: Duration = Duration::from_secs(5);

/// What the rules say about the file at `path_text` (the path as the open was handed it) for
/// `role`, by its extension key. A rule with no app for the role is no rule. Blocking: the first
/// call reads the rules file, and a match is looked up ([`platform::find_app`]).
pub fn rule_open_for(path_text: &str, role: RuleRole) -> RuleOpen {
    // Where rules aren't offered, a rules file (copied from a Mac, say) must never stop an open:
    // no app could be found for it, and every file of that type would refuse to open.
    if !(from_app().offers_open_rules)() {
        return RuleOpen::NoRule;
    }
    rule_open_in(&OPEN_RULES, path_text, role, platform::find_app)
}

/// [`rule_open_for`] from an explicit store and app lookup, which tests hand their own.
pub(super) fn rule_open_in(
    store: &RuleStore,
    path_text: &str,
    role: RuleRole,
    find_app: impl Fn(&RuleApp) -> Option<PathBuf>,
) -> RuleOpen {
    let Some(extension) = extension_key(path_text) else {
        return RuleOpen::NoRule;
    };
    let Some(app) = store.app_for_extension(&extension, role) else {
        return RuleOpen::NoRule;
    };
    match find_app(&app) {
        Some(app_path) => RuleOpen::App(app_path),
        None => RuleOpen::Missing {
            extension,
            app_name: app.display_name,
        },
    }
}

/// The saved name of the Open app a rule names for `filename`'s extension, or `None` with none (or
/// where rules aren't offered). For the archive right-click's "Open in {app}", which follows the
/// rules. Looks nothing up, so a rule whose app is gone still answers its name: the open then
/// refuses with the missing-app toast, which says so. The first call reads the rules file.
pub fn rule_app_name_for(filename: &str) -> Option<String> {
    if !(from_app().offers_open_rules)() {
        return None;
    }
    open_app_name_in(&OPEN_RULES, filename)
}

/// [`rule_app_name_for`] from an explicit store, which tests hand their own.
pub(super) fn open_app_name_in(store: &RuleStore, filename: &str) -> Option<String> {
    let extension = extension_key(filename)?;
    store
        .app_for_extension(&extension, RuleRole::Open)
        .map(|app| app.display_name)
}

/// The rules as Settings shows them: each app found and drawn. Blocking.
pub fn views(rules: Vec<OpenRule>) -> Vec<OpenRuleView> {
    views_by(rules, |app| {
        let resolved_path = platform::find_app(app);
        RuleAppPlace {
            icon: resolved_path.as_deref().and_then(platform::app_icon),
            resolved_path,
        }
    })
}

/// Each rule with `place`'s answer for every app it names, and `None` for a role it has none for.
pub(super) fn views_by(rules: Vec<OpenRule>, place: impl Fn(&RuleApp) -> RuleAppPlace) -> Vec<OpenRuleView> {
    rules
        .into_iter()
        .map(|rule| OpenRuleView {
            open: rule.app(RuleRole::Open).map(&place),
            view: rule.app(RuleRole::View).map(&place),
            edit: rule.app(RuleRole::Edit).map(&place),
            rule,
        })
        .collect()
}

/// [`views`] under [`VIEWS_TIMEOUT`]. Past it, every app reads as not found: the one lookup
/// that hangs is an app saved on a mount that stopped answering, which can't launch either.
pub async fn views_within(rules: Vec<OpenRule>) -> Vec<OpenRuleView> {
    let fallback = views_by(rules.clone(), |_| RuleAppPlace {
        resolved_path: None,
        icon: None,
    });
    let answer = cmdr_fs::deadline::blocking_with_timeout_flag(VIEWS_TIMEOUT, fallback, move || views(rules)).await;
    if answer.timed_out {
        log::warn!(target: LOG_TARGET, "Finding the open rules' apps took over {VIEWS_TIMEOUT:?}, so none show as found");
    }
    answer.data
}

/// Every rule, with where its apps are now.
pub async fn list() -> Vec<OpenRuleView> {
    // The first use reads the rules file: off the async workers, like the views.
    let rules = tokio::task::spawn_blocking(|| OPEN_RULES.rules())
        .await
        .unwrap_or_else(|e| {
            log::warn!(target: LOG_TARGET, "Reading the open rules stopped: {e}");
            Vec::new()
        });
    views_within(rules).await
}

/// Changes the rules as one step (with `rules.rs`' functions), saves them, and when they changed,
/// hands the list after to `announce`. Answers that list.
pub async fn change(
    op: &str,
    change: impl FnOnce(&mut Vec<OpenRule>) -> Result<(), OpenRuleRefusal>,
    announce: impl FnOnce(&[OpenRuleView]),
) -> Result<Vec<OpenRuleView>, OpenRuleRefusal> {
    // A small local file, written under the store's lock: no wait worth a deadline.
    let edited = OPEN_RULES.edit(op, change)?;
    let views = views_within(edited.rules).await;
    if edited.changed {
        announce(&views);
    }
    Ok(views)
}

/// The apps that open every one of `extensions`, by name, for the rule editor's chooser.
pub async fn apps_for_extensions(extensions: Vec<String>) -> Vec<OpenRuleAppChoice> {
    let answer = cmdr_fs::deadline::blocking_with_timeout_flag(CHOICES_TIMEOUT, Vec::new(), move || {
        platform::app_choices(&extensions)
    })
    .await;
    if answer.timed_out {
        log::warn!(target: LOG_TARGET, "Listing the apps for an open rule took over {CHOICES_TIMEOUT:?}");
    }
    answer.data
}
