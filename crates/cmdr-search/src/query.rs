//! Operations on search types: scope parsing and scope paths, formatting, query
//! summarization, and system directory exclusions.

use std::borrow::Cow;

use cmdr_fs::app_path::{AppPathBuf, PathFlavor, is_scheme_url};
use cmdr_fs::volume::path_grammar::from_user_input;

use super::local_days::LocalDays;
use super::types::{PatternType, SearchQuery};

// ── System directory exclusions ──────────────────────────────────────

// Machine-output directory names (`node_modules`, `.git`, caches, build output): one
// list in `cmdr-fs`, so search and the importance scorer can't disagree about what
// counts as machine output.
pub use cmdr_fs::system_dirs::SYSTEM_DIR_EXCLUDES;
// ── Query summary ────────────────────────────────────────────────────

/// Build a dense, human-readable summary of a `SearchQuery` for functional display.
///
/// Examples: `"tes"`, `"*.pdf", dirs only`, `size >= 2 MB, last mod before 2026-03-01`
pub fn summarize_query(query: &SearchQuery, days: &impl LocalDays) -> String {
    let mut parts = Vec::new();

    // Name pattern
    if let Some(ref pattern) = query.name_pattern
        && !pattern.is_empty()
    {
        let suffix = if query.pattern_type == PatternType::Regex {
            " (regex)"
        } else {
            ""
        };
        parts.push(format!("\"{pattern}\"{suffix}"));
    }

    // Finder tags
    if !query.tags.is_empty() {
        parts.push(format!("tagged {}", query.tags.join(" or ")));
    }

    // Size filters
    match (query.min_size, query.max_size) {
        (Some(min), Some(max)) => parts.push(format!("size {}–{}", format_size(min), format_size(max))),
        (Some(min), None) => parts.push(format!("size >= {}", format_size(min))),
        (None, Some(max)) => parts.push(format!("size <= {}", format_size(max))),
        (None, None) => {}
    }

    // Date filters
    match (query.modified_after, query.modified_before) {
        (Some(after), Some(before)) => {
            parts.push(format!(
                "last mod {}–{}",
                days.format_date(after),
                days.format_date(before)
            ));
        }
        (Some(after), None) => parts.push(format!("last mod after {}", days.format_date(after))),
        (None, Some(before)) => parts.push(format!("last mod before {}", days.format_date(before))),
        (None, None) => {}
    }

    // Directory filter
    match query.is_directory {
        Some(true) => parts.push("dirs only".to_string()),
        Some(false) => parts.push("files only".to_string()),
        None => {}
    }

    // Case sensitivity (only show when explicitly set)
    match query.case_sensitive {
        Some(true) => parts.push("case-sensitive".to_string()),
        Some(false) => parts.push("case-insensitive".to_string()),
        None => {}
    }

    if parts.is_empty() {
        "(all entries)".to_string()
    } else {
        parts.join(", ")
    }
}

