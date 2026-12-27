//! The seam over fakes: no database, so every outcome a source can give is one line.

use std::cell::Cell;
use std::collections::HashMap;

use super::*;
use crate::arena::{ARENA_ROOT_ID, arena_of};
use crate::matcher::AskedTags;
use crate::ranking::ImportanceWeights;
use crate::types::PatternType;

/// `/Volumes/fake/docs/report.pdf` and `/Volumes/fake/docs/old` (a folder), on a
/// mount-rooted volume.
fn arena() -> SearchIndex {
    arena_of(
        &[
            (ARENA_ROOT_ID, 0, "", true, None, None),
            (2, ARENA_ROOT_ID, "docs", true, None, Some(10)),
            (3, 2, "report.pdf", false, Some(500), Some(20)),
            (4, 2, "old", true, None, Some(30)),
        ],
        1,
    )
}

const MOUNT: &str = "/Volumes/fake";

/// A source whose answers are set per test, and which counts the scope lookups.
struct Fake {
    arena: SearchIndex,
    root: &'static str,
    scope: Result<HashMap<&'static str, i64>, ()>,
    range: Result<HashMap<i64, u64>, ()>,
    fill: Result<HashMap<i64, u64>, ()>,
    scope_lookups: Cell<usize>,
    tags: Result<HashMap<i64, Vec<TagRef>>, ()>,
}

impl Fake {
    fn new() -> Self {
        Self {
            arena: arena(),
            root: MOUNT,
            scope: Ok(HashMap::from([("/docs", 2)])),
            range: Ok(HashMap::from([(2, 5_000), (4, 50)])),
            fill: Ok(HashMap::from([(2, 5_000), (4, 50)])),
            scope_lookups: Cell::new(0),
            tags: Ok(HashMap::from([
                (3, vec![tag("Red", 6), tag("To do", 0)]),
                (4, vec![tag("Blue", 4)]),
            ])),
        }
    }
}

fn tag(name: &str, color: u8) -> TagRef {
    TagRef {
        name: name.to_string(),
        color,
    }
}

fn unreadable(read: SourceRead) -> SourceError {
    SourceError {
        read,
        detail: "the fake says no".to_string(),
    }
}

impl SearchRows for Fake {
    fn arena(&self) -> &SearchIndex {
        &self.arena
    }

    fn path_prefix(&self) -> &str {
        self.root
    }

    fn resolve_scope(&self, index_paths: &[&str]) -> Result<Vec<Option<i64>>, SourceError> {
        self.scope_lookups.set(self.scope_lookups.get() + 1);
        let known = self.scope.as_ref().map_err(|()| unreadable(SourceRead::Scope))?;
        Ok(index_paths.iter().map(|path| known.get(path).copied()).collect())
    }

    fn tagged(&self, query: &SearchQuery) -> Result<HashSet<i64>, SourceError> {
        let tags = self.tags.as_ref().map_err(|()| unreadable(SourceRead::Tags))?;
        let asked = AskedTags::of(query).expect("asked only for a query with tags");
        let passing = tags.iter().filter(|(_, tags)| asked.pass(tags));
        Ok(passing.map(|(id, _)| *id).collect())
    }

    fn tags_of(&self, ids: &[i64]) -> Result<Vec<Vec<TagRef>>, SourceError> {
        let tags = self.tags.as_ref().map_err(|()| unreadable(SourceRead::Tags))?;
        Ok(ids.iter().map(|id| tags.get(id).cloned().unwrap_or_default()).collect())
    }
}

impl DirSizeSource for Fake {
    fn in_range(&self, min: Option<u64>, max: Option<u64>) -> Result<HashMap<i64, u64>, SourceError> {
        let sizes = self.range.as_ref().map_err(|()| unreadable(SourceRead::SizeRange))?;
        Ok(sizes
            .iter()
            .filter(|(_, size)| min.is_none_or(|m| **size >= m) && max.is_none_or(|m| **size <= m))
            .map(|(id, size)| (*id, *size))
            .collect())
    }

    fn of(&self, ids: &[i64]) -> Result<Vec<Option<u64>>, SourceError> {
        let sizes = self.fill.as_ref().map_err(|()| unreadable(SourceRead::SizeFill))?;
        Ok(ids.iter().map(|id| sizes.get(id).copied()).collect())
    }
}

fn query(pattern: &str) -> SearchQuery {
    SearchQuery {
        name_pattern: Some(pattern.to_string()),
        pattern_type: PatternType::Glob,
        min_size: None,
        max_size: None,
        modified_after: None,
        modified_before: None,
        is_directory: None,
        include_paths: None,
        exclude_dir_names: None,
        include_path_ids: None,
        tags: Vec::new(),
        count_only: false,
        skip_index: false,
        limit: 30,
        case_sensitive: Some(false),
        exclude_system_dirs: Some(false),
        sort_by: None,
    }
}

