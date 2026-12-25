//! macOS "Open with": the candidate cache keys, the remembered apps above the candidates, and app names.

use super::*;
use crate::test_support::TestDir;

/// Every plain folder shares one list, whatever its name says; a package opens like a file
/// of its type, so it keeps its extension (`Notes.rtfd` asks what `.rtfd` files open in).
#[test]
fn a_folder_is_keyed_as_a_folder_and_a_package_by_its_extension() {
    assert_eq!(
        cache_key(Path::new("/Users/test_user_1/Photos"), NameKind::Folder),
        Some(CacheKey::Folder)
    );
    assert_eq!(
        cache_key(Path::new("/Users/test_user_1/backup.2024"), NameKind::Folder),
        Some(CacheKey::Folder)
    );
    assert_eq!(
        cache_key(Path::new("/Users/test_user_1/Notes.RTFD"), NameKind::Package),
        Some(CacheKey::Ext("rtfd".to_string()))
    );
    assert_eq!(
        cache_key(Path::new("/Users/test_user_1/photo.JPG"), NameKind::File),
        Some(CacheKey::Ext("jpg".to_string()))
    );
    assert_eq!(
        cache_key(Path::new("/Users/test_user_1/Makefile"), NameKind::File),
        None
    );
}

fn app(bundle_id: &str, bundle: &str, is_default: bool) -> AppCandidate {
    AppCandidate {
        bundle_id: bundle_id.to_string(),
        display_name: bundle.trim_start_matches('/').trim_end_matches(".app").to_string(),
        app_path: PathBuf::from(bundle),
        icon: None,
        is_default,
    }
}

fn menu_of(candidates: Vec<AppCandidate>) -> OpenWithMenu {
    OpenWithMenu {
        choices: OpenWithChoices { candidates },
        ..OpenWithMenu::default()
    }
}

fn paths<'a>(apps: impl IntoIterator<Item = &'a AppCandidate>) -> Vec<&'a Path> {
    apps.into_iter().map(|app| app.app_path.as_path()).collect()
}

/// A remembered app shows once, in "Send to", whether the candidates list it by the same id
/// in another case or (for a bundle without one) by the same path.
#[test]
fn a_remembered_app_leaves_the_candidates() {
    let mut menu = menu_of(vec![
        app("com.example.finder", "/Finder.app", true),
        app("com.example.editor", "/Editor.app", false),
        app("com.example.viewer", "/Viewer.app", false),
    ]);
    menu.add_send_to(vec![
        app("COM.EXAMPLE.EDITOR", "/Applications/Editor.app", false),
        app("", "/Viewer.app", false),
        app("com.example.other", "/Other.app", false),
    ]);
    assert_eq!(paths(menu.listed()), vec![Path::new("/Finder.app")]);
    assert_eq!(
        menu.choices.candidates.len(),
        3,
        "the rule submenu still offers every app"
    );
    assert_eq!(
        paths(&menu.send_to),
        vec![
            Path::new("/Applications/Editor.app"),
            Path::new("/Viewer.app"),
            Path::new("/Other.app")
        ]
    );
}

/// The OS default moved up into "Send to" keeps its "(default)" mark, and nothing else
/// gains one.
#[test]
fn the_default_keeps_its_mark_in_send_to() {
    let mut menu = menu_of(vec![
        app("com.example.finder", "/Finder.app", true),
        app("com.example.editor", "/Editor.app", false),
    ]);
    menu.add_send_to(vec![
        app("com.example.editor", "/Editor.app", false),
        app("com.example.finder", "/Finder.app", false),
    ]);
    let marks: Vec<bool> = menu.send_to.iter().map(|app| app.is_default).collect();
    assert_eq!(marks, vec![false, true]);
    assert!(menu.listed().is_empty());
}

/// Two bundles with no id are the same app only at the same path.
#[test]
fn apps_without_a_bundle_id_compare_by_path() {
    assert!(same_app(
        &app("", "/A.app", false),
        &app("com.example.a", "/A.app", false)
    ));
    assert!(!same_app(&app("", "/A.app", false), &app("", "/B.app", false)));
    assert!(!same_app(
        &app("com.example.a", "/A.app", false),
        &app("com.example.b", "/A.app", false)
    ));
}

/// An `.app` folder whose `Info.plist` names the app `plist_name`.
fn fake_bundle(dir: &Path, folder: &str, plist_name: &str) -> PathBuf {
    let app = dir.join(folder);
    std::fs::create_dir_all(app.join("Contents")).expect("create the bundle's Contents folder");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleDisplayName</key><string>{plist_name}</string>
<key>CFBundleName</key><string>{plist_name}</string>
</dict></plist>"#
    );
    std::fs::write(app.join("Contents/Info.plist"), plist).expect("write the bundle's Info.plist");
    app
}

/// VS Code's plist says `Code`, while Finder, Spotlight, and the Dock all say
/// `Visual Studio Code`. A menu row or a settings row reads like the latter.
#[test]
fn an_app_is_named_the_way_finder_shows_it() {
    let dir = TestDir::new("app_display_name");
    let app = fake_bundle(&dir, "Visual Studio Code.app", "Code");
    assert_eq!(read_app_display_name(&app), "Visual Studio Code");
}

/// TextEdit ships with macOS, so LaunchServices always knows where it is.
#[test]
fn launchservices_finds_textedit_by_bundle_id() {
    assert!(installed_app_path("com.apple.TextEdit").is_some_and(|path| path.is_dir()));
}

#[test]
fn a_bundle_that_is_gone_is_named_by_its_folder() {
    assert_eq!(
        read_app_display_name(Path::new("/nonexistent/Gone Editor.app")),
        "Gone Editor"
    );
}

#[test]
fn an_app_on_another_volume_or_in_the_trash_isnt_on_this_disk() {
    assert!(counts_as_on_this_disk(Path::new(
        "/Library/Application Support/X/Helper.app"
    )));
    assert!(!counts_as_on_this_disk(Path::new(
        "/Volumes/Backup/Applications/Tool.app"
    )));
    assert!(!counts_as_on_this_disk(Path::new("/Users/test_user_1/.Trash/Tool.app")));
}

/// Finder's "Show all filename extensions" makes the display name keep `.app`.
#[test]
fn a_trailing_app_extension_is_trimmed() {
    assert_eq!(trim_app_extension("Visual Studio Code.app"), "Visual Studio Code");
    assert_eq!(trim_app_extension("Notes.APP"), "Notes");
    assert_eq!(trim_app_extension("Sublime Text"), "Sublime Text");
    assert_eq!(trim_app_extension(".app"), ".app");
}

/// The name the agents' "Open under cursor" question and the "Opening in …" toast show, asked of
/// this Mac's own LaunchServices: every Mac opens `.txt` in something. A few asks, since a busy
/// machine can outlast the one short wait a toast is worth.
#[tokio::test]
async fn a_text_files_default_app_has_a_name_and_an_unnamed_type_has_none() {
    let mut name = None;
    for _ in 0..10 {
        name = default_app_name("/Users/test_user_1/notes.txt".to_string(), true).await;
        if name.is_some() {
            break;
        }
    }
    let name = name.expect("macOS ships an app that opens .txt");
    assert!(!name.is_empty() && !name.contains('/'), "a name for people: {name:?}");
    assert_eq!(
        default_app_name("/Users/test_user_1/Makefile".to_string(), true).await,
        None
    );
}