/// Describe a query for the two engine log lines: its shape, plus where it was allowed to match.
///
/// The pattern shows only its mode and length: a literal query is the user's own words, and no
/// redactor can tell which of them are private. The scope roots and `!name` exclusions log
/// whole, as `path={:?}` / `dir={:?}` fields that a report tokenizes (`$HOME/Downloads` keeps its
/// role). `summarize_query` stays literal because MCP returns it as functional user data.
///
/// Why the scope is there: a 0-match line is uninterpretable without it. An empty scope box in
/// the dialog is NOT "everywhere" (it resolves to the focused pane's folder, see
/// `src/lib/search/search-runners.ts`), so a search that found nothing on a drive full of hits
/// looks identical in the log to a search of a genuinely empty drive. `ERR-FCAXU` was exactly
/// that, and cost an afternoon.
pub fn summarize_query_for_diagnostics(query: &SearchQuery) -> String {
    let pattern = match query.name_pattern.as_deref().filter(|pattern| !pattern.is_empty()) {
        Some(pattern) => {
            let mode = match query.pattern_type {
                PatternType::Glob => "glob",
                PatternType::Regex => "regex",
                PatternType::Words => "words",
            };
            let chars = pattern.chars().count();
            if chars == pattern.len() {
                format!("{mode}({})", cmdr_fs::pluralize::pluralize(chars as u64, "char"))
            } else {
                format!(
                    "{mode}({}/{})",
                    cmdr_fs::pluralize::pluralize(chars as u64, "char"),
                    cmdr_fs::pluralize::pluralize(pattern.len() as u64, "byte")
                )
            }
        }
        None => "none".to_string(),
    };
    let size = match (query.min_size, query.max_size) {
        (Some(_), Some(_)) => "min+max",
        (Some(_), None) => "min",
        (None, Some(_)) => "max",
        (None, None) => "none",
    };
    let modified = match (query.modified_after, query.modified_before) {
        (Some(_), Some(_)) => "after+before",
        (Some(_), None) => "after",
        (None, Some(_)) => "before",
        (None, None) => "none",
    };
    let entry_type = match query.is_directory {
        Some(true) => "dirs",
        Some(false) => "files",
        None => "any",
    };
    let case = match query.case_sensitive {
        Some(true) => "sensitive",
        Some(false) => "insensitive",
        None => "platform-default",
    };
    let tags = match query.tags.len() {
        0 => String::new(),
        n => format!(", tags={n}"),
    };
    let scope = match query.include_paths.as_deref() {
        None | Some([]) => "whole-volume".to_string(),
        Some(paths) => format!("roots({}) {}", paths.len(), keyed_list("path", paths)),
    };
    // The user's own `!name` exclusions only. The `SYSTEM_DIR_EXCLUDES` baseline is added later,
    // in `ExcludeRules::from_query`, so it never reaches the query and would be noise on every line.
    let exclusions = match query.exclude_dir_names.as_deref() {
        None | Some([]) => "0".to_string(),
        Some(names) => format!("{} {}", names.len(), keyed_list("dir", names)),
    };
    let system_exclusions = if query.exclude_system_dirs == Some(false) {
        "off"
    } else {
        "on"
    };

    format!(
        "pattern={pattern}, size={size}, modified={modified}, type={entry_type}, case={case}, count-only={}, scope={scope}, exclusions={exclusions}, system-exclusions={system_exclusions}{tags}",
        query.count_only
    )
}

/// `[key="a", key="b", key="c", +2 more]`: enough values to recognize the scope, without letting
/// a 40-path scope own the line.
fn keyed_list(key: &str, values: &[String]) -> String {
    const MAX_SHOWN: usize = 3;
    let mut items: Vec<String> = values.iter().take(MAX_SHOWN).map(|v| format!("{key}={v:?}")).collect();
    let rest = values.len().saturating_sub(MAX_SHOWN);
    if rest > 0 {
        items.push(format!("+{rest} more"));
    }
    format!("[{}]", items.join(", "))
}

/// A byte count for a model or a log to read, the inverse of [`parse_size`]. Re-exported for the model-facing
/// callers that reach it through `search::`.
pub use cmdr_fs::byte_size::format_size;

/// Parse a size a person or a model wrote ("50 MB", "1.5GiB", "500kb", "4096") into bytes, case-insensitively.
/// The symbol decides the base, matching what Cmdr's own sizes mean: IEC `KiB`/`MiB`/`GiB`/`TiB` are base 1024,
/// SI `kB`/`MB`/`GB`/`TB` base 1000. Uppercase `KB` is read leniently as the SI kilobyte. A bare number is bytes.
pub fn parse_size(text: &str) -> Option<u64> {
    const KIB: u64 = 1_024;
    // IEC suffixes first, so "mib" isn't read as a "b" suffix after "mi".
    const UNITS: &[(&str, u64)] = &[
        ("tib", KIB * KIB * KIB * KIB),
        ("gib", KIB * KIB * KIB),
        ("mib", KIB * KIB),
        ("kib", KIB),
        ("tb", 1_000_000_000_000),
        ("gb", 1_000_000_000),
        ("mb", 1_000_000),
        ("kb", 1_000),
        ("b", 1),
    ];
    let lower = text.trim().to_lowercase();
    let Some((number, multiplier)) = UNITS
        .iter()
        .find_map(|&(suffix, multiplier)| lower.strip_suffix(suffix).map(|number| (number, multiplier)))
    else {
        return lower.parse().ok();
    };
    let value: f64 = number.trim().parse().ok()?;
    (value.is_finite() && value >= 0.0).then_some((value * multiplier as f64) as u64)
}

