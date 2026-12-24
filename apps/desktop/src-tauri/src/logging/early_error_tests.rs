//! An error logged while the app is still starting: nothing listens for errors yet, and the log
//! has to hold it all the same.

use log::Level;

use super::BACKTRACE_TARGET;
use crate::test_support::capture_logs;

/// ❗ Nothing here connects a listener, and nextest gives the test its own process, so nothing
/// else did either.
#[test]
fn an_error_logged_before_anything_listens_still_reaches_the_log() {
    let ((), logs) = capture_logs(|| crate::log_error!(target: "early", "couldn't open {}", "test_folder_1"));

    let written: Vec<(Level, &str)> = logs.iter().map(|line| (line.level, line.target.as_str())).collect();
    assert_eq!(written, [(Level::Error, "early"), (Level::Debug, BACKTRACE_TARGET)]);
    assert_eq!(logs[0].message, "couldn't open test_folder_1");
    assert!(
        logs[1]
            .message
            .starts_with("Backtrace for [early] couldn't open test_folder_1:\n"),
        "{}",
        logs[1].message
    );
}

#[test]
fn an_early_error_without_a_target_carries_its_module() {
    let ((), logs) = capture_logs(|| crate::log_error!("too early"));

    assert_eq!(logs[0].target, module_path!());
    assert_eq!(logs[0].message, "too early");
}
