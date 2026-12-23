//! The held spelling of a Windows path, and which held paths a plain open would misread
//! (`cmdr_fs::disk`, #1842), as data on every OS.

use super::*;

fn win(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Windows).expect("a Windows app path")
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// The held spelling keeps a name Win32 would rewrite, so a listing, a key, and a start agree
/// on it, and refuses what no Windows name holds.
#[test]
fn to_native_windows_reported_spells_each_name_as_it_is() {
    for (app, reported) in [
        ("C:/x/a.b", r"C:\x\a.b"),
        ("C:/x/notes.", r"C:\x\notes."),
        ("C:/x/new /con.txt", r"C:\x\new \con.txt"),
        ("//nas/media/a.", r"\\nas\media\a."),
    ] {
        assert_eq!(win(app).to_native_windows_reported(), Ok(wide(reported)), "{app}");
    }
    let long = format!("C:/{}", ["a name of twenty chars"; 20].join("/"));
    assert_eq!(
        win(&long).to_native_windows_reported(),
        Ok(wide(&long.replace('/', r"\"))),
        "a listing reports a path past MAX_PATH too"
    );
    assert_eq!(
        win("C:/x/a:b").to_native_windows_reported(),
        Err(NativeRefusal::ForbiddenCharacter)
    );
}

/// Which held paths need the verbatim form: exactly those with a name Win32 reads as another.
#[test]
fn only_a_name_win32_rewrites_needs_the_verbatim_form() {
    let needs = |path: &str| plain_form_names_another(path.as_bytes());
    for path in [
        r"C:\x\notes.",
        r"C:\x\notes ",
        "C:/x/notes.",
        r"C:\x\new.\a.txt",
        r"C:\x\...",
        r"C:\x\nul",
        r"C:\x\Aux.txt",
        r"C:\x\com¹.log",
        r"\\nas\media\a.",
        "notes.",
        // Not verbatim, whatever they look like: Win32 rewrites these too.
        "//?/C:/x/notes.",
        r"\\.\C:\x\notes.",
        r"\\?/C:\x\notes.",
    ] {
        assert!(needs(path), "{path}");
    }
    for path in [
        r"C:\",
        r"C:\x\.hidden",
        r"C:\x\a.b",
        r"C:\x\console",
        r"C:\x\..\y\.",
        r"C:\x\ leading",
        r"\\nas\media\x",
        // The server is a host, so a share's path reaches Windows as it's typed.
        r"\\nas.local.\media\x",
        "//con/media/x",
        r"\\?\C:\x\notes.",
        r"\\?\UNC\nas\media\a.",
        r"\??\C:\x\notes.",
        r"\\.\COM1",
        r"\\.\C:\x\a.b",
        "",
    ] {
        assert!(!needs(path), "{path}");
    }
}
