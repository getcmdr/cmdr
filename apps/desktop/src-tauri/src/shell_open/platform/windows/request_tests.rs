use super::*;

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

#[test]
fn absolute_windows_paths_stay_as_explorer_spelled_them() {
    let given = [r"C:\Users\test_user_1", r"C:\", r"\\testnas.local\share\x"];
    let (paths, refused) = reveal_paths(&given.map(ToString::to_string));
    let kept: Vec<&str> = paths.iter().filter_map(|path| path.to_str()).collect();
    assert_eq!(kept, given);
    assert_eq!(refused, 0);
}

#[test]
fn reveal_paths_drop_what_isnt_an_absolute_windows_path() {
    let (paths, refused) = reveal_paths(&[
        "relative".to_string(),
        "C:drive-relative".to_string(),
        r"\\.\PhysicalDrive0".to_string(),
        r"D:\ok".to_string(),
    ]);
    assert_eq!(paths, vec![PathBuf::from(r"D:\ok")]);
    assert_eq!(refused, 3);
}

/// The task ids are the menu's: a renamed command would silently stop the jump list.
#[test]
fn task_command_ids_are_the_menus() {
    for task in JumpTask::ALL {
        assert!(
            cmdr_menu::ids::command_id_to_menu_id(task.command_id()).is_some(),
            "{} isn't a menu command",
            task.command_id()
        );
    }
}

/// The Store build's Explorer handler is a DLL of its own, so it spells the flag and the cap
/// itself. A drift would open nothing, or fewer folders than it handed over.
#[test]
fn the_explorer_handler_speaks_this_command_line() {
    assert_eq!(cmdr_explorer_command::OPEN_FLAG, OPEN_FLAG);
    assert_eq!(cmdr_explorer_command::MAX_PATHS, MAX_PATHS);
}
