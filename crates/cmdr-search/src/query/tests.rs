use super::*;
use crate::local_days::FixedZone;
use time::macros::date;

// ── summarize_query ──────────────────────────────────────────────

fn make_query(
    name_pattern: Option<&str>,
    pattern_type: PatternType,
    min_size: Option<u64>,
    max_size: Option<u64>,
    modified_after: Option<u64>,
    modified_before: Option<u64>,
    is_directory: Option<bool>,
) -> SearchQuery {
    SearchQuery {
        name_pattern: name_pattern.map(|s| s.to_string()),
        pattern_type,
        min_size,
        max_size,
        modified_after,
        modified_before,
        is_directory,
        include_paths: None,
        exclude_dir_names: None,
        include_path_ids: None,
        tags: Vec::new(),
        count_only: false,
        skip_index: false,
        limit: 30,
        case_sensitive: None,
        exclude_system_dirs: Some(false),
        sort_by: None,
    }
}

#[test]
fn summarize_empty_query() {
    let q = make_query(None, PatternType::Glob, None, None, None, None, None);
    assert_eq!(summarize_query(&q, &utc()), "(all entries)");
}

#[test]
fn summarize_name_only() {
    let q = make_query(Some("tes"), PatternType::Glob, None, None, None, None, None);
    assert_eq!(summarize_query(&q, &utc()), "\"tes\"");
}

#[test]
fn summarize_glob_pattern() {
    let q = make_query(Some("*.pdf"), PatternType::Glob, None, None, None, None, None);
    assert_eq!(summarize_query(&q, &utc()), "\"*.pdf\"");
}

#[test]
fn summarize_regex_pattern() {
    let q = make_query(Some("Q[1-4].*"), PatternType::Regex, None, None, None, None, None);
    assert_eq!(summarize_query(&q, &utc()), "\"Q[1-4].*\" (regex)");
}

#[test]
fn summarize_size_min() {
    let q = make_query(None, PatternType::Glob, Some(2 * 1024 * 1024), None, None, None, None);
    assert_eq!(summarize_query(&q, &utc()), "size >= 2 MiB");
}

#[test]
fn summarize_size_max() {
    let q = make_query(None, PatternType::Glob, None, Some(500 * 1024), None, None, None);
    assert_eq!(summarize_query(&q, &utc()), "size <= 500 KiB");
}

#[test]
fn summarize_size_range() {
    let q = make_query(
        None,
        PatternType::Glob,
        Some(1024 * 1024),
        Some(5 * 1024 * 1024 * 1024),
        None,
        None,
        None,
    );
    assert_eq!(summarize_query(&q, &utc()), "size 1 MiB\u{2013}5 GiB");
}

#[test]
fn summarize_date_after() {
    // 2025-01-01 00:00:00 UTC = 1735689600
    let q = make_query(None, PatternType::Glob, None, None, Some(1_735_689_600), None, None);
    assert_eq!(summarize_query(&q, &utc()), "last mod after 2025-01-01");
}

#[test]
fn summarize_date_before() {
    // 2026-03-01 00:00:00 UTC = 1772265600
    let q = make_query(None, PatternType::Glob, None, None, None, Some(1_772_323_200), None);
    assert_eq!(summarize_query(&q, &utc()), "last mod before 2026-03-01");
}

#[test]
fn summarize_date_range() {
    let q = make_query(
        None,
        PatternType::Glob,
        None,
        None,
        Some(1_735_689_600),
        Some(1_772_323_200),
        None,
    );
    assert_eq!(summarize_query(&q, &utc()), "last mod 2025-01-01\u{2013}2026-03-01");
}

#[test]
fn summarize_dirs_only() {
    let q = make_query(Some("*.pdf"), PatternType::Glob, None, None, None, None, Some(true));
    assert_eq!(summarize_query(&q, &utc()), "\"*.pdf\", dirs only");
}

