use super::*;

const EXE: &str = r"C:\Program Files\WindowsApps\Rymd.Cmdr\Cmdr.exe";

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// The arguments a program started with this line sees, by the C runtime's documented rules
/// ("Parsing C command-line arguments"), which Rust's `args_os` follow too. Windows' own parser
/// checks the same lines in `platform/windows/launch_tests.rs`, and a real process in `tests/dll.rs`.
fn arguments(line: &[u16]) -> Vec<Vec<u16>> {
    let (quote, backslash, space) = (u16::from(b'"'), u16::from(b'\\'), u16::from(b' '));
    let line = line.strip_suffix(&[0]).expect("ends in a NUL");
    assert!(!line.contains(&0), "one NUL, at the end");
    // The program name's own rule: up to the closing quote, backslashes literal.
    let program_end = 1 + line[1..]
        .iter()
        .position(|&unit| unit == quote)
        .expect("a quoted program");
    let mut out = vec![line[1..program_end].to_vec()];
    let mut rest = line[program_end + 1..].iter().copied().peekable();
    loop {
        while rest.next_if_eq(&space).is_some() {}
        if rest.peek().is_none() {
            return out;
        }
        let (mut argument, mut quoted) = (Vec::new(), false);
        while let Some(&unit) = rest.peek() {
            if unit == space && !quoted {
                break;
            }
            let mut backslashes = 0;
            while rest.next_if_eq(&backslash).is_some() {
                backslashes += 1;
            }
            if rest.peek() == Some(&quote) {
                argument.extend(std::iter::repeat_n(backslash, backslashes / 2));
                rest.next();
                if backslashes % 2 == 1 {
                    argument.push(quote);
                } else {
                    quoted = !quoted;
                }
            } else {
                argument.extend(std::iter::repeat_n(backslash, backslashes));
                if backslashes == 0 {
                    argument.extend(rest.next());
                }
            }
        }
        out.push(argument);
    }
}

/// What the program should see for these paths.
fn expected(paths: &[Vec<u16>]) -> Vec<Vec<u16>> {
    let mut out = vec![units(EXE)];
    for path in paths {
        out.extend([units(OPEN_FLAG), path.clone()]);
    }
    out
}

fn assert_round_trips(paths: &[Vec<u16>]) {
    let line = command_line(&units(EXE), paths).expect("a command line");
    assert_eq!(arguments(&line), expected(paths));
}

#[test]
fn a_folder_reads_as_the_registry_verbs_would_write_it() {
    let line = command_line(&units(r"C:\Cmdr\Cmdr.exe"), &[units(r"C:\Users\test_user_1")]).unwrap();
    assert_eq!(
        String::from_utf16(&line).unwrap(),
        "\"C:\\Cmdr\\Cmdr.exe\" --open \"C:\\Users\\test_user_1\"\0"
    );
}

#[test]
fn every_path_arrives_as_the_argument_it_was() {
    for path in [
        r"C:\plain",
        r"C:\two  spaces\and more ",
        r"C:\",
        r"D:\ends in backslashes\\",
        r"\\testnas.local\share",
        r"\\testnas.local\share\",
        r"C:\--open",
        r"C:\100% & ^caret; 'quotes' $(x) `y`",
        r"C:\árvíztűrő\日本語\🦀",
        "C:\\tab\there",
        // No Windows file system allows a quote in a name, but a namespace extension's own
        // items might carry one, and it must not open a second argument.
        "C:\\a\" --task settings \"b",
        "C:\\a\\\"",
        "\"",
    ] {
        assert_round_trips(&[units(path)]);
    }
}

#[test]
fn a_path_that_isnt_valid_unicode_keeps_its_units() {
    let mut path = units(r"C:\lone ");
    path.push(0xD800);
    assert_round_trips(&[path]);
}

#[test]
fn each_chosen_folder_gets_its_own_flag_in_order() {
    assert_round_trips(&[units(r"C:\a b\"), units(r"D:\"), units(r"C:\c")]);
}

#[test]
fn nothing_to_open_is_no_command_line() {
    assert_eq!(command_line(&units(EXE), &[]), None);
    assert_eq!(command_line(&units(EXE), &[Vec::new()]), None);
}

/// A NUL would end the line there and cut the path to another one.
#[test]
fn a_path_holding_a_nul_is_left_out() {
    let mut cut = units(r"C:\Windows");
    cut.push(0);
    cut.extend(units("x"));
    let ok = units(r"C:\ok");
    let line = command_line(&units(EXE), &[cut, ok.clone()]).unwrap();
    assert_eq!(arguments(&line), expected(&[ok]));
}

#[test]
fn folders_past_the_cap_are_left_out() {
    let paths: Vec<_> = (0..MAX_PATHS + 5).map(|n| units(&format!(r"C:\{n}"))).collect();
    let line = command_line(&units(EXE), &paths).unwrap();
    assert_eq!(arguments(&line), expected(&paths[..MAX_PATHS]));
}

/// `CreateProcessW` takes 32,767 units, the NUL included.
#[test]
fn the_longest_path_that_fits_goes_through_whole_and_one_unit_more_is_left_out() {
    const LIMIT: usize = 32_767;
    let around = command_line(&units(EXE), &[units("x")]).unwrap().len() - 1;
    let longest = vec![u16::from(b'x'); LIMIT - around];
    let line = command_line(&units(EXE), std::slice::from_ref(&longest)).unwrap();
    assert_eq!(line.len(), LIMIT);
    assert_eq!(arguments(&line), expected(std::slice::from_ref(&longest)));

    let mut too_long = longest;
    too_long.push(u16::from(b'x'));
    assert_eq!(command_line(&units(EXE), std::slice::from_ref(&too_long)), None);
    // A shorter one after it still opens.
    let short = units(r"C:\short");
    let line = command_line(&units(EXE), &[too_long, short.clone()]).unwrap();
    assert_eq!(arguments(&line), expected(&[short]));
}

/// The quoting itself can push a path over: each trailing backslash is written twice.
#[test]
fn the_limit_counts_the_quoting() {
    let path = vec![u16::from(b'\\'); 20_000];
    assert_eq!(command_line(&units(EXE), &[path]), None);
}
