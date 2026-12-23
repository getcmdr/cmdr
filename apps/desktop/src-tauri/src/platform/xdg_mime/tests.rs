//! The walk from a file name to its default app, over a fixture XDG tree. Each fixture app runs
//! `sh`, which every test machine has in `/bin`.

use super::*;
use crate::test_support::TestDir;

/// A fixture XDG tree: a home with its config and data folders, and one system config folder and
/// one system data folder.
struct Xdg {
    _dir: TestDir,
    root: PathBuf,
    desktops: Vec<String>,
}

impl Xdg {
    fn new() -> Self {
        let dir = TestDir::new("xdg_mime");
        let root = dir.as_ref().to_path_buf();
        let xdg = Self {
            _dir: dir,
            root,
            desktops: Vec::new(),
        };
        xdg.write(
            "sys/share/mime/globs2",
            "# a comment\n50:text/plain:*.txt\n50:text/x-rust:*.rs\n50:image/png:*.png\n50:application/gzip:*.gz\n50:application/x-compressed-tar:*.tar.gz\n50:text/x-makefile:Makefile\n50:text/x-makefile:makefile\n10:text/x-readme:README*\n50:text/x-c++src:*.C:cs\n50:text/x-csrc:*.c\n",
        );
        xdg.write(
            "sys/share/mime/subclasses",
            "text/x-rust text/plain\napplication/x-compressed-tar application/gzip\n",
        );
        xdg
    }

    fn with_desktops(mut self, desktops: &[&str]) -> Self {
        self.desktops = desktops.iter().map(|d| (*d).to_string()).collect();
        self
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        std::fs::create_dir_all(path.parent().expect("a fixture file has a folder")).expect("fixture folder");
        std::fs::write(path, text).expect("fixture file");
    }

    /// A runnable app at `relative` (under a data folder's `applications`).
    fn app(&self, relative: &str, name: &str, mime_types: &str) {
        self.write(
            relative,
            &format!("[Desktop Entry]\nType=Application\nName={name}\nExec=sh %f\nMimeType={mime_types}\n"),
        );
    }

    fn vars(&self) -> Vec<(&'static str, String)> {
        let path = |relative: &str| self.path(relative).to_string_lossy().into_owned();
        vec![
            ("XDG_CONFIG_HOME", path("home/.config")),
            ("XDG_CONFIG_DIRS", path("sys/etc")),
            ("XDG_DATA_HOME", path("home/.local/share")),
            ("XDG_DATA_DIRS", path("sys/share")),
            ("XDG_CURRENT_DESKTOP", self.desktops.join(":")),
            ("PATH", "/bin:/usr/bin".to_string()),
        ]
    }

    fn env(&self) -> XdgEnv {
        let vars = self.vars();
        XdgEnv::from_vars(
            |name| {
                vars.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            },
            Some(self.path("home")),
        )
    }

    fn handler(&self, file_name: &str) -> Option<DefaultHandler> {
        default_handler(&self.env(), file_name, || false, &DesktopLocale::none())
    }

    fn handler_id(&self, file_name: &str) -> Option<String> {
        self.handler(file_name).map(|handler| handler.id)
    }
}

#[test]
fn the_persons_default_beats_the_systems() {
    let xdg = Xdg::new();
    xdg.app("sys/share/applications/viewer.desktop", "Viewer", "image/png;");
    xdg.app("sys/share/applications/painter.desktop", "Painter", "image/png;");
    xdg.write(
        "sys/share/applications/mimeapps.list",
        "[Default Applications]\nimage/png=viewer.desktop\n",
    );
    assert_eq!(xdg.handler_id("a.png").as_deref(), Some("viewer"));
    xdg.write(
        "home/.config/mimeapps.list",
        "[Default Applications]\nimage/png=painter.desktop;\n",
    );
    assert_eq!(
        xdg.handler("a.png"),
        Some(DefaultHandler {
            id: "painter".to_string(),
            name: "Painter".to_string()
        })
    );
}

#[test]
fn a_desktops_own_list_beats_the_plain_one_at_its_level_in_the_order_the_session_names_them() {
    let xdg = Xdg::new().with_desktops(&["ubuntu", "GNOME"]);
    for app in ["plain", "gnome", "ubuntu"] {
        xdg.app(&format!("sys/share/applications/{app}.desktop"), app, "");
    }
    xdg.write(
        "home/.config/mimeapps.list",
        "[Default Applications]\ntext/plain=plain.desktop\n",
    );
    xdg.write(
        "home/.config/gnome-mimeapps.list",
        "[Default Applications]\ntext/plain=gnome.desktop\n",
    );
    assert_eq!(xdg.handler_id("a.txt").as_deref(), Some("gnome"));
    xdg.write(
        "home/.config/ubuntu-mimeapps.list",
        "[Default Applications]\ntext/plain=ubuntu.desktop\n",
    );
    assert_eq!(xdg.handler_id("a.txt").as_deref(), Some("ubuntu"));
    // A desktop the session doesn't name is never read.
    let other = Xdg::new();
    other.app("sys/share/applications/gnome.desktop", "gnome", "");
    other.write(
        "home/.config/gnome-mimeapps.list",
        "[Default Applications]\ntext/plain=gnome.desktop\n",
    );
    assert_eq!(other.handler_id("a.txt"), None);
}

