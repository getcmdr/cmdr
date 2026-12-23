//! The command line `Cmdr.exe` starts with, in UTF-16 units: a Windows path may hold units that
//! aren't valid Unicode, so nothing here goes through `String`.

/// Show the path that follows. The app reads it in `shell_open/platform/windows/request.rs`,
/// whose tests hold the two spellings together.
pub const OPEN_FLAG: &str = "--open";

/// The most folders one click hands over, the cap the app reads up to. A pane holds fewer tabs
/// than this, and the app says so when it leaves some out.
pub const MAX_PATHS: usize = 64;

/// `CreateProcessW`'s limit for the whole line, its closing NUL included.
const MAX_UNITS: usize = 32_767;

const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;
const SPACE: u16 = b' ' as u16;

/// `"<exe>" --open "<path>" --open "<path>"…`, NUL-terminated, for the first [`MAX_PATHS`] of
/// `paths` in order. A path that can't be passed whole (it holds a NUL, or the line would outgrow
/// what Windows takes) is left out, never cut. `None` when that leaves nothing to open.
pub fn command_line(exe: &[u16], paths: &[Vec<u16>]) -> Option<Vec<u16>> {
    let mut line = vec![QUOTE];
    line.extend_from_slice(exe);
    line.push(QUOTE);
    let program_only = line.len();
    for path in paths.iter().take(MAX_PATHS) {
        if path.is_empty() || path.contains(&0) {
            continue;
        }
        let before = line.len();
        line.push(SPACE);
        line.extend(OPEN_FLAG.encode_utf16());
        line.push(SPACE);
        push_quoted(&mut line, path);
        // One unit stays free for the NUL.
        if line.len() >= MAX_UNITS {
            line.truncate(before);
        }
    }
    if line.len() == program_only {
        return None;
    }
    line.push(0);
    Some(line)
}

/// Appends `argument` in quotes, so the C runtime's rules read back exactly its units: a run of
/// backslashes is literal unless a quote follows, where each one is written twice; a quote is
/// written `\"`. The run before the closing quote is what a drive root (`C:\`) hits.
fn push_quoted(line: &mut Vec<u16>, argument: &[u16]) {
    line.push(QUOTE);
    let mut backslashes = 0;
    for &unit in argument {
        if unit == QUOTE {
            line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
        }
        backslashes = if unit == BACKSLASH { backslashes + 1 } else { 0 };
        line.push(unit);
    }
    line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
    line.push(QUOTE);
}

#[cfg(test)]
#[path = "command_line_tests.rs"]
mod tests;
