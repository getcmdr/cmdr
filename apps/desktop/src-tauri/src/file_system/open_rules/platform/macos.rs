//! macOS: a rule's app through LaunchServices (bundle id) or the saved path, icons from the
//! bundle's `.icns`, the apps LaunchServices lists for each extension's type, and AppKit's open
//! panel.

use std::path::{Path, PathBuf};

use core_foundation::array::CFArray;
use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use core_services::{LSCopyAllRoleHandlersForContentType, kLSRolesAll};

use super::super::rules::normalize_extension;
use super::super::{OpenRuleAppChoice, RuleApp};
use super::resolve::{AppLocator, resolve_app};
use crate::file_system::open_with::{
    app_icon_data_url, counts_as_on_this_disk, installed_app_path, read_app_display_name, read_bundle_identifier,
};

const LOG_TARGET: &str = "open_rules";

/// The real Mac: LaunchServices for bundle ids, the filesystem for saved paths.
struct ThisMac;

impl AppLocator for ThisMac {
    fn installed_bundle(&self, bundle_id: &str) -> Option<PathBuf> {
        // LaunchServices keeps answering for a deleted bundle until it notices, and for copies on
        // a backup disk or in the Trash, none of which count as installed. The path check comes
        // first and touches no disk, so a copy on a mount that stopped answering is passed over
        // without a `stat` that could hang.
        installed_app_path(bundle_id).filter(|path| counts_as_on_this_disk(path) && path.is_dir())
    }

    fn app_exists(&self, path: &Path) -> bool {
        path.is_dir()
    }
}

pub(crate) fn find_app(app: &RuleApp) -> Option<PathBuf> {
    resolve_app(app, &ThisMac)
}

pub(crate) fn app_icon(app_path: &Path) -> Option<String> {
    app_icon_data_url(app_path)
}

pub(crate) fn apps_generation() -> u64 {
    crate::file_system::open_with::apps_changed_generation()
}

pub(crate) fn rule_app_at(app_path: &Path) -> RuleApp {
    RuleApp {
        bundle_id: read_bundle_identifier(app_path),
        path: app_path.to_path_buf(),
        display_name: read_app_display_name(app_path),
    }
}

/// `NSOpenPanel` is AppKit's, so it runs on the main thread, and this waits for it here.
pub(crate) fn pick_app(app: &tauri::AppHandle) -> Option<RuleApp> {
    let (tx, rx) = std::sync::mpsc::channel();
    if let Err(e) = app.run_on_main_thread(move || {
        // Settings' rule editor picks an app for files of a type.
        let _ = tx.send(crate::file_system::open_with::pick_app_via_open_panel(
            crate::file_system::open_with::OpenPanelFor::Files,
        ));
    }) {
        log::warn!(target: LOG_TARGET, "Couldn't reach the main thread for the open panel: {e}");
        return None;
    }
    rx.recv().ok().flatten().map(|picked| rule_app_at(&picked))
}

pub(crate) fn app_choices(extensions: &[String]) -> Vec<OpenRuleAppChoice> {
    let mut keys: Vec<String> = Vec::new();
    for extension in extensions.iter().filter_map(|e| normalize_extension(e)) {
        if !keys.contains(&extension) {
            keys.push(extension);
        }
    }
    if keys.is_empty() {
        return Vec::new();
    }
    let lists: Vec<Vec<String>> = keys.iter().map(|key| handler_ids(key)).collect();
    let defaults: Vec<Option<String>> = keys
        .iter()
        .map(|key| crate::macos_icons::default_app_bundle_id_for_extension(key))
        .collect();
    let mac = ThisMac;
    let mut choices: Vec<OpenRuleAppChoice> = intersect_ids(&lists)
        .into_iter()
        .filter_map(|id| {
            let app_path = mac.installed_bundle(&id)?;
            let is_default = defaults
                .iter()
                .all(|default| default.as_deref().is_some_and(|d| d.eq_ignore_ascii_case(&id)));
            Some(OpenRuleAppChoice {
                icon: app_icon_data_url(&app_path),
                app: RuleApp {
                    bundle_id: Some(id),
                    display_name: read_app_display_name(&app_path),
                    path: app_path,
                },
                is_default,
            })
        })
        .collect();
    // LaunchServices' order shifts between calls, so the chooser reads by name.
    choices.sort_by_cached_key(|choice| choice.app.display_name.to_lowercase());
    choices
}