fn search(fake: &Fake, query: &SearchQuery, scope: &[&str]) -> Result<CoveredHalf, SearchError> {
    let pairs: Vec<(String, String)> = scope.iter().map(|p| (p.to_string(), p.to_string())).collect();
    let weights = ImportanceWeights::empty();
    search_covered(fake, fake, query, &pairs, &SearchContext::for_test(&weights))
}

fn names(half: &CoveredHalf) -> Vec<&str> {
    half.entries.iter().map(|e| e.name.as_str()).collect()
}

// ── A read that fails fails the search ───────────────────────────────

#[test]
fn a_scope_the_source_cant_read_fails_the_search() {
    let fake = Fake {
        scope: Err(()),
        ..Fake::new()
    };
    let error = search(&fake, &query("*"), &["/Volumes/fake/docs"]).expect_err("the scope read failed");
    assert!(matches!(
        error,
        SearchError::SourceUnreadable(SourceError {
            read: SourceRead::Scope,
            ..
        })
    ));
}

#[test]
fn a_size_range_the_source_cant_read_fails_the_search() {
    let fake = Fake {
        range: Err(()),
        ..Fake::new()
    };
    let sized = SearchQuery {
        min_size: Some(1_000),
        ..query("*")
    };
    let error = search(&fake, &sized, &[]).expect_err("the range read failed");
    assert!(matches!(
        error,
        SearchError::SourceUnreadable(SourceError {
            read: SourceRead::SizeRange,
            ..
        })
    ));
}

#[test]
fn a_size_fill_the_source_cant_read_fails_the_search() {
    let fake = Fake {
        fill: Err(()),
        ..Fake::new()
    };
    let error = search(&fake, &query("docs"), &[]).expect_err("the fill read failed");
    assert!(matches!(
        error,
        SearchError::SourceUnreadable(SourceError {
            read: SourceRead::SizeFill,
            ..
        })
    ));
}

#[test]
fn an_invalid_pattern_is_a_query_error_not_a_source_one() {
    let regex = SearchQuery {
        pattern_type: PatternType::Regex,
        ..query("[unclosed")
    };
    assert!(matches!(
        search(&Fake::new(), &regex, &[]),
        Err(SearchError::Query(CompileError::InvalidPattern(_)))
    ));
}

// ── The scope pipeline ───────────────────────────────────────────────

#[test]
fn the_mount_root_is_the_whole_volume_and_asks_the_source_nothing() {
    let fake = Fake::new();
    let half = search(&fake, &query("*"), &[MOUNT, "/Volumes/fake/nope"]).expect("the search answers");
    assert_eq!(names(&half), ["old", "report.pdf", "docs"], "every row, newest first");
    assert!(half.unresolved_scopes.is_empty());
    assert_eq!(fake.scope_lookups.get(), 0);
}

#[test]
fn a_subfolder_scope_keeps_its_rows_and_a_stray_path_is_reported() {
    let half = search(&Fake::new(), &query("*.pdf"), &["/Volumes/fake/docs", "/elsewhere/x"]).expect("answers");
    assert_eq!(names(&half), ["report.pdf"]);
    assert_eq!(half.unresolved_scopes, ["/elsewhere/x"]);
}

#[test]
fn a_scope_that_names_nothing_answers_nothing_and_says_so() {
    let half = search(&Fake::new(), &query("*"), &["/Volumes/fake/missing"]).expect("answers");
    assert!(half.entries.is_empty());
    assert_eq!(half.total, 0);
    assert_eq!(half.unresolved_scopes, ["/Volumes/fake/missing"]);
}

#[test]
fn the_caller_spelling_is_what_unresolved_reports() {
    // The canonical form is looked up; the original is what the user wrote, and what
    // comes back.
    let weights = ImportanceWeights::empty();
    let pairs = vec![("~/missing".to_string(), "/Volumes/fake/missing".to_string())];
    let half = search_covered(
        &Fake::new(),
        &Fake::new(),
        &query("*"),
        &pairs,
        &SearchContext::for_test(&weights),
    )
    .expect("answers");
    assert_eq!(half.unresolved_scopes, ["~/missing"]);
}

