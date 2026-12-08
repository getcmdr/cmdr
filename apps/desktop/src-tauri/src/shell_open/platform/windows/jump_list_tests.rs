use std::ffi::OsString;

use super::super::request::{ShellRequest, request_from_args};
use super::*;

fn label(key: &str) -> String {
    format!("<{key}>")
}

fn recents(list: &[&str]) -> Vec<String> {
    list.iter().map(ToString::to_string).collect()
}

/// What `Cmdr.exe` reads back from an item's argument line, split the C runtime's way.
fn read_back(arguments: &str) -> ShellRequest {
    let mut args = vec![OsString::from("Cmdr.exe")];
    args.extend(split_like_the_c_runtime(arguments).into_iter().map(Into::into));
    request_from_args(args)
}

/// The C runtime's rules, for the shapes a jump list writes: 2n backslashes before a quote
/// are n backslashes and the quote toggles; elsewhere backslashes are literal.
fn split_like_the_c_runtime(line: &str) -> Vec<String> {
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

#[test]
fn recents_become_rows_that_open_them() {
    let list = build(
        &recents(&["C:/Users/test_user_1/My docs", "C:/", "//testnas.local/share/x"]),
        &label,
    );
    let titles: Vec<&str> = list.recent.iter().map(|item| item.title.as_str()).collect();
    assert_eq!(titles, ["My docs", r"C:\", "x"]);
    assert_eq!(list.recent[0].tooltip, r"C:\Users\test_user_1\My docs");
    for item in &list.recent {
        assert_eq!(
            read_back(&item.arguments),
            ShellRequest::Open {
                paths: vec![item.tooltip.clone()]
            },
            "{}",
            item.arguments
        );
    }
}

#[test]
fn a_share_root_reads_whole() {
    let list = build(&recents(&["//testnas.local/share"]), &label);
    assert_eq!(list.recent[0].title, r"\\testnas.local\share");
}

#[test]
fn what_a_shell_link_cant_name_is_left_out() {
    let list = build(
        &recents(&["smb://testnas.local/share/x", "/Users/test_user_1", "C:/dup.", "C:/ok"]),
        &label,
    );
    let titles: Vec<&str> = list.recent.iter().map(|item| item.title.as_str()).collect();
    assert_eq!(titles, ["ok"]);
}

#[test]
fn the_category_is_capped() {
    let many: Vec<String> = (0..(MAX_RECENT_ITEMS + 3)).map(|i| format!("C:/dir{i}")).collect();
    assert_eq!(build(&many, &label).recent.len(), MAX_RECENT_ITEMS);
}

#[test]
fn tasks_run_their_command_and_read_like_the_menu() {
    let list = build(&[], &label);
    assert_eq!(list.recent_title, format!("<{RECENT_TITLE_KEY}>"));
    let tasks: Vec<ShellRequest> = list.tasks.iter().map(|item| read_back(&item.arguments)).collect();
    assert_eq!(
        tasks,
        JumpTask::ALL
            .into_iter()
            .map(|task| ShellRequest::Task { task })
            .collect::<Vec<_>>()
    );
    assert_eq!(list.tasks[0].title, format!("<{}>", JumpTask::ALL[0].label_key()));
}

/// Every label is a real catalog key: `menu_t` answers an unknown key with the key itself.
#[test]
fn every_label_is_in_the_catalog() {
    for key in JumpTask::ALL
        .iter()
        .map(|task| task.label_key())
        .chain([RECENT_TITLE_KEY])
    {
        assert_ne!(crate::intl::menu_t(key), key, "{key} isn't in the native strings");
    }
}

#[test]
fn removed_items_are_left_out_so_the_category_is_accepted() {
    let list = build(&recents(&["C:/a", "C:/b"]), &label);
    let removed = vec![list.recent[0].arguments.clone()];
    let list = without_removed(list, &removed);
    let titles: Vec<&str> = list.recent.iter().map(|item| item.title.as_str()).collect();
    assert_eq!(titles, ["b"]);
}