// ── Scope parsing ────────────────────────────────────────────────────

/// Parse a comma-separated scope string into include paths and exclude patterns.
///
/// Syntax: `~/projects, !node_modules, !.git`
/// - `~` expands to the user's home directory
/// - `!` prefix means exclude
/// - Quoted segments (single or double quotes) work everywhere. A backslash escapes the next
///   character on macOS and Linux, and is a separator on Windows ([`split_scope_segments`])
///
/// `home` is the absolute home folder `~` expands to; with `None` a `~` stays literal.
/// `flavor` is the platform whose scope this is (`PathFlavor::HOST` in the app). A Windows
/// path comes back in the app spelling (`C:/Users/x`), the one the volume router and the
/// index's rows read.
pub fn parse_scope(input: &str, home: Option<&str>, flavor: PathFlavor) -> super::types::ParsedScope {
    let segments = split_scope_segments(input, flavor);

    let mut include_paths = Vec::new();
    let mut exclude_patterns = Vec::new();

    for seg in segments {
        let trimmed = seg.trim();
        if trimmed.is_empty() {
            continue;
        }

        let (is_exclude, value) = if let Some(rest) = trimmed.strip_prefix('!') {
            (true, rest.trim())
        } else {
            (false, trimmed)
        };

        // Expand ~ prefix
        let expanded = if let Some(rest) = value.strip_prefix('~') {
            if let Some(h) = home {
                format!("{h}{rest}")
            } else {
                value.to_string()
            }
        } else {
            value.to_string()
        };
        let expanded = app_spelled(expanded, flavor);

        if is_exclude {
            exclude_patterns.push(expanded);
        } else {
            include_paths.push(expanded);
        }
    }

    super::types::ParsedScope {
        include_paths,
        exclude_patterns,
    }
}

/// One scope part in the app spelling: a Windows path's `\` turned, its drive letter uppercased,
/// its trailing separator gone. ❌ Never a `..` folded: past a link it names another folder, so
/// it stays for whoever asks the disk.
fn app_spelled(part: String, flavor: PathFlavor) -> String {
    if flavor == PathFlavor::Posix {
        return part;
    }
    if part.split(['/', '\\']).any(|name| name == "..") && !is_scheme_url(&part) {
        return part.replace('\\', "/");
    }
    from_user_input(&part, flavor)
}

