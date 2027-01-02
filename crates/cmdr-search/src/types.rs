//! Pure data definitions for search queries and results.

use cmdr_fs::entry::{ShownOnWire, ShownSizes, TagRef};
use cmdr_fs::volume::VolumeId;
use serde::{Deserialize, Serialize};

// ── Query types ──────────────────────────────────────────────────────

/// How to order search results.
///
/// `Relevance` is what `ranking.rs` computes (match-quality band, then
/// importance-boosted recency). The other two are plain keys, and they REPLACE the
/// ranking rather than reordering its top-k, because a caller asking for the
/// biggest matches means the biggest ones that exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SearchSort {
    Relevance,
    Size,
    Modified,
}

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchQuery {
    pub name_pattern: Option<String>,
    #[serde(default)]
    pub pattern_type: PatternType,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub modified_after: Option<u64>,
    pub modified_before: Option<u64>,
    pub is_directory: Option<bool>,
    #[serde(default)]
    pub include_paths: Option<Vec<String>>,
    #[serde(default)]
    pub exclude_dir_names: Option<Vec<String>>,
    /// Never sent from the frontend or MCP, and never read by a search: the scope
    /// reaches the engine as a resolved `engine::ResolvedScope`. Only the pure-engine
    /// test wrapper (`engine::search`) reads it, as a fixture's shorthand.
    #[serde(skip)]
    pub include_path_ids: Option<Vec<i64>>,
    #[serde(default = "default_limit")]
    pub limit: u32,
    /// Per-query case sensitivity override.
    /// `None` = platform default (false on macOS and Windows, true on Linux).
    #[serde(default)]
    pub case_sensitive: Option<bool>,
    /// How to order the results. `None` / `Relevance` is the ranked default;
    /// anything else replaces the ranking wholesale, so "the biggest matches"
    /// means the biggest on the drive rather than the best-ranked few reordered.
    #[serde(default)]
    pub sort_by: Option<SearchSort>,
    /// Whether to exclude common system/build/cache directories.
    /// `None` or `Some(true)` = exclude, `Some(false)` = include everything.
    #[serde(default)]
    pub exclude_system_dirs: Option<bool>,
    /// Count-only mode: return just `total_count`, with an empty `entries` vec.
    /// Skips ranking, truncation, and path materialization (the expensive parts).
    /// See `engine::search` for the exact-count contract with directory size filters.
    #[serde(default)]
    pub count_only: bool,
    /// Leave the drive's index out and read the disk itself: the dialog's "Don't use the index", a
    /// backup for an index that's wrong. ❌ Never set for an agent, whose tools don't offer it.
    #[serde(default)]
    pub skip_index: bool,
    /// Finder tags, by name: a match carries ANY of them. Empty asks nothing of the tags.
    ///
    /// Judged beside the per-entry predicates ([`crate::matcher::CompiledQuery`]), since a
    /// row's tags aren't in the arena: see `seam::SearchRows::tagged`.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// The most rows ONE search will ever return: the ceiling a caller's
/// [`SearchQuery::limit`] is clamped to, whichever path serves it.
///
/// It deliberately matches the frontend's `SNAPSHOT_ENTRIES_CAP`
/// (`src/lib/search/snapshot-store.svelte.ts`), because a promoted snapshot is what
/// consumes a whole result set: "Show all in main window" hands every row the search
/// returned to a pane. A backend ceiling below that one would silently decide how many
/// hits a person gets to see.
///
/// It's a CEILING, not a default — [`default_limit`] stays 30, and a caller asking for
/// 30 still gets 30. `total_count` keeps counting past it either way.
pub const MAX_RESULT_ROWS: u32 = 10_000;

pub(crate) fn default_limit() -> u32 {
    30
}

impl SearchQuery {
    /// How many rows this query may actually receive: its `limit`, clamped to
    /// [`MAX_RESULT_ROWS`]. The one place the ceiling is applied, so the index answer
    /// and the live walk can't cap differently.
    pub fn effective_limit(&self) -> usize {
        self.limit.min(MAX_RESULT_ROWS) as usize
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum PatternType {
    #[default]
    Glob,
    Regex,
    // `//` on purpose: specta copies a `///` into `bindings.ts`.
    // Plain text as words: every one has to match, in any order, at least one in the
    // entry's own name and the others there or in a folder above it (`words.rs`). Text with a
    // `*` or `?` is a `Glob`. Only the search dialog's Filename mode asks this way; ❌ never
    // an agent's tool, whose `Glob` keeps meaning one piece of text in one name.
    Words,
}

/// The empty id a result nothing routed carries ([`SearchResult::target_volume_id`]). It names no
/// volume, so every lookup by it comes back empty.
pub(crate) fn no_routed_volume() -> VolumeId {
    VolumeId::from_wire("")
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub entries: Vec<SearchResultEntry>,
    pub total_count: u32,
    /// Scope paths the search couldn't cover because they resolve to a volume with
    /// no search index on disk (an unindexed NAS share, an ejected drive). A TYPED
    /// honesty signal (not a message the caller string-matches): when it's non-empty
    /// AND `entries` is empty, the query returned nothing because the target isn't
    /// searchable — distinct from a genuine "no matches" — so the UI and MCP render
    /// "not indexed yet" rather than "no files found". Empty on a fully-covered
    /// search. Absent from a request body; populated server-side.
    #[serde(default)]
    pub uncovered_scopes: Vec<String>,
    /// Scope paths that routed to an INDEXED volume but weren't found in its index (a
    /// typo, a since-deleted folder, or a path outside a volume's mount root). The
    /// sibling of `uncovered_scopes`: there the whole volume is unindexed, here the
    /// volume is searchable but the specific path isn't in it. Also typed (branch on
    /// emptiness), so the UI/MCP say "couldn't find that path" rather than a silent
    /// "no files found". Empty when every scope path resolved.
    #[serde(default)]
    pub unresolved_scopes: Vec<String>,
    /// The ONE volume this search covered, as routing resolved it. Sent so a caller
    /// acting on a coverage gap acts on the right drive: a scope typed into the box
    /// can point at a volume the focused pane isn't on, and re-deriving that from the
    /// path frontend-side would fork routing (an SMB id keys on the ADDRESS, cloud
    /// drives route to `root`). Empty only on a result nothing routed (the test-only
    /// pure-engine wrapper).
    #[serde(default = "no_routed_volume", with = "cmdr_fs::volume::stored_volume_id")]
    #[specta(type = String)]
    pub target_volume_id: VolumeId,
    /// How many matches an exclusion rule kept out of `total_count`: the
    /// system/build/cache tier (on unless `exclude_system_dirs: Some(false)`) plus
    /// any `!` excludes in the scope.
    ///
    /// Typed, and reported rather than swallowed. The default exclusions are right
    /// for "find my invoice" and exactly wrong for "where is my disk space going",
    /// where the caches ARE the answer — so a caller that doesn't know it's seeing
    /// a filtered count would state a wrong conclusion confidently. Zero when
    /// nothing was hidden.
    #[serde(default)]
    pub hidden_by_excludes: u32,
    /// How many of `hidden_by_excludes` ONLY the system/build/cache tier hid: the
    /// matches turning `exclude_system_dirs` off would bring back, which is what the
    /// dialog's "N matches hidden in boring folders" counts. A match a `!` exclude
    /// hides too isn't one of them. Zero when the tier is off.
    #[serde(default)]
    pub hidden_in_system_dirs: u32,
    /// Whether the drive's Finder tags could answer a query with tags in it.
    #[serde(default)]
    pub tag_coverage: TagCoverage,
}

/// Whether a drive's Finder tags could answer a query that names some.
///
/// [`AllRead`](Self::AllRead) for every query that names none: it's only worth a sentence to
/// somebody who asked by tag.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum TagCoverage {
    /// They could, as far as the rest of the coverage goes.
    #[default]
    AllRead,
    /// The index holds the drive's files and is still reading their tags, so a tagged file can be
    /// missing from the answer until that's done.
    StillReading,
    /// The index holds the tags of part of the drive, and nothing is reading the rest (it's
    /// unplugged, or indexing is off for it), so tagged files can be missing for good.
    PartlyRead,
    /// Cmdr has no tags for this drive (a server or a phone), so what the index covers can't match.
    NotKept,
}

/// One search hit.
///
/// `Serialize` is hand-written over a borrowed mirror that fills `shownSize`
/// from [`SearchResultEntry::shown_sizes`] at that moment.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchResultEntry {
    pub name: String,
    pub path: String,
    pub parent_path: String,
    pub is_directory: bool,
    pub size: Option<u64>,
    pub modified_at: Option<u64>,
    pub icon_id: String,
    /// Internal entry ID for batch dir_stats lookup. Not sent to frontend.
    #[serde(skip)]
    pub entry_id: i64,
    /// What the hit's Size cell shows under each "Size display" setting. Derived
    /// at serialization, never stored: in Rust, read [`SearchResultEntry::shown_sizes`].
    #[specta(type = ShownSizes)]
    pub shown_size: ShownOnWire,
    /// Its Finder tags, in the order they were added. Filled for the returned rows alone.
    #[serde(default)]
    pub tags: Vec<TagRef>,
}

impl SearchResultEntry {
    /// What the hit's Size cell shows under each "Size display" setting. A hit
    /// carries only a content size, so all three are it. A folder hit shows none:
    /// its `size` is the index's recursive total, which carries no "exact or lower
    /// bound" flag here, so its row shows `<dir>` and the footer adds 0 for it.
    pub fn shown_sizes(&self) -> ShownSizes {
        if self.is_directory {
            ShownSizes::default()
        } else {
            ShownSizes::of(self.size, None)
        }
    }
}

/// The wire shape of [`SearchResultEntry`], with `shownSize` filled in.
/// `bindings.ts` describes it from `SearchResultEntry`'s own derive.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchResultEntryWire<'a> {
    name: &'a str,
    path: &'a str,
    parent_path: &'a str,
    is_directory: bool,
    size: Option<u64>,
    modified_at: Option<u64>,
    icon_id: &'a str,
    shown_size: ShownSizes,
    #[serde(skip_serializing_if = "<[TagRef]>::is_empty")]
    tags: &'a [TagRef],
}