#[test]
fn a_default_that_cant_run_gives_way_to_the_next() {
    let xdg = Xdg::new();
    xdg.write(
        "sys/share/applications/gone.desktop",
        "[Desktop Entry]\nType=Application\nName=Gone\nExec=cmdr-test-no-such-program-1\n",
    );
    xdg.write(
        "sys/share/applications/hidden.desktop",
        "[Desktop Entry]\nType=Application\nName=H\nExec=sh\nHidden=true\n",
    );
    xdg.app("sys/share/applications/editor.desktop", "Editor", "");
    xdg.write(
        "home/.config/mimeapps.list",
        "[Default Applications]\ntext/plain=missing.desktop;gone.desktop;hidden.desktop\n",
    );
    xdg.write(
        "sys/etc/mimeapps.list",
        "[Default Applications]\ntext/plain=editor.desktop\n",
    );
    assert_eq!(xdg.handler_id("a.txt").as_deref(), Some("editor"));
}

#[test]
fn with_no_default_the_most_preferred_association_answers() {
    let xdg = Xdg::new();
    xdg.app("sys/share/applications/a.desktop", "A", "image/png;");
    xdg.app("sys/share/applications/b.desktop", "B", "image/png;");
    xdg.app("sys/share/applications/c.desktop", "C", "");
    // No cache: the folder's entries are scanned, in id order.
    assert_eq!(xdg.handler_id("x.png").as_deref(), Some("a"));
    // The cache, when there is one, is what the folder lists.
    xdg.write(
        "sys/share/applications/mimeinfo.cache",
        "[MIME Cache]\nimage/png=b.desktop;a.desktop;\n",
    );
    assert_eq!(xdg.handler_id("x.png").as_deref(), Some("b"));
    // A removal hides an association from less important folders.
    xdg.write(
        "home/.config/mimeapps.list",
        "[Removed Associations]\nimage/png=b.desktop;\n",
    );
    assert_eq!(xdg.handler_id("x.png").as_deref(), Some("a"));
    // An addition comes first, even for an app that doesn't list the type.
    xdg.write(
        "home/.config/mimeapps.list",
        "[Added Associations]\nimage/png=c.desktop;\n[Removed Associations]\nimage/png=b.desktop;\n",
    );
    assert_eq!(xdg.handler_id("x.png").as_deref(), Some("c"));
}

#[test]
fn an_entry_a_more_important_folder_overrides_counts_only_if_its_copy_still_lists_the_type() {
    let xdg = Xdg::new();
    xdg.app("sys/share/applications/a.desktop", "A", "image/png;");
    xdg.write(
        "sys/share/applications/mimeinfo.cache",
        "[MIME Cache]\nimage/png=a.desktop;\n",
    );
    xdg.app("home/.local/share/applications/a.desktop", "A (mine)", "text/plain;");
    assert_eq!(xdg.handler_id("x.png"), None);
}

#[test]
fn a_specific_types_handler_beats_its_parents_default() {
    let xdg = Xdg::new();
    xdg.app("sys/share/applications/editor.desktop", "Editor", "text/plain;");
    xdg.app("sys/share/applications/ide.desktop", "IDE", "");
    xdg.write(
        "home/.config/mimeapps.list",
        "[Default Applications]\ntext/plain=editor.desktop\n",
    );
    // Nothing for Rust: its parent's default.
    assert_eq!(xdg.handler_id("main.rs").as_deref(), Some("editor"));
    xdg.write(
        "sys/share/applications/mimeapps.list",
        "[Added Associations]\ntext/x-rust=ide.desktop;\n",
    );
    assert_eq!(xdg.handler_id("main.rs").as_deref(), Some("ide"));
    // A `subclasses` parent too, not only `text/plain`.
    xdg.app(
        "sys/share/applications/archiver.desktop",
        "Archiver",
        "application/gzip;",
    );
    assert_eq!(xdg.handler_id("a.tar.gz").as_deref(), Some("archiver"));
}

