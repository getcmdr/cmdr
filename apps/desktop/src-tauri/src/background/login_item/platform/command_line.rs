//! The command line a Windows Run value or a Linux `Exec=` starts: the program, quoted, then
//! `--background` (`cmdr_cli::launch_mode::BACKGROUND_ARG`).

use cmdr_cli::launch_mode::BACKGROUND_ARG;

/// The program, double-quoted, then [`BACKGROUND_ARG`]. Quoting follows the desktop entry spec:
/// `"`, `` ` ``, `$`, and `\` escaped with a backslash. Windows takes a backslash literally, so
/// it passes `escape_backslashes: false` (none of the other three can be in a Windows path).
pub(crate) fn command_line(program: &str, escape_backslashes: bool) -> String {
    let mut quoted = String::with_capacity(program.len() + 2);
    for c in program.chars() {
        match c {
            '"' | '`' | '$' => {
                quoted.push('\\');
                quoted.push(c);
            }
            '\\' if escape_backslashes => quoted.push_str("\\\\"),
            _ => quoted.push(c),
        }
    }
    format!("\"{quoted}\" {BACKGROUND_ARG}")
}

/// The Linux autostart entry for `program`.
#[cfg_attr(
    target_os = "windows",
    allow(dead_code, reason = "only the Linux arm writes an autostart entry")
)]
pub(crate) fn desktop_entry(program: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Cmdr\nExec={}\nIcon=cmdr\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        command_line(program, true)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_path_is_quoted_and_asks_for_no_window() {
        assert_eq!(
            command_line("/opt/test_cmdr/cmdr", true),
            "\"/opt/test_cmdr/cmdr\" --background"
        );
    }

    #[test]
    fn the_desktop_entry_escapes_what_its_spec_reserves() {
        assert_eq!(
            command_line("/home/test_user_1/My \"Apps\"/$cmdr\\x", true),
            "\"/home/test_user_1/My \\\"Apps\\\"/\\$cmdr\\\\x\" --background"
        );
    }

    #[test]
    fn a_windows_path_keeps_its_backslashes() {
        assert_eq!(
            command_line("C:\\Program Files\\Cmdr\\Cmdr.exe", false),
            "\"C:\\Program Files\\Cmdr\\Cmdr.exe\" --background"
        );
    }

    #[test]
    fn the_desktop_entry_starts_cmdr_in_the_background() {
        let entry = desktop_entry("/opt/test_cmdr/cmdr");
        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(entry.contains("\nExec=\"/opt/test_cmdr/cmdr\" --background\n"));
        assert!(entry.contains("\nType=Application\n"));
    }
}
