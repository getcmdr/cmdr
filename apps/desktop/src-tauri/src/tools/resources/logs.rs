//! The `cmdr://logs` resource builder.
//!
//! Tails the live `cmdr.log` file, applying `since` / `filter` / `limit`
//! selection and mandatory per-line PII redaction. See the resource entry in
//! [`super::get_all_resources`] for the query syntax.

use crate::tools::from_app::from_app;
use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::{ResourceError, parse_query};
use crate::tools::sensitive::{Protected, note_refusal, refuse_private_key_text};
use cmdr_agent_tools::ContentTool;

/// Options parsed from a `cmdr://logs?...` URI.
#[derive(Debug, Clone, Default)]
pub struct LogOptions {
    /// Drop lines whose ISO-8601 timestamp is `<=` this value. Lines without a
    /// recognizable timestamp prefix are kept (better to surface noise than to
    /// silently drop a panic line that didn't fit the usual prefix).
    pub since_iso: Option<String>,
    /// Case-sensitive substring filter, matched against the REDACTED line (what the caller gets
    /// back), so a raw path or name matches nothing.
    pub filter: Option<String>,
    /// Max lines to return. Defaults to 100, clamped to 1000.
    pub limit: usize,
}

pub const LOG_DEFAULT_LIMIT: usize = 100;
pub const LOG_MAX_LIMIT: usize = 1000;
/// How far back from end-of-file to read. 5 MB easily covers the most recent
/// few thousand lines on a busy session, without slurping the whole rotated
/// log (up to 50 MB per file).
pub const LOG_TAIL_WINDOW_BYTES: u64 = 5 * 1024 * 1024;

pub fn parse_log_options(query: Option<&str>) -> LogOptions {
    let q = parse_query(query);
    let since_iso = q.get("since").cloned().filter(|s| !s.is_empty());
    let filter = q.get("filter").cloned().filter(|s| !s.is_empty());
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(LOG_DEFAULT_LIMIT)
        .clamp(1, LOG_MAX_LIMIT);
    LogOptions {
        since_iso,
        filter,
        limit,
    }
}

/// Read the tail of the live `cmdr.log`, respecting `since` / `filter` / `limit`.
///
/// Reads up to [`LOG_TAIL_WINDOW_BYTES`] from the end of the file (5 MB), which
/// fits several thousand lines on a normal session — way more than the default
/// limit of 100. If the user passes a `since` older than the start of the
/// window, lines beyond the window are silently dropped; we keep the read
/// bounded so a 50 MB rotated log doesn't blow up MCP memory.
pub fn read_log_tail(opts: &LogOptions) -> Result<String, ResourceError> {
    use std::io::{Read, Seek, SeekFrom};

    let unavailable = |what: String| ResourceError::Unavailable(what);
    let log_dir =
        (from_app().logs.dir)().ok_or_else(|| unavailable("Log directory is not configured yet".to_string()))?;
    let log_path = log_dir.join("cmdr.log");

    let mut file =
        std::fs::File::open(&log_path).map_err(|e| unavailable(format!("Can't open {}: {}", log_path.display(), e)))?;
    let file_size = file
        .metadata()
        .map_err(|e| unavailable(format!("Can't stat {}: {}", log_path.display(), e)))?
        .len();

    let window = LOG_TAIL_WINDOW_BYTES.min(file_size);
    let start_pos = file_size.saturating_sub(window);
    file.seek(SeekFrom::Start(start_pos))
        .map_err(|e| unavailable(format!("Can't seek log file: {}", e)))?;
    let mut buf = Vec::with_capacity(window as usize);
    file.read_to_end(&mut buf)
        .map_err(|e| unavailable(format!("Can't read log file: {}", e)))?;
    // Drop a possibly-partial leading line so the first surviving line is
    // structurally intact. Only do this if we didn't read from byte 0.
    let text = String::from_utf8_lossy(&buf);
    log_lines_of_window(&text, start_pos != 0, opts).map_err(|reason| {
        note_refusal(ContentTool::CmdrLogs, reason);
        ResourceError::Protected(reason)
    })
}

