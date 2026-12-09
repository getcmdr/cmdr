//! The "Open with" refusal's label names the file as the pane draws it (`shown_file_name`).

use super::shown_file_name;

/// A name with no escape reads as it is.
#[test]
fn a_plain_name_labels_as_it_is() {
    assert_eq!(shown_file_name(std::path::Path::new("/x/photo.jpg")), "photo.jpg");
}

/// Two raw bytes no decoder takes show as two U+FFFD, as the row draws them, ❌ never the one
/// `to_string_lossy` folds `\xe9\x80` (a cut-off three-byte sequence) into.
#[cfg(unix)]
#[test]
fn a_name_that_isnt_unicode_labels_one_replacement_per_byte() {
    use std::os::unix::ffi::OsStrExt;
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/x/caf\xe9\x80.txt"));
    assert_eq!(shown_file_name(path), "caf\u{FFFD}\u{FFFD}.txt");
}

/// An unpaired surrogate shows as one U+FFFD, as the row draws it.
#[cfg(windows)]
#[test]
fn a_name_with_an_unpaired_surrogate_labels_one_replacement() {
    use std::os::windows::ffi::OsStringExt;
    let units: Vec<u16> = "C:\\x\\caf"
        .encode_utf16()
        .chain([0xD800])
        .chain(".txt".encode_utf16())
        .collect();
    let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&units));
    assert_eq!(shown_file_name(&path), "caf\u{FFFD}.txt");
}
