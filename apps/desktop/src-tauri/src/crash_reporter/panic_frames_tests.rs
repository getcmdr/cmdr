//! Which names a panic's stack ends up with.

use super::*;
use crate::redact;

#[test]
fn parse_backtrace_frames_extracts_function_names() {
    let backtrace = "   0: std::backtrace::Backtrace::create\n\
                       at /rustc/abc123/library/std/src/backtrace.rs:100\n\
                       1: cmdr_lib::crash_reporter::build_panic_report\n\
                       at src/crash_reporter/mod.rs:50\n\
                       2: std::panicking::rust_panic_with_hook\n";
    let frames = parse_backtrace_frames(backtrace);
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0], "std::backtrace::Backtrace::create");
    assert_eq!(frames[1], "cmdr_lib::crash_reporter::build_panic_report");
    assert_eq!(frames[2], "std::panicking::rust_panic_with_hook");
}

#[test]
fn a_stack_without_our_names_leads_with_the_panics_place() {
    let bare = vec!["Cmdr+0x1a2b".to_string(), "abort".to_string()];
    let place = Some(("crates/cmdr-index/src/scan/mod.rs", 12));
    let led = lead_with_the_place(bare.clone(), place);
    assert_eq!(
        led[0],
        "cmdr_lib::panicked_at::crates::cmdr-index::src::scan::mod.rs:12"
    );
    assert_eq!(led[1..], bare);
    // Delivery redacts every frame, and this one has to come out whole to group by.
    assert_eq!(redact::redact_line(&led[0]), led[0]);

    let named = vec!["cmdr_lib::run".to_string()];
    assert_eq!(lead_with_the_place(named.clone(), place), named);
    let dependency = Some(("/Users/test_user_1/.cargo/registry/src/x/serde/src/lib.rs", 1));
    assert_eq!(lead_with_the_place(bare.clone(), dependency), bare);
    assert_eq!(lead_with_the_place(bare.clone(), None), bare);
}