/// Regression (#1452, #1453): a drive-rooted volume's rows read as app paths with one
/// slash after the drive (`D:/docs/report.pdf`, ❌ not `D://…`), and the Windows boot
/// volume's carry their drive (`C:/docs/…`, ❌ not `/docs/…`), so a row's path is what a
/// pane, a scope, and the live walk spell. Windows-shaped, on every host.
#[test]
fn a_drive_rooted_volume_lists_its_rows_under_the_drive() {
    for root in ["C:/", "D:/"] {
        let fake = Fake { root, ..Fake::new() };
        let scope = format!("{root}docs");
        let half = search(&fake, &query("*"), &[&scope]).expect("the search answers");
        let mut paths: Vec<&str> = half.entries.iter().map(|e| e.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(
            paths,
            [
                format!("{root}docs"),
                format!("{root}docs/old"),
                format!("{root}docs/report.pdf")
            ],
            "root {root}"
        );

        let whole = search(&fake, &query("docs"), &[root]).expect("the search answers");
        assert_eq!(whole.entries[0].path, format!("{root}docs"), "root {root}");
        let volume_relative = search(&fake, &query("*"), &["/docs"]).expect("the search answers");
        assert_eq!(volume_relative.unresolved_scopes, ["/docs"], "a drive's rows carry it");
    }
}

// ── Folder sizes ─────────────────────────────────────────────────────

#[test]
fn returned_folders_carry_the_sources_sizes() {
    let half = search(&Fake::new(), &query("*"), &[]).expect("answers");
    let size_of = |name: &str| half.entries.iter().find(|e| e.name == name).and_then(|e| e.size);
    assert_eq!(size_of("docs"), Some(5_000));
    assert_eq!(size_of("old"), Some(50));
    assert_eq!(size_of("report.pdf"), Some(500), "a file keeps its own size");
}

#[test]
fn a_folder_size_filter_reads_the_range_before_ranking() {
    let sized = SearchQuery {
        min_size: Some(1_000),
        ..query("*")
    };
    let half = search(&Fake::new(), &sized, &[]).expect("answers");
    assert_eq!(
        names(&half),
        ["docs"],
        "the 50-byte folder and the 500-byte file are under the bound"
    );
    assert_eq!(half.total, 1);
}

// ── Two sources, one answer ──────────────────────────────────────────

/// Some of a volume's rows, as a source of its own: the rest is somebody else's to answer for.
struct Part<'a> {
    whole: &'a SearchIndex,
    left_out: RowSet,
}

impl SearchRows for Part<'_> {
    fn arena(&self) -> &SearchIndex {
        self.whole
    }
    fn path_prefix(&self) -> &str {
        MOUNT
    }
    fn resolve_scope(&self, index_paths: &[&str]) -> Result<Vec<Option<i64>>, SourceError> {
        Ok(vec![None; index_paths.len()])
    }
    fn left_out(&self) -> Option<&RowSet> {
        Some(&self.left_out)
    }
}

impl DirSizeSource for Part<'_> {
    fn in_range(&self, min: Option<u64>, max: Option<u64>) -> Result<HashMap<i64, u64>, SourceError> {
        let folders = (0..self.whole.len()).filter(|&row| self.whole.is_directory(row));
        Ok(folders
            .map(|row| (self.whole.id(row), self.whole.id(row) as u64 * 100))
            .filter(|(_, size)| min.is_none_or(|m| *size >= m) && max.is_none_or(|m| *size <= m))
            .collect())
    }
    fn of(&self, ids: &[i64]) -> Result<Vec<Option<u64>>, SourceError> {
        Ok(ids.iter().map(|id| Some(*id as u64 * 100)).collect())
    }
}

#[test]
fn two_halves_merged_answer_as_one_source_would() {
    // Every row has a date and a size of its own, so there's one right order. 7 folders, each in the one
    // before it, and 40 files to a folder.
    let mut rows = vec![(ARENA_ROOT_ID, 0, String::new(), true, None, None)];
    for id in 2..=288_i64 {
        let is_folder = (id - 2) % 41 == 0;
        let parent = if id == 2 {
            ARENA_ROOT_ID
        } else {
            (id - if is_folder { 41 } else { (id - 2) % 41 }).max(2)
        };
        let stem = ["report", "my report", "notes.txt", "Report"][id as usize % 4];
        let changed = 1_000 + (id as u64 * 7_919) % 100_003;
        rows.push((
            id,
            parent,
            format!("{stem} {id}"),
            is_folder,
            (!is_folder).then_some(id as u64 * 100 + 1),
            Some(changed),
        ));
    }
    let rows: Vec<_> = rows
        .iter()
        .map(|(id, parent, name, folder, size, at)| (*id, *parent, name.as_str(), *folder, *size, *at))
        .collect();
    let whole = arena_of(&rows, 1);
    let folder_paths = (0..whole.len())
        .filter(|&row| whole.is_directory(row))
        .map(|row| crate::arena::reconstruct_path_from_index(&whole, whole.id(row)));
    let weights = ImportanceWeights::from_map(folder_paths.zip([0.0, 0.9, 0.1, 0.5, 0.3, 1.0, 0.7, 0.2]).collect());
    let ctx = SearchContext::for_test(&weights);
    let part = |keeps: &dyn Fn(usize) -> bool| {
        let mut left_out = RowSet::default();
        (0..whole.len())
            .filter(|&row| !keeps(row))
            .for_each(|row| left_out.insert(row));
        Part {
            whole: &whole,
            left_out,
        }
    };
    let all = part(&|_| true);
    let (one, other) = (part(&|row| row % 3 == 0), part(&|row| row % 3 != 0));

    let mut queries = Vec::new();
    for pattern in ["report", "*", "t"] {
        for sort_by in [None, Some(SearchSort::Size), Some(SearchSort::Modified)] {
            for limit in [7, 10_000] {
                let mut query = query(pattern);
                query.sort_by = sort_by;
                query.limit = limit;
                queries.push(query.clone());
                query.min_size = Some(9_000);
                queries.push(query.clone());
                query.count_only = true;
                queries.push(query);
            }
        }
    }
    for query in queries {
        let ask = |part: &Part<'_>| search_covered(part, part, &query, &[], &ctx).expect("a search");
        let expected = ask(&all);
        let merged = ask(&one).merge(ask(&other), &query, MOUNT, &ctx);
        assert_eq!(merged.total, expected.total, "{query:?}");
        assert_eq!(merged.hidden, expected.hidden, "{query:?}");
        let rows = |half: CoveredHalf| {
            half.entries
                .into_iter()
                .map(|entry| (entry.path, entry.size))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(merged), rows(expected), "{query:?}");
    }
}

