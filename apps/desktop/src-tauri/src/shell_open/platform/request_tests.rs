use super::super::wire::{Launch, MAX_MESSAGE_BYTES, encode};
use super::*;
use crate::settings_link::parse::{LinkRefusal, parse_settings_link};

fn args(list: &[&str]) -> Vec<OsString> {
    std::iter::once("Cmdr.exe")
        .chain(list.iter().copied())
        .map(Into::into)
        .collect()
}

#[test]
fn a_plain_launch_asks_for_a_raise() {
    assert_eq!(request_from_args(args(&[])), ShellRequest::Raise);
    assert_eq!(request_from_args(args(&["--something-else"])), ShellRequest::Raise);
}

#[test]
fn the_explorer_verb_opens_its_folder() {
    assert_eq!(
        request_from_args(args(&["--open", r"C:\Users\test_user_1\My docs"])),
        ShellRequest::Open {
            paths: vec![r"C:\Users\test_user_1\My docs".to_string()]
        }
    );
}

/// `"%1"` on a drive is `"C:\"`, which the C runtime reads as `C:"` (an escaped quote).
#[test]
fn a_drive_root_survives_the_c_runtimes_quote_rule() {
    assert_eq!(
        request_from_args(args(&["--open", "C:\""])),
        ShellRequest::Open {
            paths: vec![r"C:\".to_string()]
        }
    );
}

#[test]
fn paths_win_over_a_task_and_repeat() {
    assert_eq!(
        request_from_args(args(&["--task", "settings", "--open", r"C:\a", "--open", r"D:\b"])),
        ShellRequest::Open {
            paths: vec![r"C:\a".to_string(), r"D:\b".to_string()]
        }
    );
}

#[test]
fn a_task_runs_by_its_spelling() {
    for task in JumpTask::ALL {
        assert_eq!(
            request_from_args(args(&["--task", task.arg()])),
            ShellRequest::Task { task }
        );
    }
    assert_eq!(request_from_args(args(&["--task", "format-c"])), ShellRequest::Raise);
}

#[test]
fn a_flag_with_no_value_is_skipped() {
    assert_eq!(request_from_args(args(&["--open"])), ShellRequest::Raise);
    assert_eq!(request_from_args(args(&["--open", ""])), ShellRequest::Raise);
    assert_eq!(request_from_args(args(&["--task"])), ShellRequest::Raise);
}

#[test]
fn the_path_count_is_capped() {
    let mut list = Vec::new();
    for _ in 0..(MAX_PATHS + 5) {
        list.extend(["--open", r"C:\a"]);
    }
    let ShellRequest::Open { paths } = request_from_args(args(&list)) else {
        panic!("expected an open");
    };
    assert_eq!(paths.len(), MAX_PATHS);
}

/// What a launch from Windows' `cmdr` key asks for: Windows pastes the link into the command line
/// text, quotes and all, and the C runtime splits the result.
fn launched_with_link(link: &str) -> ShellRequest {
    let line = format!(r#""C:\Program Files\Cmdr\Cmdr.exe" {LINK_FLAG} "{link}""#);
    request_from_args(split_like_the_c_runtime(&line).into_iter().map(Into::into))
}

fn link(text: &str) -> ShellRequest {
    ShellRequest::Link { link: text.to_string() }
}

#[test]
fn a_link_travels_raw() {
    for text in [
        "cmdr://settings",
        "cmdr://settings/indexing/drive-indexing/indexing.askForEachDrive",
        "cmdr://settings/a page/%22%20--open/a.b?x=1#y",
        "cmdr-cli://open?path=C:\\x",
        "not a link",
    ] {
        assert_eq!(request_from_args(args(&[LINK_FLAG, text])), link(text));
        assert_eq!(launched_with_link(text), link(text));
    }
}

/// ❗ The one that matters: a web page writes this text, and nothing it can write may become a
/// path, a task, or a flag. What the split leaves over goes to the link parser, which refuses it.
#[test]
fn a_hostile_link_is_never_read_as_anything_else() {
    for hostile in [
        r#"cmdr://settings/a.b" --open "C:\Windows"#,
        r#"cmdr://settings/a.b" --open C:\Windows --task "settings"#,
        r#"cmdr://settings/a.b" --task latest-download ""#,
        r#"cmdr://settings/a.b" --background ""#,
        r#"" --open "C:\Windows"#,
        r#"" --open C:\Windows ""#,
        r#"" "" --task settings ""#,
        r#"--open" "C:\Windows"#,
        r#"cmdr://settings/a.b\" --open "C:\Windows"#,
        r#"cmdr://settings/a.b\\" --open "C:\Windows"#,
        "cmdr://settings/a.b\\",
        "cmdr://settings/a.b\"\t--open\tC:\\Windows",
        "cmdr://settings/a.b\n--open\nC:\\Windows",
    ] {
        let ShellRequest::Link { link } = launched_with_link(hostile) else {
            panic!("{hostile} was read as something other than a link");
        };
        let parsed = parse_settings_link(&link);
        assert!(parsed.is_err(), "{hostile} passed the link parser as {parsed:?}");
    }
}

/// A second link behind a quote is still only a link, and can only show Settings.
#[test]
fn a_link_inside_a_link_is_a_link() {
    let hostile = r#"cmdr://settings/a.b" --link "cmdr://settings/c.d"#;
    assert_eq!(
        launched_with_link(hostile),
        link("cmdr://settings/a.b --link cmdr://settings/c.d")
    );
}

/// The same split, handed over as ready-made arguments: every flag, after the link's.
#[test]
fn no_argument_after_the_link_flag_is_a_flag() {
    for flag in [OPEN_FLAG, TASK_FLAG, LINK_FLAG, BACKGROUND_ARG] {
        assert_eq!(request_from_args(args(&[LINK_FLAG, flag])), link(flag));
        assert_eq!(
            request_from_args(args(&[LINK_FLAG, "cmdr://settings", flag, "settings"])),
            link(&["cmdr://settings", flag, "settings"].join(" "))
        );
    }
}

/// A Linux launcher drops `%u` when there's no link to open, so this is a click on the icon.
#[test]
fn a_link_flag_with_no_link_is_a_plain_launch() {
    assert_eq!(request_from_args(args(&[LINK_FLAG])), ShellRequest::Raise);
    assert_eq!(request_from_args(args(&[LINK_FLAG, ""])), ShellRequest::Raise);
}

#[test]
fn an_endless_link_fits_the_message_and_is_still_refused() {
    for filler in ["a", "\u{1}", "🙂"] {
        let endless = format!("cmdr://settings/{}", filler.repeat(60_000));
        let request = request_from_args(args(&[LINK_FLAG, &endless]));
        let ShellRequest::Link { link } = &request else {
            panic!("expected a link");
        };
        assert_eq!(parse_settings_link(link), Err(LinkRefusal::TooLong));
        assert!(encode(&Launch::from(request)).len() <= MAX_MESSAGE_BYTES);
    }
}

#[test]
fn a_windowless_launch_asks_for_nothing_unless_it_names_something() {
    assert_eq!(request_from_args(args(&[BACKGROUND_ARG])), ShellRequest::Background);
    assert_eq!(
        request_from_args(args(&[BACKGROUND_ARG, "--task", "settings"])),
        ShellRequest::Task {
            task: JumpTask::Settings
        }
    );
}

/// The Store build's Explorer handler is a DLL of its own, so it spells the flag and the cap
/// itself. A drift would open nothing, or fewer folders than it handed over.
#[test]
fn the_explorer_handler_speaks_this_command_line() {
    assert_eq!(cmdr_explorer_command::OPEN_FLAG, OPEN_FLAG);
    assert_eq!(cmdr_explorer_command::MAX_PATHS, MAX_PATHS);
}

/// The C runtime's rules (which Rust's `args_os` follow): 2n backslashes before a quote
/// are n backslashes and the quote toggles; elsewhere backslashes are literal.
pub(in super::super) fn split_like_the_c_runtime(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_arg = false;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                let start = i;
                while i < chars.len() && chars[i] == '\\' {
                    i += 1;
                }
                let count = i - start;
                if i < chars.len() && chars[i] == '"' {
                    current.push_str(&"\\".repeat(count / 2));
                    if count % 2 == 1 {
                        current.push('"');
                        i += 1;
                    }
                } else {
                    current.push_str(&"\\".repeat(count));
                }
                has_arg = true;
                continue;
            }
            '"' => {
                in_quotes = !in_quotes;
                has_arg = true;
            }
            ' ' if !in_quotes => {
                if has_arg {
                    args.push(std::mem::take(&mut current));
                    has_arg = false;
                }
            }
            c => {
                current.push(c);
                has_arg = true;
            }
        }
        i += 1;
    }
    if has_arg {
        args.push(current);
    }
    args
}