impl Serialize for SearchResultEntry {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Exhaustive, so a new field refuses to compile until the wire carries it.
        let SearchResultEntry {
            name,
            path,
            parent_path,
            is_directory,
            size,
            modified_at,
            icon_id,
            entry_id: _,
            shown_size: _,
            tags,
        } = self;
        SearchResultEntryWire {
            name,
            path,
            parent_path,
            is_directory: *is_directory,
            size: *size,
            modified_at: *modified_at,
            icon_id,
            shown_size: self.shown_sizes(),
            tags,
        }
        .serialize(serializer)
    }
}

/// Parsed search scope: which subtrees to include and which directory names/paths to exclude.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ParsedScope {
    pub include_paths: Vec<String>,
    pub exclude_patterns: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::volume::root_volume_id;

    // ── A hit's shown sizes ──────────────────────────────────────────

    fn hit(is_directory: bool, size: Option<u64>) -> SearchResultEntry {
        SearchResultEntry {
            name: "a".into(),
            path: "/a".into(),
            parent_path: "/".into(),
            is_directory,
            size,
            modified_at: None,
            icon_id: "file".into(),
            tags: Vec::new(),
            entry_id: 7,
            shown_size: Default::default(),
        }
    }

    #[test]
    fn a_file_hit_shows_its_content_size_under_every_setting() {
        let json = serde_json::to_value(hit(false, Some(400))).expect("serializes");
        assert_eq!(
            json["shownSize"],
            serde_json::json!({ "logical": 400, "physical": 400, "smart": 400, "onDiskDiffers": false })
        );
        assert!(json.get("entryId").is_none());
    }

    #[test]
    fn a_folder_hit_shows_no_size() {
        assert_eq!(hit(true, Some(2_500_000)).shown_sizes(), ShownSizes::default());
    }

    // ── The row ceiling ──────────────────────────────────────────────

    /// A query with everything defaulted except `limit`.
    fn query_with_limit(limit: u32) -> SearchQuery {
        SearchQuery {
            name_pattern: None,
            pattern_type: PatternType::Glob,
            min_size: None,
            max_size: None,
            modified_after: None,
            modified_before: None,
            is_directory: None,
            include_paths: None,
            exclude_dir_names: None,
            include_path_ids: None,
            limit,
            case_sensitive: None,
            sort_by: None,
            exclude_system_dirs: None,
            tags: Vec::new(),
            count_only: false,
            skip_index: false,
        }
    }

    #[test]
    fn limit_below_the_ceiling_is_untouched() {
        assert_eq!(query_with_limit(default_limit()).effective_limit(), 30);
        assert_eq!(query_with_limit(1).effective_limit(), 1);
    }

    #[test]
    fn limit_above_the_ceiling_gets_the_ceiling() {
        assert_eq!(
            query_with_limit(MAX_RESULT_ROWS + 1).effective_limit(),
            MAX_RESULT_ROWS as usize
        );
        assert_eq!(query_with_limit(u32::MAX).effective_limit(), MAX_RESULT_ROWS as usize);
    }

    #[test]
    fn the_ceiling_matches_the_frontend_snapshot_cap() {
        // `SNAPSHOT_ENTRIES_CAP` in `src/lib/search/snapshot-store.svelte.ts`. A promoted
        // snapshot consumes a whole result set, so a lower backend ceiling would decide
        // how many hits reach the pane.
        assert_eq!(MAX_RESULT_ROWS, 10_000);
    }

    // ── Serde round-trip ─────────────────────────────────────────────

    #[test]
    fn serde_roundtrip_search_query() {
        let query = SearchQuery {
            name_pattern: Some("*.pdf".to_string()),
            pattern_type: PatternType::Glob,
            min_size: Some(1024),
            max_size: None,
            modified_after: Some(1000),
            modified_before: None,
            is_directory: None,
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
        };
        let json = serde_json::to_string(&query).unwrap();
        assert!(json.contains("namePattern"));
        assert!(json.contains("patternType"));
        assert!(json.contains("minSize"));
        assert!(json.contains("modifiedAfter"));

        let deserialized: SearchQuery = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.name_pattern, Some("*.pdf".to_string()));
        assert_eq!(deserialized.pattern_type, PatternType::Glob);
        assert_eq!(deserialized.min_size, Some(1024));
        assert_eq!(deserialized.max_size, None);
    }

    #[test]
    fn serde_roundtrip_search_result() {
        let result = SearchResult {
            entries: vec![SearchResultEntry {
                name: "test.pdf".to_string(),
                path: "/Users/test_user_4/test.pdf".to_string(),
                parent_path: "~/test_user_4".to_string(),
                is_directory: false,
                size: Some(1024),
                modified_at: Some(1000),
                icon_id: "ext:pdf".to_string(),
                tags: Vec::new(),
                entry_id: 42,
                shown_size: Default::default(),
            }],
            total_count: 1,
            uncovered_scopes: Vec::new(),
            unresolved_scopes: Vec::new(),
            target_volume_id: root_volume_id(),
            tag_coverage: TagCoverage::AllRead,
            hidden_by_excludes: 0,
            hidden_in_system_dirs: 0,
        };
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("totalCount"));
        assert!(json.contains("isDirectory"));
        assert!(json.contains("modifiedAt"));
        assert!(json.contains("iconId"));
        assert!(json.contains("parentPath"));
        // entry_id is #[serde(skip)]: must not appear in JSON
        assert!(!json.contains("entryId"));

        let deserialized: SearchResult = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.total_count, 1);
        assert_eq!(deserialized.entries[0].name, "test.pdf");
    }

    #[test]
    fn serde_query_optional_fields_null() {
        let json = r#"{"limit":30}"#;
        let query: SearchQuery = serde_json::from_str(json).unwrap();
        assert_eq!(query.name_pattern, None);
        assert_eq!(query.pattern_type, PatternType::Glob);
        assert_eq!(query.min_size, None);
        assert_eq!(query.limit, 30);
    }

    #[test]
    fn serde_query_camel_case_from_frontend() {
        let json = r#"{"namePattern":"*.pdf","patternType":"glob","minSize":1024,"maxSize":null,"modifiedAfter":null,"modifiedBefore":null,"isDirectory":false,"limit":50}"#;
        let query: SearchQuery = serde_json::from_str(json).unwrap();
        assert_eq!(query.name_pattern, Some("*.pdf".to_string()));
        assert_eq!(query.min_size, Some(1024));
        assert_eq!(query.is_directory, Some(false));
        assert_eq!(query.limit, 50);
    }

    // ── Serde: new scope fields ─────────────────────────────────────

    #[test]
    fn serde_query_scope_fields_camel_case() {
        let json = r#"{"namePattern":"*.rs","patternType":"glob","includePaths":["/Users/test_user_4/projects"],"excludeDirNames":["node_modules",".git"],"limit":30}"#;
        let query: SearchQuery = serde_json::from_str(json).unwrap();
        assert_eq!(
            query.include_paths,
            Some(vec!["/Users/test_user_4/projects".to_string()])
        );
        assert_eq!(
            query.exclude_dir_names,
            Some(vec!["node_modules".to_string(), ".git".to_string()])
        );
    }

    #[test]
    fn serde_query_scope_fields_omitted() {
        let json = r#"{"limit":30}"#;
        let query: SearchQuery = serde_json::from_str(json).unwrap();
        assert_eq!(query.include_paths, None);
        assert_eq!(query.exclude_dir_names, None);
    }

    #[test]
    fn serde_parsed_scope_roundtrip() {
        let scope = ParsedScope {
            include_paths: vec!["/Users/test_user_4/projects".to_string()],
            exclude_patterns: vec!["node_modules".to_string(), ".git".to_string()],
        };
        let json = serde_json::to_string(&scope).unwrap();
        assert!(json.contains("includePaths"));
        assert!(json.contains("excludePatterns"));
        let deserialized: ParsedScope = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.include_paths, scope.include_paths);
        assert_eq!(deserialized.exclude_patterns, scope.exclude_patterns);
    }
}
