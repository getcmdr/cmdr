//! The stack a panic report carries: who names its frames, and what leads when nobody can.
//!
//! ❌ Nothing here may panic: it runs inside the panic hook.

use super::platform;

/// The panicking thread's frames, by name wherever a name is to be had.
pub(super) fn of_this_panic(info: &std::panic::PanicHookInfo<'_>) -> Vec<String> {
    // `std` names frames from the executable FILE, which is stripped in a shipped Mac app, and which
    // an update may have replaced under us.
    let frames = crate::own_frames::frames_std_cannot_name().unwrap_or_else(|| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        prefer_named_frames(
            parse_backtrace_frames(&backtrace.to_string()),
            platform::module_backtrace_frames,
        )
    });
    lead_with_the_place(frames, info.location().map(|at| (at.file(), at.line())))
}

/// The std backtrace when it names our code, else the platform's `module+0xoffset` walk.
///
/// A shipped Windows binary has no PDB beside it, so std can name only the Windows DLLs' exports
/// and every frame of ours reads `<unknown>`, which no build's symbols can resolve later. The
/// module-relative walk can be resolved against that release's PDB. A build that does name our
/// frames (any Unix build, a Windows dev build) keeps its std backtrace.
pub(super) fn prefer_named_frames(
    frames: Vec<String>,
    module_frames: impl FnOnce() -> Option<Vec<String>>,
) -> Vec<String> {
    if names_our_code(&frames) {
        return frames;
    }
    module_frames().filter(|walk| !walk.is_empty()).unwrap_or(frames)
}

fn names_our_code(frames: &[String]) -> bool {
    frames
        .iter()
        .any(|frame| frame.contains("cmdr_lib::") || frame.contains("cmdr::"))
}

/// Puts the panic's source file and line in front of a stack where nothing of ours has a name (a
/// stripped build whose symbol file is missing or damaged, a shipped Windows build). The server groups
/// a panic by its first `cmdr_lib::` frame, and without one every such panic reads `unknown`.
///
/// Only for a place in our source tree, as in `ErrorSignature::of_panic`: a dependency's is an
/// absolute path on the computer that built Cmdr.
fn lead_with_the_place(mut frames: Vec<String>, place: Option<(&str, u32)>) -> Vec<String> {
    if names_our_code(&frames) {
        return frames;
    }
    if let Some((file, line)) = place {
        // `::` between the parts, like any frame: with slashes the redactor would take it for a path.
        let file = file.replace(['/', '\\'], "::");
        if file.starts_with("apps::") || file.starts_with("crates::") {
            frames.insert(0, format!("cmdr_lib::panicked_at::{file}:{line}"));
        }
    }
    frames
}

fn parse_backtrace_frames(backtrace_str: &str) -> Vec<String> {
    // Each frame line from std::backtrace looks like:
    //   0: std::backtrace::Backtrace::create
    //   1: cmdr_lib::crash_reporter::build_panic_report
    // We keep the function name part, stripping the frame number prefix.
    backtrace_str
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            // Skip empty lines and lines that are just addresses or "at ..." source locations
            if trimmed.is_empty() || trimmed.starts_with("at ") {
                return None;
            }
            // Strip leading frame number: "  12: some::function" -> "some::function"
            if let Some(idx) = trimmed.find(": ") {
                let prefix = &trimmed[..idx];
                if prefix.trim().chars().all(|c| c.is_ascii_digit()) {
                    return Some(trimmed[idx + 2..].to_string());
                }
            }
            Some(trimmed.to_string())
        })
        .collect()
}

#[cfg(test)]
#[path = "panic_frames_tests.rs"]
mod tests;