#[test]
fn summarize_files_only() {
    let q = make_query(None, PatternType::Glob, None, None, None, None, Some(false));
    assert_eq!(summarize_query(&q, &utc()), "files only");
}

#[test]
fn summarize_combined() {
    let q = make_query(
        Some("tes"),
        PatternType::Glob,
        Some(2 * 1024 * 1024),
        None,
        None,
        Some(1_772_323_200),
        None,
    );
    assert_eq!(
        summarize_query(&q, &utc()),
        "\"tes\", size >= 2 MiB, last mod before 2026-03-01"
    );
}

#[test]
fn summarize_size_bytes() {
    let q = make_query(None, PatternType::Glob, Some(500), None, None, None, None);
    assert_eq!(summarize_query(&q, &utc()), "size >= 500 B");
}

#[test]
fn summarize_size_gb() {
    let q = make_query(
        None,
        PatternType::Glob,
        Some(1024 * 1024 * 1024),
        None,
        None,
        None,
        None,
    );
    assert_eq!(summarize_query(&q, &utc()), "size >= 1 GiB");
}

#[test]
fn summarize_empty_name_pattern() {
    let q = make_query(Some(""), PatternType::Glob, None, None, None, None, None);
    assert_eq!(summarize_query(&q, &utc()), "(all entries)");
}

// ── Diagnostic-safe summary ──────────────────────────────────────

#[test]
fn diagnostic_summary_keeps_shape_and_never_the_pattern() {
    const PATTERN_SENTINEL: &str = "Q🔒.*private-pattern";
    const SCOPE_SENTINEL_A: &str = "/Users/private-person/Downloads/secret scope a";
    const SCOPE_SENTINEL_B: &str = "/Volumes/private-drive/secret-scope-b";
    const EXCLUDE_SENTINEL_A: &str = "private-exclusion-a";
    const EXCLUDE_SENTINEL_B: &str = "private-exclusion-b";
    let mut q = make_query(
        Some(PATTERN_SENTINEL),
        PatternType::Regex,
        Some(1_024),
        Some(8_192),
        Some(1_735_689_600),
        Some(1_772_323_200),
        Some(false),
    );
    q.include_paths = Some(vec![SCOPE_SENTINEL_A.to_string(), SCOPE_SENTINEL_B.to_string()]);
    q.exclude_dir_names = Some(vec![EXCLUDE_SENTINEL_A.to_string(), EXCLUDE_SENTINEL_B.to_string()]);
    q.count_only = true;
    q.case_sensitive = Some(false);
    q.exclude_system_dirs = Some(false);

    // The local log keeps the scope whole: a 0-match line means nothing without it.
    let summary = summarize_query_for_diagnostics(&q);
    assert!(
        !summary.contains(PATTERN_SENTINEL),
        "the pattern literal never logs: {summary}"
    );
    assert_eq!(
        summary,
        format!(
            "pattern=regex(19 chars/22 bytes), size=min+max, modified=after+before, type=files, case=insensitive, count-only=true, scope=roots(2) [path={SCOPE_SENTINEL_A:?}, path={SCOPE_SENTINEL_B:?}], exclusions=2 [dir={EXCLUDE_SENTINEL_A:?}, dir={EXCLUDE_SENTINEL_B:?}], system-exclusions=off"
        )
    );
}

