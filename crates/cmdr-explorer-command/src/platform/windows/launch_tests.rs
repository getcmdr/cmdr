use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::UI::Shell::CommandLineToArgvW;

use super::*;
use crate::{OPEN_FLAG, command_line};

/// The arguments by Windows' own parser, beside the documented rules `command_line_tests.rs` has.
fn windows_reads(line: &[u16]) -> Vec<Vec<u16>> {
    assert_eq!(line.last(), Some(&0));
    let mut count = 0;
    // SAFETY: `line` is NUL-terminated and `count` a live counter.
    let list = unsafe { CommandLineToArgvW(PCWSTR(line.as_ptr()), &raw mut count) };
    assert!(!list.is_null());
    let arguments = (0..usize::try_from(count).unwrap())
        .map(|index| {
            // SAFETY: the list holds `count` NUL-terminated strings.
            unsafe {
                let argument = list.add(index).read();
                argument.as_wide().to_vec()
            }
        })
        .collect();
    // SAFETY: the list is one local allocation this side frees, copied out above.
    unsafe { LocalFree(Some(HLOCAL(list.cast()))) };
    arguments
}

#[test]
fn windows_own_parser_reads_every_path_back_whole() {
    let exe: Vec<u16> = r"C:\Program Files\Cmdr\Cmdr.exe".encode_utf16().collect();
    let mut paths: Vec<Vec<u16>> = [
        r"C:\",
        r"C:\two  spaces\",
        r"\\testnas.local\share\",
        r"C:\日本語\🦀",
        "C:\\a\" --task settings \"b\\\\",
        r"C:\\\\",
    ]
    .iter()
    .map(|path| path.encode_utf16().collect())
    .collect();
    paths.push(vec![u16::from(b'x'); 20_000]);
    let arguments = windows_reads(&command_line(&exe, &paths).unwrap());
    let mut expected = vec![exe];
    for path in paths {
        expected.extend([OPEN_FLAG.encode_utf16().collect(), path]);
    }
    assert_eq!(arguments, expected);
}

#[test]
fn cmdr_is_looked_for_beside_the_module_and_nowhere_else() {
    let beside = std::env::current_exe().unwrap().with_file_name("Cmdr.exe");
    let found = cmdr_exe().unwrap();
    assert!(
        String::from_utf16(&found)
            .unwrap()
            .eq_ignore_ascii_case(beside.to_str().unwrap())
    );
}

#[test]
fn a_missing_cmdr_is_an_error_not_a_crash() {
    let exe: Vec<u16> = r"C:\no such folder\Cmdr.exe".encode_utf16().collect();
    assert!(start(&exe, vec![0]).is_err());
}