#[test]
fn the_glob_that_names_the_type_follows_shared_mime_infos_order() {
    let xdg = Xdg::new();
    let mime = |name: &str| globs::mime_type_for_name(&xdg.env().mime_dirs(), name);
    assert_eq!(mime("a.tar.gz").as_deref(), Some("application/x-compressed-tar"));
    assert_eq!(mime("A.PNG").as_deref(), Some("image/png"));
    assert_eq!(mime("Makefile").as_deref(), Some("text/x-makefile"));
    assert_eq!(
        mime("README.txt").as_deref(),
        Some("text/plain"),
        "a suffix beats a complex glob"
    );
    assert_eq!(mime("README").as_deref(), Some("text/x-readme"));
    assert_eq!(mime("a.C").as_deref(), Some("text/x-c++src"), "case-sensitive");
    assert_eq!(mime("a.c").as_deref(), Some("text/x-csrc"));
    assert_eq!(mime("noext"), None);
    // The person's own database comes first, and `__NOGLOBS__` drops the system's globs.
    xdg.write(
        "home/.local/share/mime/globs2",
        "50:image/x-mine:*.png\n50:text/x-rust:__NOGLOBS__\n",
    );
    assert_eq!(mime("a.png").as_deref(), Some("image/x-mine"));
    assert_eq!(mime("a.rs"), None);
    // A higher weight wins over a longer pattern.
    xdg.write("home/.local/share/mime/globs2", "80:application/x-heavy:*.gz\n");
    assert_eq!(mime("a.tar.gz").as_deref(), Some("application/x-heavy"));
}

#[test]
fn a_name_no_glob_knows_is_plain_text_when_it_reads_as_text() {
    let xdg = Xdg::new();
    xdg.app("sys/share/applications/editor.desktop", "Editor", "text/plain;");
    let env = xdg.env();
    let ask = |text| default_handler(&env, "LICENSE", || text, &DesktopLocale::none()).map(|h| h.id);
    assert_eq!(ask(true).as_deref(), Some("editor"));
    assert_eq!(ask(false), None);
}

#[test]
fn the_app_is_named_in_cmdrs_language_and_found_through_a_vendor_folder() {
    let xdg = Xdg::new();
    xdg.write(
        "sys/share/applications/org/gnome-Editor.desktop",
        "[Desktop Entry]\nType=Application\nName=Text Editor\nName[hu]=Szövegszerkesztő\nExec=sh\n",
    );
    xdg.write(
        "home/.config/mimeapps.list",
        "[Default Applications]\ntext/plain=org-gnome-Editor.desktop\n",
    );
    let env = xdg.env();
    let named = |tag: &str| default_handler(&env, "a.txt", || false, &DesktopLocale::from_bcp47(tag));
    assert_eq!(
        named("hu-HU"),
        Some(DefaultHandler {
            id: "org-gnome-Editor".to_string(),
            name: "Szövegszerkesztő".to_string()
        })
    );
    assert_eq!(named("de").map(|h| h.name).as_deref(), Some("Text Editor"));
}

#[test]
fn an_id_that_could_climb_out_names_no_file() {
    let dirs = [PathBuf::from("/usr/share/applications")];
    assert_eq!(find_desktop_file(&dirs, "../x.desktop"), None);
    assert_eq!(find_desktop_file(&dirs, "a/b.desktop"), None);
    assert_eq!(find_desktop_file(&dirs, "notdesktop"), None);
    assert_eq!(
        id_spellings("a-b.desktop"),
        [PathBuf::from("a-b.desktop"), PathBuf::from("a/b.desktop")]
    );
    assert_eq!(id_spellings("-a.desktop"), [PathBuf::from("-a.desktop")]);
}

#[test]
fn unset_variables_fall_back_to_the_spec_defaults() {
    let env = XdgEnv::from_vars(
        |name| (name == "XDG_DATA_HOME").then(|| OsString::from("relative")),
        Some(PathBuf::from("/h")),
    );
    assert_eq!(env.config_home, Some(PathBuf::from("/h/.config")));
    assert_eq!(env.config_dirs, [PathBuf::from("/etc/xdg")]);
    assert_eq!(
        env.data_home,
        Some(PathBuf::from("/h/.local/share")),
        "a relative path is ignored"
    );
    assert_eq!(
        env.data_dirs,
        [PathBuf::from("/usr/local/share"), PathBuf::from("/usr/share")]
    );
    assert!(env.desktops.is_empty());
}