/// `value` spelled so [`split_scope_segments`] reads it back as one segment, unchanged. For a
/// host that rewrites a scope's parts (the MCP path door resolves each absolute one) and must
/// hand back a scope this parser reads the same.
///
/// On macOS and Linux every `\`, `,`, `"`, and `'` is backslash-escaped. On Windows, where a `\`
/// separates, a value holding a `,` or a quote mark is quoted: `"…"`, with each `"` in it as `'"'`.
pub fn escape_scope_value(value: &str, flavor: PathFlavor) -> String {
    match flavor {
        PathFlavor::Posix => {
            let mut out = String::with_capacity(value.len());
            for c in value.chars() {
                if matches!(c, '\\' | ',' | '"' | '\'') {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        }
        PathFlavor::Windows if value.contains([',', '"', '\'']) => format!("\"{}\"", value.replace('"', r#""'"'""#)),
        PathFlavor::Windows => value.to_string(),
    }
}

/// Split a scope string on commas, respecting quoting and escapes. Each segment comes back
/// decoded (quotes and escapes gone) and untrimmed.
///
/// A `\` outside quotes is `flavor`'s to read: on macOS and Linux it escapes the next
/// character, and on Windows it's a native separator, always (#1354). ❌ Never read `\,` as an
/// escaped comma there: `C:\, D:\src` is two folders. Quotes are how a Windows scope spells a
/// `,` (`"C:\a,b"`), a `'` (`"it's"`), or a `"` (`'"'`).
pub fn split_scope_segments(input: &str, flavor: PathFlavor) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars();
    let mut in_quote: Option<char> = None;

    while let Some(c) = chars.next() {
        match c {
            '\\' if in_quote.is_none() && flavor == PathFlavor::Posix => {
                // Backslash-escaped character: consume next char literally
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '"' | '\'' if in_quote.is_none() => {
                in_quote = Some(c);
            }
            q if in_quote == Some(q) => {
                in_quote = None;
            }
            ',' if in_quote.is_none() => {
                segments.push(current.clone());
                current.clear();
            }
            _ => {
                current.push(c);
            }
        }
    }
    segments.push(current);
    segments
}

// ── Scope paths ──────────────────────────────────────────────────────

/// Expand a leading `~` (`~` alone or `~/…`) against `home`, the first step of a
/// scope path's pipeline (`~`, then the host's `realpath`, then the mount strip).
///
/// A pane sitting in the home folder reports its path as `~`, and since the default
/// scope became "the current folder" that string is the include path a plain search
/// runs with. `realpath` doesn't expand it (it's a shell convention), so unexpanded
/// it resolves to nothing in the index and to `/~` in a walk. ❌ Don't move the
/// expansion downstream. A `~` anywhere else is an ordinary character, and with no
/// home the path comes back as it was.
pub fn expand_tilde<'a>(path: &'a str, home: Option<&str>) -> Cow<'a, str> {
    match home {
        Some(home) if path == "~" || path.starts_with("~/") => Cow::Owned(path.replacen('~', home, 1)),
        _ => Cow::Borrowed(path),
    }
}

/// Map an absolute scope path into a volume's index path space (root-relative),
/// so a source's path lookup, which walks component by component from the index
/// root, hits. A `/`-rooted volume (`index_root` `None`) passes the path through.
/// Any other index is rooted at its volume's root, which the path loses through
/// [`cmdr_fs::app_path::AppPath::strip_volume_prefix`]: `/Volumes/testshare/sub` →
/// `/sub`, `C:/Users/x` on the Windows boot volume → `/Users/x` (#1430), the root
/// itself → `/`. A path off that volume, or one that isn't an app path, yields `None`
/// (don't mis-root it): a POSIX-shaped `/Users/x` on a drive root names nothing, since
/// every volume's rows carry their root (`C:/Users/x`, #1452).
///
/// The root's own shape picks the grammar both are read in ([`root_flavor`]), ❌ never
/// the host's: a Windows host holds POSIX-rooted volumes too (the in-memory one, a
/// test's fake mount), and the core reads no platform.
pub fn to_index_relative(path: &str, index_root: Option<&str>) -> Option<String> {
    let Some(root) = index_root else {
        return Some(path.to_string());
    };
    let (root, flavor) = root_flavor(root)?;
    let path_buf = AppPathBuf::parse(path, flavor).ok()?;
    let rest = path_buf.strip_volume_prefix(&root)?;
    Some(format!("/{}", rest.wire()))
}

/// `folder` with the home folder written as `~`, the way a result row shows it. Only whole
/// folder names count: home `/Users/test_user` is no ancestor of `/Users/test_userid`.
pub(crate) fn home_relative(folder: &str, home_dir: Option<&str>) -> String {
    match home_dir
        .and_then(|home| folder.strip_prefix(home))
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
    {
        Some(rest) => format!("~{rest}"),
        None => folder.to_string(),
    }
}

/// `root` as an app path, with the grammar its shape names: POSIX for a `/…` root,
/// Windows for anything else (a drive, a UNC `//server/share`, a scheme root). By
/// shape, ❌ never by which grammar accepts it: the Windows one refuses a `\` before it
/// looks at the root, so a POSIX `/Volumes/a\b` would read as no root at all.
fn root_flavor(root: &str) -> Option<(AppPathBuf, PathFlavor)> {
    let flavor = if root.starts_with('/') && !root.starts_with("//") {
        PathFlavor::Posix
    } else {
        PathFlavor::Windows
    };
    Some((AppPathBuf::parse(root, flavor).ok()?, flavor))
}

#[cfg(test)]
mod tests;
