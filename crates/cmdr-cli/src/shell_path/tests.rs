use super::*;

/// A folder of its own, as text the shell would show.
fn folder() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let text = dir.path().to_str().expect("a Unicode temp folder").to_string();
    (dir, text)
}

fn joined(folder: &str, name: &str) -> String {
    format!("{folder}{}{name}", platform::SEPARATOR)
}

#[test]
fn a_relative_path_starts_from_the_shells_folder_and_changes_in_nothing_else() {
    let (dir, here) = folder();
    let shell = Shell::at(dir.path());
    for typed in [
        "a.txt",
        "./a.txt",
        "../up.txt",
        "x/../y",
        "a b  c.txt",
        " leading and trailing ",
        "-rf",
        "two\nlines",
        "tab\t\"quote'$HOME`x`",
        "~x",
        "~$draft.docx",
        "é (nfd e\u{301}) 😀",
        "folder/",
        "*",
    ] {
        assert_eq!(shell.whole(typed), Ok(joined(&here, typed)), "{typed:?}");
    }
}

#[test]
fn a_whole_path_and_one_only_cmdr_can_read_go_on_as_typed() {
    let (dir, _) = folder();
    let shell = Shell::at(dir.path());
    for typed in [
        "/",
        "/tmp/a b",
        "/x/link/../y",
        "~",
        "~/Desktop",
        "mtp://phone/DCIM",
        "sftp://testnas.local/x",
    ] {
        assert_eq!(shell.whole(typed), Ok(typed.to_string()), "{typed:?}");
    }
}

/// `cmdr trash *` in a folder that holds a file named `~` gets the word `~`. Read as the home folder, it'd
/// trash that.
#[test]
fn a_tilde_that_is_a_name_here_is_never_read_as_the_home_folder() {
    let (dir, here) = folder();
    std::fs::write(dir.path().join("~"), "x").expect("a file named ~");
    let shell = Shell::at(dir.path());
    for typed in ["~", "~/Desktop"] {
        assert!(shell.whole(typed).is_err(), "{typed}");
    }
    assert_eq!(shell.whole("./~"), Ok(joined(&here, "./~")));
}

#[test]
fn a_folder_nobody_can_name_is_refused_only_when_a_path_needs_it() {
    let shell = Shell {
        folder: Err(std::io::ErrorKind::NotFound.into()),
        beside_a_volume: false,
    };
    assert!(shell.whole("a.txt").is_err());
    assert_eq!(shell.whole("/a.txt"), Ok("/a.txt".to_string()));
}

#[cfg(unix)]
#[test]
fn a_shells_folder_with_odd_bytes_in_its_name_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    let shell = Shell::at(PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/\xff")));
    assert!(shell.whole("a.txt").is_err());
}

#[test]
fn something_new_is_a_folder_and_a_name() {
    let (dir, here) = folder();
    let shell = Shell::at(dir.path());
    let split = |typed: &str| shell.folder_and_name(typed);
    let pair = |folder: &str, name: &str| Ok((folder.to_string(), name.to_string()));

    assert_eq!(split("new"), pair(&here, "new"));
    assert_eq!(split(" new "), pair(&here, " new "));
    assert_eq!(split("~new"), pair(&here, "~new"));
    assert_eq!(split("a/b/new"), pair(&joined(&here, "a/b"), "new"));
    assert_eq!(split("../new"), pair(&joined(&here, ".."), "new"));
    assert_eq!(split("~/new"), pair("~", "new"));
    assert_eq!(split("/new"), pair("/", "new"));
    assert_eq!(split("/a b/new"), pair("/a b", "new"));
    assert_eq!(split("mtp://phone/new"), pair("mtp://phone", "new"));
}

#[test]
fn something_new_with_no_name_is_refused() {
    let (dir, _) = folder();
    let shell = Shell::at(dir.path());
    for typed in ["~", ".", "..", "/", "a/", "a/..", "a/.", "mtp://phone", "mtp://phone/"] {
        assert!(shell.folder_and_name(typed).is_err(), "{typed}");
    }
}

#[test]
fn beside_a_volume_only_a_whole_path_goes_on() {
    let (dir, _) = folder();
    let shell = Shell::at(dir.path()).beside_a_volume(true);
    assert_eq!(shell.whole("/DCIM"), Ok("/DCIM".to_string()));
    assert!(shell.whole("DCIM").is_err());
    assert!(shell.folder_and_name("new").is_err());
    assert!(shell.scope("/DCIM, Movies").is_err());
    assert_eq!(shell.scope("/DCIM, !Movies"), Ok("/DCIM, !Movies".to_string()));
}

#[test]
fn a_scopes_folders_are_made_whole_and_its_patterns_stay() {
    let shell = Shell::at("/work");
    if platform::SEPARATOR != "/" {
        return; // `/work` isn't a folder of the shell's on Windows.
    }
    for (typed, whole) in [
        ("src", "/work/src"),
        (".", "/work/."),
        ("~/projects, !node_modules", "~/projects, !node_modules"),
        ("src,/tmp , !.git", "/work/src, /tmp, !.git"),
        (r#""Smith, John", x"#, r"/work/Smith\, John, /work/x"),
        (r#""/x/a, b""#, r#""/x/a, b""#),
        (r"it\'s", r"/work/it\'s"),
    ] {
        assert_eq!(shell.scope(typed), Ok(whole.to_string()), "{typed}");
    }
}

#[test]
fn a_scope_cmdr_would_read_as_another_folder_is_refused() {
    let (dir, _) = folder();
    std::fs::create_dir(dir.path().join("Smith, John")).expect("a folder with a comma");
    let shell = Shell::at(dir.path());
    for typed in ["Smith, John", "src ", "it's here", r#"" spaced", x"#] {
        assert!(shell.scope(typed).is_err(), "{typed}");
    }
}

/// A name can hold an escape sequence that recolors a terminal or moves its cursor.
#[test]
fn a_sentence_shows_a_control_character_escaped() {
    assert_eq!(shown("a\u{1b}[2J\nb é"), "a\\u{1b}[2J\\nb é");
}