#[test]
fn text_is_told_from_binary_by_the_first_bytes() {
    let dir = TestDir::new("xdg_sniff");
    let file = |name: &str, bytes: &[u8]| {
        let path = dir.as_ref().join(name);
        std::fs::write(&path, bytes).expect("fixture file");
        path
    };
    assert!(looks_like_text(&file("text", b"#!/bin/sh\necho hi\t\n")));
    assert!(!looks_like_text(&file("empty", b"")));
    assert!(!looks_like_text(&file("binary", b"\x7fELF\x02\x01\x01\0\0")));
    assert!(!looks_like_text(&file("latin1", b"caf\xe9 au lait")));
    // A two-byte character cut by the read is still text.
    let mut cut = vec![b'a'; SNIFF_BYTES - 1];
    cut.extend("é".as_bytes());
    assert!(looks_like_text(&file("cut", &cut)));
    assert!(!looks_like_text(dir.as_ref()), "a folder isn't text");
    assert!(!looks_like_text(&dir.as_ref().join("missing")));
}

/// `xdg-mime query default` (xdg-utils, the generic desktop's path) over the same fixture trees
/// gives the same answer as the walk's `[Default Applications]` step. Skipped where xdg-utils
/// isn't installed; the `cmdr-rust-linux` image installs it.
#[cfg(target_os = "linux")]
#[test]
fn the_default_matches_xdg_mime_query_default() {
    let Some(xdg_mime) = [Path::new("/usr/bin/xdg-mime"), Path::new("/usr/local/bin/xdg-mime")]
        .into_iter()
        .find(|path| path.is_file())
    else {
        log::warn!(target: "test", "xdg-mime isn't installed; skipping the reference comparison");
        return;
    };
    let ask_xdg_mime = |xdg: &Xdg, mime_type: &str| {
        let output = std::process::Command::new(xdg_mime)
            .args(["query", "default", mime_type])
            .env_clear()
            .envs(xdg.vars())
            .env("HOME", xdg.path("home"))
            .output()
            .expect("xdg-mime runs");
        let answer = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!answer.is_empty()).then_some(answer)
    };
    let ours = |xdg: &Xdg, mime_type: &str| default_for_type(&xdg.env(), mime_type);

    // A desktop xdg-mime knows no tools for, so it reads the files itself (on `GNOME` it would
    // ask `gio`, on KDE `ktraderclient`).
    let xdg = Xdg::new().with_desktops(&["X-Cmdr-Test"]);
    xdg.app("sys/share/applications/viewer.desktop", "Viewer", "image/png;");
    xdg.app("sys/share/applications/painter.desktop", "Painter", "image/png;");
    xdg.app("sys/share/applications/editor.desktop", "Editor", "text/plain;");
    xdg.app("sys/share/applications/vendor/tool.desktop", "Tool", "");
    xdg.write(
        "sys/share/applications/gone.desktop",
        "[Desktop Entry]\nType=Application\nName=Gone\nExec=cmdr-test-no-such-program-1\n",
    );
    xdg.write(
        "sys/share/applications/mimeapps.list",
        "[Default Applications]\nimage/png=viewer.desktop\ntext/plain=editor.desktop\n",
    );
    xdg.write(
        "sys/etc/mimeapps.list",
        "[Default Applications]\ntext/x-rust=vendor-tool.desktop\n",
    );
    xdg.write(
        "home/.config/x-cmdr-test-mimeapps.list",
        "[Default Applications]\ntext/plain=painter.desktop\n",
    );
    xdg.write(
        "home/.config/mimeapps.list",
        "[Default Applications]\nimage/png=gone.desktop;painter.desktop;\ntext/html=gone.desktop\n",
    );
    for mime_type in ["image/png", "text/plain", "text/x-rust", "text/html", "application/pdf"] {
        assert_eq!(ours(&xdg, mime_type), ask_xdg_mime(&xdg, mime_type), "{mime_type}");
    }
    assert_eq!(
        ours(&xdg, "image/png").as_deref(),
        Some("painter.desktop"),
        "the fixture asks something"
    );
}

/// The command follows the same pick as the name, and the entry's id finds the same one again.
#[test]
fn the_default_apps_command_is_its_own_entrys_exec_line() {
    let xdg = Xdg::new();
    xdg.write(
        "sys/share/applications/player.desktop",
        "[Desktop Entry]\nType=Application\nName=Player\nExec=sh %F\nMimeType=image/png;\n",
    );
    let command = default_command(&xdg.env(), "a.png", || false).expect("an app is set");
    assert_eq!(command.id, "player.desktop");
    assert!(command.takes_several());
    assert_eq!(command_of(&xdg.env(), "player.desktop"), Some(command));
    assert_eq!(default_command(&xdg.env(), "a.gz", || false), None, "no app is set");
    assert_eq!(command_of(&xdg.env(), "gone.desktop"), None);
}