/// [`select_log_lines`] behind the private-key check, which reads the WHOLE window: a `limit`, a
/// `since`, or a `filter` could otherwise pick a key's body and leave its armor behind, and a key is
/// no less a key once redaction has passed over it. A hit refuses every line until the log moves on.
pub fn log_lines_of_window(text: &str, skip_partial_first: bool, opts: &LogOptions) -> Result<String, Protected> {
    refuse_private_key_text(text)?;
    Ok(select_log_lines(text, skip_partial_first, opts))
}

/// Apply the `since` / `filter` / `limit` selection and per-line redaction to a
/// raw log-tail chunk, returning the joined, oldest-first result.
///
/// `skip_partial_first` is `false` when the chunk starts at byte 0 (the whole
/// file fit in the window, so the first line is intact) and `true` otherwise
/// (we read mid-file, so the leading line may be truncated).
///
/// **Redaction is mandatory.** A loopback caller without filesystem read shouldn't be able
/// to exfiltrate home paths, remote references, emails, or device names through `cmdr://logs`.
/// Unsalted `redact_line` runs the report policy with bare tokens. ❗ The filter reads the
/// redacted line too: matching the raw one would let a caller probe whether a path is in the log
/// by watching the line count. So the walk goes newest-first and stops at `limit` matches rather
/// than redacting the whole window. Pure (no I/O), so it's unit-testable.
pub fn select_log_lines(text: &str, skip_partial_first: bool, opts: &LogOptions) -> String {
    let mut lines: Vec<&str> = if skip_partial_first {
        text.lines().skip(1).collect()
    } else {
        text.lines().collect()
    };

    if let Some(since) = opts.since_iso.as_deref() {
        lines.retain(|line| line_timestamp_passes_since(line, since));
    }

    let mut picked: Vec<String> = Vec::with_capacity(opts.limit.min(lines.len()));
    for line in lines.iter().rev() {
        if picked.len() == opts.limit {
            break;
        }
        let redacted = (from_app().logs.redact_line)(line);
        let redacted = without_folders(&redacted);
        if opts.filter.as_deref().is_none_or(|filter| redacted.contains(filter)) {
            picked.push(redacted.into_owned());
        }
    }
    picked.reverse();
    picked.join("\n")
}

/// A redacted line with every path that ends at a folder as a bare `<dir>`, and the count of a listing it
/// tells about rounded. Opening a folder in a pane logs its path and how many items it holds, so either
/// would let an agent count and date someone's visits to it (`docs/security.md` § Folder-importance visit
/// signal).
///
/// ❗ The WHOLE path goes, ❌ never only a name the redactor kept (`$HOME/Documents`): `/Volumes/<volume>` is
/// the one connected drive, and `$HOME/Library/CloudStorage/<dir>` the one cloud folder. And it goes by the
/// path's shape, ❌ never by which code wrote the line, so a new line about an opened folder is covered. A
/// path that ends at a file keeps its folders.
pub(super) fn without_folders(redacted: &str) -> Cow<'_, str> {
    static PATH: LazyLock<Regex> = LazyLock::new(|| {
        // A segment is the redactor's token, or one of the few names it keeps, two of them with a space.
        let segment = r#"(?:Application\x20Support|Mobile\x20Documents|<[^<>]*>|[^\s/\\"'`“”‘’<>()\[\]{},;:|])+"#;
        let below = format!(r"(?:[/\\]+(?:{segment})?)");
        Regex::new(&format!(
            r"(?x)
            (?P<scheme>[A-Za-z][A-Za-z0-9+.\-]*)://(?P<authority>(?:<[^<>]*>|[^\s/\\<>()'\x22`,;])*)(?P<tail>{below}*)
            | (?P<drive>[A-Za-z]:)?(?P<path>(?:\$HOME|~|<dir>)?{below}+|\$HOME|~)"
        ))
        .expect("a valid pattern")
    });
    static COUNT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bentries=(\d+)").expect("a valid pattern"));

    let mut hid_one = false;
    let hidden = PATH.replace_all(redacted, |found: &Captures<'_>| {
        let whole = &found[0];
        let start = found.get(0).map_or(0, |whole| whole.start());
        let (before, after) = (&redacted[..start], &redacted[start + whole.len()..]);
        let shown = match (found.name("scheme"), found.name("tail"), found.name("path")) {
            (Some(scheme), Some(tail), _) => folder_url(scheme.as_str(), &found["authority"], tail.as_str()),
            // A tilde that starts a number or a word (`~1,000`) is no home.
            (_, _, Some(path)) if path.as_str() == "~" && after.starts_with(char::is_alphanumeric) => None,
            (_, _, Some(path)) => folder_path(before, found.name("drive").map(|drive| drive.as_str()), path.as_str()),
            _ => None,
        };
        hid_one |= shown.is_some();
        shown.unwrap_or_else(|| whole.to_string())
    });
    if !hid_one {
        return hidden;
    }
    Cow::Owned(
        COUNT
            .replace_all(&hidden, |found: &Captures<'_>| {
                let digits = found[1].trim_start_matches('0');
                match digits.len() {
                    0 => "entries=0".to_string(),
                    length => format!("entries=~1{}", "0".repeat(length - 1)),
                }
            })
            .into_owned(),
    )
}