/// The ids in every list, once each, in the first list's order. Bundle ids compare
/// case-insensitively (Finder writes some lowercased).
fn intersect_ids(lists: &[Vec<String>]) -> Vec<String> {
    let Some((first, rest)) = lists.split_first() else {
        return Vec::new();
    };
    let mut ids: Vec<String> = Vec::new();
    for id in first {
        let everywhere = rest
            .iter()
            .all(|list| list.iter().any(|other| other.eq_ignore_ascii_case(id)));
        if everywhere && !ids.iter().any(|seen| seen.eq_ignore_ascii_case(id)) {
            ids.push(id.clone());
        }
    }
    ids
}

/// Every app LaunchServices lists for the extension's type, in any role (what Finder's "Open
/// with" offers), by bundle id. An extension nothing declares gets a dynamic type no app claims,
/// so no ids. ❌ Not `URLsForApplicationsToOpenURL:` on a made-up path: a path with nothing at it
/// answers zero apps (`text_editor/`'s finding).
///
/// Deprecated since macOS 12 and still in the SDK; C functions from macOS 10.3–10.4, so the 10.15
/// floor needs no gate.
fn handler_ids(extension: &str) -> Vec<String> {
    let Some(uti) = crate::macos_icons::get_uti_for_extension(extension) else {
        return Vec::new();
    };
    // SAFETY: `uti` is a live CFString for the whole call, passed by its concrete ref, and
    // `kLSRolesAll` is the framework's role-mask constant. The function follows the Copy rule: it
    // returns a +1 CFArray, or NULL when nothing claims the type, which is checked next.
    let array_ref = unsafe { LSCopyAllRoleHandlersForContentType(uti.as_concrete_TypeRef(), kLSRolesAll) };
    if array_ref.is_null() {
        return Vec::new();
    }
    // SAFETY: `array_ref` is non-null and holds the single +1 reference from the Copy call above,
    // so `wrap_under_create_rule` takes it over and releases it once on drop. Its elements are the
    // bundle-id CFStrings LaunchServices documents, borrowed under the Get rule by `iter`.
    let ids: CFArray<CFString> = unsafe { CFArray::wrap_under_create_rule(array_ref) };
    ids.iter().map(|id| id.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn the_apps_for_several_extensions_are_those_in_every_list() {
        let lists = vec![
            ids(&["com.example.a", "com.example.b", "com.example.c"]),
            ids(&["COM.EXAMPLE.C", "com.example.a"]),
        ];
        assert_eq!(intersect_ids(&lists), ids(&["com.example.a", "com.example.c"]));
        assert!(intersect_ids(&[]).is_empty());
        assert_eq!(
            intersect_ids(&[ids(&["com.example.a", "COM.example.A"])]),
            ids(&["com.example.a"])
        );
    }

    /// TextEdit ships with macOS and opens `.txt`, so it's always offered for it.
    #[test]
    fn textedit_is_offered_for_txt() {
        let choices = app_choices(&ids(&["TXT"]));
        assert!(
            choices
                .iter()
                .any(|choice| choice.app.bundle_id.as_deref() == Some("com.apple.TextEdit")),
            "{choices:?}"
        );
    }

    #[test]
    fn no_plain_extension_offers_no_apps() {
        assert!(app_choices(&ids(&["", "a b"])).is_empty());
    }

    #[test]
    fn a_rule_for_textedit_by_id_resolves() {
        let app = RuleApp {
            bundle_id: Some("com.apple.TextEdit".to_string()),
            path: "/nonexistent/TextEdit.app".into(),
            display_name: "TextEdit".to_string(),
        };
        assert!(find_app(&app).is_some_and(|found| found.is_dir()));
    }
}