// ── Finder tags ──────────────────────────────────────────────────────

fn tagged(pattern: Option<&str>, tags: &[&str]) -> SearchQuery {
    SearchQuery {
        name_pattern: pattern.map(str::to_string),
        tags: tags.iter().map(|tag| tag.to_string()).collect(),
        ..query("")
    }
}

#[test]
fn a_tag_finds_what_carries_it_and_several_find_what_carries_any() {
    let fake = Fake::new();
    let found = |query: &SearchQuery, scope: &[&str]| {
        let half = search(&fake, query, scope).expect("answers");
        let mut names: Vec<String> = names(&half).into_iter().map(str::to_string).collect();
        assert_eq!(half.total as usize, names.len());
        names.sort_unstable();
        names
    };
    assert_eq!(found(&tagged(None, &["red"]), &[]), ["report.pdf"]);
    assert_eq!(found(&tagged(None, &["TO DO"]), &[]), ["report.pdf"]);
    assert_eq!(found(&tagged(None, &["red", "blue"]), &[]), ["old", "report.pdf"]);
    assert_eq!(found(&tagged(None, &["green"]), &[]), [""; 0]);
    // A whole name, as in a pane: `tag:to` isn't "To do".
    assert_eq!(found(&tagged(None, &["to"]), &[]), [""; 0]);
    // Beside other words, both have to match.
    assert_eq!(found(&tagged(Some("report"), &["red", "blue"]), &[]), ["report.pdf"]);
    // And only in the scope.
    assert_eq!(
        found(&tagged(None, &["red", "blue"]), &["/Volumes/fake/docs"]),
        ["old", "report.pdf"]
    );
    assert_eq!(found(&tagged(None, &["red"]), &["/Volumes/fake/gone"]), [""; 0]);
}

#[test]
fn a_tagged_match_in_an_excluded_folder_counts_as_hidden_and_an_untagged_one_does_not() {
    let hiding = |tags: &[&str]| {
        let query = SearchQuery {
            exclude_dir_names: Some(vec!["docs".to_string()]),
            ..tagged(None, tags)
        };
        search(&Fake::new(), &query, &[]).expect("answers").hidden.by_excludes
    };
    assert_eq!(hiding(&["red"]), 1);
    assert_eq!(hiding(&["green"]), 0);
}

#[test]
fn every_row_carries_its_tags_whatever_was_asked() {
    let half = search(&Fake::new(), &query("*"), &[]).expect("answers");
    let tags_of = |name: &str| {
        let entry = half.entries.iter().find(|entry| entry.name == name).expect("found");
        entry.tags.clone()
    };
    assert_eq!(tags_of("report.pdf"), [tag("Red", 6), tag("To do", 0)]);
    assert_eq!(tags_of("old"), [tag("Blue", 4)]);
    assert_eq!(tags_of("docs"), []);
}

#[test]
fn tags_the_source_cant_read_fail_the_search() {
    let fake = Fake {
        tags: Err(()),
        ..Fake::new()
    };
    for query in [tagged(None, &["red"]), query("*")] {
        let error = search(&fake, &query, &[]).expect_err("the tags read failed");
        assert!(matches!(
            error,
            SearchError::SourceUnreadable(SourceError {
                read: SourceRead::Tags,
                ..
            })
        ));
    }
}