/// What stands in for a local path, `None` to leave it: it ends at a file, or it's no path.
fn folder_path(before: &str, drive: Option<&str>, path: &str) -> Option<String> {
    let glued = |text: &str| {
        let arrow = text.ends_with("->") || text.ends_with("=>");
        !arrow && text.ends_with(|c: char| c.is_alphanumeric() || "_.>$~%@-".contains(c))
    };
    // `root:/x`: a label, and the `t:` before the slash is no drive.
    let (label, drive) = match drive {
        Some(letter) if glued(before) => (letter, None),
        drive => ("", drive),
    };
    if label.is_empty() && glued(before) {
        return None;
    }
    let (folder, dots) = ending_folder(path)?;
    if drive.is_none() && matches!(folder, "" | "~") {
        // The root itself or home, unless it's a slash or a tilde in a sentence (`3 / 10`, `~ 5`).
        let labeled = !label.is_empty() || before.trim_end().ends_with(':');
        if !labeled && (before.is_empty() || before.ends_with(char::is_whitespace)) {
            return None;
        }
    }
    Some(format!("{label}<dir>{dots}"))
}

/// What stands in for the address of a folder on a server, `None` to leave it: a file's, a server's own,
/// or a web address, which is no folder someone opens and names nothing after the redactor.
fn folder_url(scheme: &str, authority: &str, tail: &str) -> Option<String> {
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    // `file://` has no server, so what follows is a path (`file://$HOME/Documents`).
    let path = if tail.is_empty() && authority.starts_with('$') {
        authority
    } else {
        tail
    };
    if path.is_empty() {
        return None;
    }
    let (_, dots) = ending_folder(path)?;
    Some(format!("{scheme}://<dir>{dots}"))
}

/// The folder `path` ends at, without its trailing separators, and the full stops of the sentence it
/// closes. `None` when it ends at a file: the redactor's `<file>`, or a name with a dot in it.
fn ending_folder(path: &str) -> Option<(&str, &str)> {
    let bare = path.trim_end_matches('.');
    let dots = &path[bare.len()..];
    let folder = bare.trim_end_matches(['/', '\\']);
    let last = folder.rsplit(['/', '\\']).next().unwrap_or_default();
    let file = last.starts_with("<file")
        || last == ".DS_Store"
        || last == ".localized"
        || last.get(1..).is_some_and(|rest| rest.contains('.'));
    (!file).then_some((folder, dots))
}

/// Returns true when `line`'s leading ISO-8601 timestamp is strictly greater
/// than `since`. Lexicographic comparison works because both sides are
/// ISO-8601 with the same precision (millisecond) and a constant zone suffix
/// for the live log. Lines without a recognizable timestamp prefix are kept
/// (we'd rather over-include a panic line than silently drop one).
pub fn line_timestamp_passes_since(line: &str, since: &str) -> bool {
    // The fern logger writes lines like `2026-05-19T08:30:02.000+02:00 INFO ...`.
    // The timestamp is everything up to the first space.
    let Some(ts) = line.split_whitespace().next() else {
        return true;
    };
    if !ts.starts_with(|c: char| c.is_ascii_digit()) {
        return true;
    }
    ts.as_bytes() > since.as_bytes()
}