#[test]
fn diagnostic_scope_names_at_most_three_roots() {
    let mut q = make_query(None, PatternType::Glob, None, None, None, None, None);
    q.include_paths = Some((1..=5).map(|i| format!("/tmp/root-{i}")).collect());

    let summary = summarize_query_for_diagnostics(&q);

    assert!(
        summary.contains(r#"scope=roots(5) [path="/tmp/root-1", path="/tmp/root-2", path="/tmp/root-3", +2 more]"#),
        "{summary}"
    );
    assert!(summary.contains("scope=") && !summary.contains("root-4"), "{summary}");
}

#[test]
fn functional_summary_keeps_the_literal_pattern_for_mcp() {
    const FUNCTIONAL_SENTINEL: &str = "Q[private-functional].*";
    let q = make_query(
        Some(FUNCTIONAL_SENTINEL),
        PatternType::Regex,
        None,
        None,
        None,
        None,
        None,
    );

    assert_eq!(
        summarize_query(&q, &utc()),
        format!("\"{FUNCTIONAL_SENTINEL}\" (regex)")
    );
}

#[test]
fn diagnostic_summary_pluralizes_a_one_character_pattern() {
    let q = make_query(Some("x"), PatternType::Glob, None, None, None, None, None);

    assert!(summarize_query_for_diagnostics(&q).starts_with("pattern=glob(1 char),"));
}

// ── Local dates and times ────────────────────────────────────────
//
// Every date a person or the model reads is on the user's calendar. Three zones pin
// it: UTC-5 (New York in winter), UTC+9 (Tokyo), and Stockholm across its
// 2026-03-29 summer-time change (UTC+1 to UTC+2).

fn utc() -> FixedZone {
    FixedZone {
        today: date!(2026 - 11 - 04),
        offset_secs: 0,
        switch_on: None,
    }
}

fn zone(offset_secs: i64) -> FixedZone {
    FixedZone { offset_secs, ..utc() }
}

/// Stockholm around 2026-03-29. `FixedZone` switches at a local midnight rather than
/// at 02:00, which is close enough to pin "each instant takes its own offset".
fn stockholm_spring() -> FixedZone {
    FixedZone {
        offset_secs: 3_600,
        switch_on: Some((date!(2026 - 03 - 29), 7_200)),
        ..utc()
    }
}

/// 2026-01-15 03:30:00 UTC.
const EARLY_MORNING_UTC: u64 = 1_768_447_800;
/// 2026-01-15 20:30:00 UTC.
const EVENING_UTC: u64 = 1_768_509_000;

#[test]
fn a_date_west_of_utc_falls_on_the_local_day_before() {
    assert_eq!(zone(-5 * 3_600).format_date(EARLY_MORNING_UTC), "2026-01-14");
    assert_eq!(utc().format_date(EARLY_MORNING_UTC), "2026-01-15");
}

#[test]
fn a_date_east_of_utc_falls_on_the_local_day_after() {
    assert_eq!(zone(9 * 3_600).format_date(EVENING_UTC), "2026-01-16");
    assert_eq!(utc().format_date(EVENING_UTC), "2026-01-15");
}

#[test]
fn a_time_of_day_is_local_and_carries_its_offset() {
    assert_eq!(
        zone(-5 * 3_600).format_datetime(EARLY_MORNING_UTC),
        "2026-01-14T22:30:00-05:00"
    );
    assert_eq!(
        zone(9 * 3_600).format_datetime(EVENING_UTC),
        "2026-01-16T05:30:00+09:00"
    );
    assert_eq!(utc().format_datetime(EVENING_UTC), "2026-01-15T20:30:00+00:00");
}

#[test]
fn each_instant_takes_its_own_offset_across_a_summer_time_change() {
    let stockholm = stockholm_spring();
    // 2026-03-28 12:00 UTC: winter time.
    assert_eq!(stockholm.format_datetime(1_774_699_200), "2026-03-28T13:00:00+01:00");
    // 2026-03-29 12:00 UTC: summer time.
    assert_eq!(stockholm.format_datetime(1_774_785_600), "2026-03-29T14:00:00+02:00");
    // 2026-03-28 22:30 UTC: past the switch, so already the 29th here.
    assert_eq!(stockholm.format_date(1_774_737_000), "2026-03-29");
}

#[test]
fn a_summary_names_the_users_days() {
    // "After 2026-01-15" in Tokyo starts at 2026-01-14 15:00 UTC, which UTC reads as the 14th.
    let tokyo_midnight = 1_768_402_800;
    let q = make_query(None, PatternType::Glob, None, None, Some(tokyo_midnight), None, None);
    assert_eq!(summarize_query(&q, &zone(9 * 3_600)), "last mod after 2026-01-15");
    // "Before 2026-01-15" in New York ends at 2026-01-15 05:00 UTC.
    let new_york_midnight = 1_768_453_200;
    let q = make_query(None, PatternType::Glob, None, None, None, Some(new_york_midnight), None);
    assert_eq!(summarize_query(&q, &zone(-5 * 3_600)), "last mod before 2026-01-15");
}

// ── parse_scope ─────────────────────────────────────────────────

/// The home folder `~` expands to in these tests: a value, so they read the same on any machine.
const HOME: &str = "/Users/tester";

#[test]
fn parse_scope_basic_include() {
    let scope = parse_scope("~/projects", Some(HOME), PathFlavor::Posix);
    let home = HOME;
    assert_eq!(scope.include_paths, vec![format!("{home}/projects")]);
    assert!(scope.exclude_patterns.is_empty());
}

#[test]
fn parse_scope_basic_exclude() {
    let scope = parse_scope("!node_modules", Some(HOME), PathFlavor::Posix);
    assert!(scope.include_paths.is_empty());
    assert_eq!(scope.exclude_patterns, vec!["node_modules"]);
}

#[test]
fn parse_scope_mixed() {
    let scope = parse_scope("~/projects, !node_modules, !.git", Some(HOME), PathFlavor::Posix);
    let home = HOME;
    assert_eq!(scope.include_paths, vec![format!("{home}/projects")]);
    assert_eq!(scope.exclude_patterns, vec!["node_modules", ".git"]);
}

#[test]
fn parse_scope_multiple_includes() {
    let scope = parse_scope("~/projects, ~/Documents", Some(HOME), PathFlavor::Posix);
    let home = HOME;
    assert_eq!(
        scope.include_paths,
        vec![format!("{home}/projects"), format!("{home}/Documents")]
    );
}

#[test]
fn parse_scope_quoted_commas_double() {
    let scope = parse_scope("\"path,with,commas\"", Some(HOME), PathFlavor::Posix);
    assert_eq!(scope.include_paths, vec!["path,with,commas"]);
}

#[test]
fn parse_scope_quoted_commas_single() {
    let scope = parse_scope("'path,with,commas'", Some(HOME), PathFlavor::Posix);
    assert_eq!(scope.include_paths, vec!["path,with,commas"]);
}

#[test]
fn parse_scope_backslash_escaped_commas() {
    let scope = parse_scope("path\\,with\\,commas", Some(HOME), PathFlavor::Posix);
    assert_eq!(scope.include_paths, vec!["path,with,commas"]);
}

#[test]
fn parse_scope_empty_segments() {
    let scope = parse_scope("~/projects, , !.git", Some(HOME), PathFlavor::Posix);
    let home = HOME;
    assert_eq!(scope.include_paths, vec![format!("{home}/projects")]);
    assert_eq!(scope.exclude_patterns, vec![".git"]);
}

#[test]
fn parse_scope_bare_exclude_wildcard() {
    let scope = parse_scope("!.*", Some(HOME), PathFlavor::Posix);
    assert_eq!(scope.exclude_patterns, vec![".*"]);
}

#[test]
fn parse_scope_absolute_exclude_path() {
    let scope = parse_scope("!/Users/test_user_4/Downloads", Some(HOME), PathFlavor::Posix);
    assert_eq!(scope.exclude_patterns, vec!["/Users/test_user_4/Downloads"]);
}

#[test]
fn parse_scope_empty_input() {
    let scope = parse_scope("", Some(HOME), PathFlavor::Posix);
    assert!(scope.include_paths.is_empty());
    assert!(scope.exclude_patterns.is_empty());
}

#[test]
fn parse_scope_whitespace_trimming() {
    let scope = parse_scope("  ~/projects  ,  !node_modules  ", Some(HOME), PathFlavor::Posix);
    let home = HOME;
    assert_eq!(scope.include_paths, vec![format!("{home}/projects")]);
    assert_eq!(scope.exclude_patterns, vec!["node_modules"]);
}

// ── A Windows scope (#1354) ─────────────────────────────────────

/// The Windows home folder, in the app spelling `host_home_dir` hands over.
const WINDOWS_HOME: &str = "C:/Users/test_user_1";

fn windows_includes(input: &str) -> Vec<String> {
    let scope = parse_scope(input, Some(WINDOWS_HOME), PathFlavor::Windows);
    assert!(scope.exclude_patterns.is_empty(), "{input}: {scope:?}");
    scope.include_paths
}

/// Regression (#1354): every `\` was read as an escape and dropped, so `C:\Users\x` searched
/// `C:Usersx`.
#[test]
fn a_windows_scope_keeps_its_native_separators() {
    let segments = |input| split_scope_segments(input, PathFlavor::Windows);
    assert_eq!(segments(r"C:\Users\x"), [r"C:\Users\x"]);
    assert_eq!(segments(r"\\testnas.local\share\x"), [r"\\testnas.local\share\x"]);
    // A trailing separator belongs to its folder, ❌ never to the comma after it.
    assert_eq!(segments(r"C:\,D:\x\,E:\"), [r"C:\", r"D:\x\", r"E:\"]);
    assert_eq!(segments(r"C:\"), [r"C:\"]);
}

/// The parsed paths are app paths, the spelling the index's rows and the router read.
#[test]
fn a_windows_scope_reads_as_app_paths() {
    assert_eq!(windows_includes(r"C:\Users\x"), ["C:/Users/x"]);
    assert_eq!(windows_includes("C:/Users/x"), ["C:/Users/x"]);
    assert_eq!(
        windows_includes(r"\\testnas.local\share\x"),
        ["//testnas.local/share/x"]
    );
    assert_eq!(windows_includes(r"C:\, D:\x\"), ["C:/", "D:/x"]);
    assert_eq!(windows_includes(r"~\Documents"), ["C:/Users/test_user_1/Documents"]);
    assert_eq!(windows_includes("~"), ["C:/Users/test_user_1"]);
    let scope = parse_scope(
        r"D:\src, !D:\src\target, !node_modules, !*.tmp",
        Some(WINDOWS_HOME),
        PathFlavor::Windows,
    );
    assert_eq!(scope.include_paths, ["D:/src"]);
    assert_eq!(scope.exclude_patterns, ["D:/src/target", "node_modules", "*.tmp"]);
}

/// Spaces, a drive letter alone, a share alone, and a quoted share, each one part of its own. A
/// drive or share root keeps its separator, as the grammar spells a root.
#[test]
fn a_windows_scope_reads_drives_shares_and_spaces() {
    assert_eq!(windows_includes("C:, d:, E:/"), ["C:/", "D:/", "E:/"]);
    assert_eq!(
        windows_includes(r"  C:\Program Files\My App  "),
        ["C:/Program Files/My App"]
    );
    assert_eq!(
        windows_includes(r#"\\testnas.local\share, "\\testnas.local\my share\a, b\""#),
        ["//testnas.local/share/", "//testnas.local/my share/a, b"]
    );
}

/// A `..` isn't the parser's to fold: past a link it names another folder, so whoever asks the
/// disk (the MCP path door, `realpath`) has to see it.
#[test]
fn a_windows_scope_keeps_its_dot_dot() {
    assert_eq!(windows_includes(r"C:\link\..\x"), ["C:/link/../x"]);
    assert_eq!(windows_includes("C:/link/../x"), ["C:/link/../x"]);
}

/// Quotes are the escape on Windows, since `\` can't be one: a comma and either quote mark
/// has a spelling, and a `\` inside quotes separates too.
#[test]
fn quotes_escape_in_a_windows_scope() {
    assert_eq!(windows_includes(r#""C:\a,b\c", D:\x"#), ["C:/a,b/c", "D:/x"]);
    assert_eq!(windows_includes(r#""C:\it's here""#), ["C:/it's here"]);
    assert_eq!(windows_includes(r#"C:\a","b"#), ["C:/a,b"]);
    let quote = |input| split_scope_segments(input, PathFlavor::Windows);
    assert_eq!(quote(r#"'say "hi"'"#), [r#"say "hi""#]);
}

/// A plain Windows path stays as typed when re-spelled, so what an agent reads back is a path.
#[test]
fn a_plain_windows_value_needs_no_escaping() {
    let escaped = |value| escape_scope_value(value, PathFlavor::Windows);
    assert_eq!(escaped(r"C:\Users\x"), r"C:\Users\x");
    assert_eq!(escaped("C:/a,b"), "\"C:/a,b\"");
}

/// macOS and Linux keep `\` as the escape it always was.
#[test]
fn a_posix_scope_still_escapes_with_a_backslash() {
    // Text that would be a path on Windows is what it always was here.
    let drives = parse_scope(
        r#"C:/a, "/tmp/it's\b", //nas/x/, /tmp/a/../b/"#,
        None,
        PathFlavor::Posix,
    );
    assert_eq!(
        drives.include_paths,
        ["C:/a", r"/tmp/it's\b", "//nas/x/", "/tmp/a/../b/"]
    );
    let scope = parse_scope(r"/tmp/My\ Folder, /tmp/a\\b", None, PathFlavor::Posix);
    assert_eq!(scope.include_paths, ["/tmp/My Folder", r"/tmp/a\b"]);
}

// ── split_scope_segments + parse_scope (property-based) ──────────
//
// The scope parser has nested escape/quote rules. Property tests probe
// the round-trip and count invariants that don't require asserting a
// specific canonical form.

mod scope_proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// For inputs containing no special characters (no comma, no
        /// quotes, no backslash), the result is exactly `[input]` and
        /// the round-trip `segments.join(",") == input` holds.
        #[test]
        fn plain_input_round_trips(input in "[^,\"'\\\\]*") {
            let segments = split_scope_segments(&input, PathFlavor::Posix);
            prop_assert_eq!(segments.len(), 1, "no commas → exactly 1 segment");
            prop_assert_eq!(&segments[0], &input, "the only segment must equal input");
            prop_assert_eq!(segments.join(","), input.clone(), "round-trip via join must match");
        }

        /// For inputs containing only safe characters and unquoted commas
        /// (no quotes, no backslashes), the segment count equals the
        /// comma count + 1.
        #[test]
        fn comma_count_matches_segment_count(input in "[^\"'\\\\]*") {
            let segments = split_scope_segments(&input, PathFlavor::Posix);
            let comma_count = input.chars().filter(|&c| c == ',').count();
            prop_assert_eq!(
                segments.len(),
                comma_count + 1,
                "expected {} segments for input {:?}, got {:?}",
                comma_count + 1, input, segments
            );
            // And the join round-trips for this character class.
            prop_assert_eq!(segments.join(","), input);
        }

        /// An escaped value reads back as exactly one segment holding it, whatever it
        /// holds, on both platforms: the MCP path door re-spells a scope's parts through this.
        #[test]
        fn an_escaped_value_reads_back_as_itself(value in r#"(.|[,"'\\])*"#) {
            for flavor in [PathFlavor::Posix, PathFlavor::Windows] {
                let segments = split_scope_segments(&escape_scope_value(&value, flavor), flavor);
                prop_assert_eq!(segments, vec![value.clone()], "{:?}", flavor);
            }
        }

        /// Outside quotes, a Windows scope loses nothing but its commas.
        #[test]
        fn a_windows_scope_keeps_every_backslash(input in "[^\"']*") {
            let segments = split_scope_segments(&input, PathFlavor::Windows);
            prop_assert_eq!(segments.join(","), input);
        }

        /// `parse_scope` never panics, and the count of resolved
        /// include/exclude entries is bounded by the segment count.
        #[test]
        fn parse_scope_never_overcounts(input in ".*") {
            let scope = parse_scope(&input, Some(HOME), PathFlavor::Posix);
            let segments = split_scope_segments(&input, PathFlavor::Posix);
            prop_assert!(
                scope.include_paths.len() + scope.exclude_patterns.len() <= segments.len(),
                "parse_scope produced more entries than segments: input={:?}, scope={:?}, segments={:?}",
                input, scope, segments
            );
        }
    }
}

// ── to_index_relative ────────────────────────────────────────────────
//
// Every cell runs on every host: the root's own shape picks the grammar.

mod index_relative {
    use super::super::to_index_relative;

    fn relative(path: &str, root: Option<&str>) -> Option<String> {
        to_index_relative(path, root)
    }

    /// The Windows boot volume: rooted at `C:/`.
    fn on_boot_volume(path: &str) -> Option<String> {
        to_index_relative(path, Some("C:/"))
    }

    #[test]
    fn a_mount_scope_loses_its_mount_root() {
        let root = Some("/Volumes/testshare");
        assert_eq!(relative("/Volumes/testshare/sub", root).as_deref(), Some("/sub"));
        assert_eq!(relative("/Volumes/testshare", root).as_deref(), Some("/"));
        assert_eq!(relative("/Volumes/testshare-2/sub", root), None);
        assert_eq!(relative("C:/Volumes/testshare/sub", root), None);
        assert_eq!(relative("/Users/x", None).as_deref(), Some("/Users/x"));
    }

    /// A `\` is an ordinary name character on a POSIX volume, so a mount root holding one
    /// reads as POSIX, ❌ never as a refused Windows path that leaves every scope on the
    /// volume unresolved.
    #[test]
    fn a_posix_mount_root_holding_a_backslash_still_strips() {
        let root = Some("/Volumes/foo\\bar");
        assert_eq!(relative("/Volumes/foo\\bar/sub", root).as_deref(), Some("/sub"));
        assert_eq!(relative("/Volumes/foo\\bar", root).as_deref(), Some("/"));
    }

    /// A root name ending in a space or a dot is that name: only a person's typing is
    /// trimmed the way Explorer trims it, never a root a volume reported.
    #[test]
    fn a_root_name_with_a_trailing_space_or_dot_keeps_it() {
        assert_eq!(
            relative("/Volumes/disk /sub", Some("/Volumes/disk ")).as_deref(),
            Some("/sub")
        );
        assert_eq!(relative("/Volumes/disk/sub", Some("/Volumes/disk ")), None);
        assert_eq!(
            relative("/Volumes/disk./sub", Some("/Volumes/disk.")).as_deref(),
            Some("/sub")
        );
        assert_eq!(
            relative("C:/mnt/disk./sub", Some("C:/mnt/disk.")).as_deref(),
            Some("/sub")
        );
        assert_eq!(relative("C:/mnt/disk/sub", Some("C:/mnt/disk.")), None);
    }

    /// Regression (#1430): the Windows boot volume's index is `C:/`-rooted, so a pane's
    /// `C:/Users/…` scope has to lose `C:/` before the lookup, as a mount scope loses its
    /// mount root. Stripping the root's text left `Users/…`, which no row matched.
    #[test]
    fn a_drive_scope_loses_its_drive_root() {
        assert_eq!(
            on_boot_volume("C:/Users/test_user_1/src").as_deref(),
            Some("/Users/test_user_1/src")
        );
        assert_eq!(on_boot_volume("c:/Users").as_deref(), Some("/Users"), "the same drive");
        assert_eq!(on_boot_volume("C:/").as_deref(), Some("/"));
        assert_eq!(on_boot_volume("D:/Users"), None);
        assert_eq!(relative("D:/x", Some("D:/")).as_deref(), Some("/x"));
    }

    /// A root is an app path, so the native `C:\` spelling is no root, and a scope on it
    /// is unresolved rather than mis-rooted.
    #[test]
    fn a_native_drive_root_is_no_root() {
        assert_eq!(to_index_relative("C:/Users", Some("C:\\")), None);
    }

    #[test]
    fn a_share_or_scheme_scope_loses_its_root() {
        // A share is a Windows host's: on macOS and Linux `//testnas.local/share` is a POSIX path.
        cmdr_fs::app_path::reading_as(cmdr_fs::app_path::PathFlavor::Windows, || {
            let share = Some("//testnas.local/share");
            assert_eq!(relative("//testnas.local/share/sub", share).as_deref(), Some("/sub"));
            assert_eq!(
                relative("//testnas.local/SHARE/sub", share).as_deref(),
                Some("/sub"),
                "a share name compares without case"
            );
            assert_eq!(relative("//testnas.local/other/sub", share), None);
        });
        let device = Some("mtp://device-1/storage");
        assert_eq!(
            relative("mtp://device-1/storage/DCIM", device).as_deref(),
            Some("/DCIM")
        );
        assert_eq!(relative("/DCIM", device), None, "a scheme root is no drive");
    }

    /// A POSIX-shaped `/…` scope names nothing on a drive or a share: every volume's
    /// rows carry their root (`C:/Users/…`, #1452), so `/Users/x` never looks up
    /// `C:/Users/x` or `D:/Users/x`.
    #[test]
    fn a_volume_relative_scope_names_nothing_on_a_drive_or_a_share() {
        assert_eq!(on_boot_volume("/Users/test_user_1/src"), None);
        assert_eq!(relative("/Users/x", Some("D:/")), None);
        assert_eq!(relative("/Users/x", Some("//testnas.local/share")), None);
    }
}

// ── `parse_size`: the human sizes the agent tools take ───────────────────────

#[test]
fn parse_size_with_space() {
    // SI symbols are base 1000, the way Cmdr's SI sizes and the "MB" in its copy mean them.
    assert_eq!(parse_size("1 MB").expect("parses"), 1_000_000);
    assert_eq!(parse_size("500 kB").expect("parses"), 500_000);
    assert_eq!(parse_size("2 GB").expect("parses"), 2_000_000_000);
    assert_eq!(parse_size("1 TB").expect("parses"), 1_000_000_000_000);
    assert_eq!(parse_size("100 B").expect("parses"), 100);
}

#[test]
fn parse_size_no_space() {
    assert_eq!(parse_size("1MB").expect("parses"), 1_000_000);
    assert_eq!(parse_size("500KB").expect("parses"), 500_000);
    assert_eq!(parse_size("2GB").expect("parses"), 2_000_000_000);
}

#[test]
fn parse_size_case_insensitive() {
    // Uppercase "KB" (no i) is read leniently as the SI kilobyte, like "kB".
    assert_eq!(parse_size("1 mb").expect("parses"), 1_000_000);
    assert_eq!(parse_size("500 kb").expect("parses"), 500_000);
    assert_eq!(parse_size("500 KB").expect("parses"), 500_000);
    assert_eq!(parse_size("1 Mb").expect("parses"), 1_000_000);
}

#[test]
fn parse_size_iec() {
    // The IEC binary symbols Cmdr's own sizes read in (`search::format_size`), so a size the
    // model read off a listing parses back to the same bytes.
    assert_eq!(parse_size("1 KiB").expect("parses"), 1_024);
    assert_eq!(parse_size("1.5 MiB").expect("parses"), 1_572_864);
    assert_eq!(parse_size("2GiB").expect("parses"), 2_147_483_648);
    assert_eq!(parse_size("1 tib").expect("parses"), 1_099_511_627_776);
}

#[test]
fn parse_size_decimal() {
    assert_eq!(parse_size("1.5 MB").expect("parses"), 1_500_000);
    assert_eq!(parse_size("0.5 GiB").expect("parses"), 536_870_912);
}

#[test]
fn parse_size_invalid() {
    assert!(parse_size("abc").is_none());
    assert!(parse_size("MB").is_none());
}
