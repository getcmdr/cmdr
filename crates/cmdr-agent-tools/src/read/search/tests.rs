//! `search`'s cells over a fake live search: what each param becomes in the query, each refusal's
//! wire, and the facts an answer is spoken with. The shaping's own rules are `result/tests.rs`'s,
//! the placement's `placement_tests.rs`'s; the whole tool's bytes are pinned by the app's goldens
//! (`apps/desktop/src-tauri/src/tool_cells/tests/search_golden_tests.rs`).

use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{VolumeId, root_volume_id};
use std::path::Path;
use std::sync::Mutex;

use cmdr_search::TagCoverage;
use cmdr_search::run::{CoverageKind, SearchRunCoverage, WalkEnding};
use cmdr_search::translate::{FixedZone, LocalDays};
use serde_json::json;

use super::*;
use crate::host::{DiskAccess, DiskAccessFact};
use crate::refusal_tokens;
use crate::test_support::{TEST_RESULT_TOKENS, agent_call};

/// The one run a cell hands the host, and every call it saw.
struct FakeSearch {
    next: Mutex<Option<Result<LiveAnswer, LiveSearchError>>>,
    /// The folders a granted run says no index covers.
    not_indexed: Vec<String>,
    seen: Mutex<Vec<(SearchQuery, Option<VolumeId>, Duration)>>,
}

impl FakeSearch {
    fn answering(answer: Result<LiveAnswer, LiveSearchError>) -> Arc<Self> {
        Self::leaving(answer, Vec::new())
    }

    fn leaving(answer: Result<LiveAnswer, LiveSearchError>, not_indexed: Vec<String>) -> Arc<Self> {
        Arc::new(Self {
            next: Mutex::new(Some(answer)),
            not_indexed,
            seen: Mutex::new(Vec::new()),
        })
    }

    fn query(&self) -> SearchQuery {
        self.seen.lock().expect("the log").first().expect("a run").0.clone()
    }
}

impl LiveSearch for FakeSearch {
    fn run(
        &self,
        query: SearchQuery,
        on_index: Option<&VolumeId>,
        budget: Duration,
    ) -> Result<LiveAnswer, LiveSearchError> {
        self.seen
            .lock()
            .expect("the log")
            .push((query, on_index.cloned(), budget));
        self.next.lock().expect("the answer").take().expect("one run per cell")
    }

    fn run_within(
        &self,
        query: SearchQuery,
        on_index: Option<&VolumeId>,
        budget: Duration,
        _: Arc<dyn GrantedGround>,
    ) -> Result<(LiveAnswer, Vec<String>), LiveSearchError> {
        Ok((self.run(query, on_index, budget)?, self.not_indexed.clone()))
    }

    fn volume_of(&self, _: &SearchQuery, _: Option<&VolumeId>) -> Option<VolumeId> {
        Some(root_volume_id())
    }

    fn home_dir(&self) -> Option<String> {
        Some("/test_home".to_string())
    }
}

fn coverage() -> SearchRunCoverage {
    SearchRunCoverage {
        walk: WalkEnding::NothingToWalk,
        kind: CoverageKind::Covered,
        permission_denied: Vec::new(),
        off_limits: Vec::new(),
        declined: Vec::new(),
        still_covering: Vec::new(),
        unresolved_scopes: Vec::new(),
        uncovered_scopes: Vec::new(),
        abandoned_ground: false,
        abandoned_locations: 0,
        failed_roots: Vec::new(),
        tag_coverage: TagCoverage::AllRead,
        capped: false,
        target_volume_id: root_volume_id(),
        hidden_by_excludes: 0,
        hidden_in_system_dirs: 0,
    }
}

fn live(ending: AnswerEnding) -> LiveAnswer {
    LiveAnswer {
        target_volume_id: root_volume_id(),
        entries: Vec::new(),
        match_count: 0,
        dirs_found: 0,
        ending,
    }
}

fn settled() -> LiveAnswer {
    live(AnswerEnding::Settled(Box::new(coverage())))
}

/// The host's one calendar for a cell: UTC, so a date reads the same on every machine.
fn pinned_days() -> Arc<dyn LocalDays + Send + Sync> {
    Arc::new(FixedZone {
        today: time::macros::date!(2026 - 12 - 19),
        offset_secs: 0,
        switch_on: None,
    })
}

fn host_over(search: &Arc<FakeSearch>) -> Host {
    Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
        .days(pinned_days())
        .live_search(Arc::clone(search) as Arc<dyn LiveSearch>)
        .build()
}

/// A call's whole answer: the value, or the refusal's code, message, and data.
async fn call(host: &Host, params: Value) -> Value {
    match search(host, &agent_call(), &params).await {
        Ok(value) => value,
        Err(failure) => json!({ "code": failure.code, "message": failure.message, "data": failure.data }),
    }
}

// ── Each param becomes what the query says ───────────────────────────────────

#[tokio::test]
async fn every_param_reaches_the_query_as_its_own_typed_value() {
    let fake = FakeSearch::answering(Ok(settled()));
    let host = host_over(&fake);
    let answer = call(
        &host,
        json!({
            "pattern": "^inv", "patternType": "regex", "sizeMin": "1 MB", "sizeMax": "2 KiB",
            "modifiedAfter": "2025-01-01", "modifiedBefore": "2025-02-01", "type": "dir",
            "caseSensitive": true, "excludeSystemDirs": false, "sortBy": "size", "countOnly": true,
            "limit": 5_000, "maxWaitSeconds": 45,
        }),
    )
    .await;
    assert_eq!(answer["targetVolumeId"], json!("root"), "{answer}");

    let query = fake.query();
    assert_eq!(query.name_pattern.as_deref(), Some("^inv"));
    assert_eq!(query.pattern_type, PatternType::Regex);
    assert_eq!((query.min_size, query.max_size), (Some(1_000_000), Some(2_048)));
    assert_eq!(
        query.modified_after,
        Some(1_735_689_600),
        "midnight 2025-01-01 on the host's calendar"
    );
    assert_eq!(query.modified_before, Some(1_738_368_000));
    assert_eq!(query.is_directory, Some(true));
    assert_eq!(query.case_sensitive, Some(true));
    assert_eq!(query.exclude_system_dirs, Some(false));
    assert_eq!(query.sort_by, Some(SearchSort::Size));
    assert!(query.count_only);
    assert_eq!(query.limit, 200, "5,000 clamps to the house cap");
    let (_, on_index, budget) = fake.seen.lock().expect("the log")[0].clone();
    assert_eq!(on_index, None, "no volume named, so the host routes by the scope");
    assert_eq!(budget, Duration::from_secs(45));
}

#[tokio::test]
async fn a_bare_call_takes_the_defaults() {
    let fake = FakeSearch::answering(Ok(settled()));
    let host = host_over(&fake);
    call(&host, json!({})).await;
    let query = fake.query();
    assert_eq!(query.name_pattern, None);
    assert_eq!(query.pattern_type, PatternType::Glob);
    assert_eq!((query.is_directory, query.sort_by, query.limit), (None, None, 30));
    assert!(!query.count_only);
    assert_eq!(fake.seen.lock().expect("the log")[0].2, AGENT_WAIT_DEFAULT);
}

/// ⌘F reads plain text as words (#2674). An agent's text stays one piece of one name.
#[tokio::test]
async fn an_agents_plain_text_is_never_words() {
    for params in [
        json!({ "pattern": "app1 package" }),
        json!({ "pattern": "app1 package", "patternType": "glob" }),
    ] {
        let fake = FakeSearch::answering(Ok(settled()));
        call(&host_over(&fake), params).await;
        let query = fake.query();
        assert_eq!(query.name_pattern.as_deref(), Some("app1 package"));
        assert_eq!(query.pattern_type, PatternType::Glob);
    }
}

#[tokio::test]
async fn a_scope_is_parsed_against_the_hosts_home_folder() {
    let fake = FakeSearch::answering(Ok(settled()));
    let host = host_over(&fake);
    // No volume facts: a named scope has to be placed, so the host answers unavailable first.
    let refused = call(&host, json!({ "scope": "~/projects, !node_modules" })).await;
    assert_eq!(
        refused["data"],
        json!({ "refusal": "unavailable", "seam": "volumeFacts" })
    );
    assert_eq!(refused["code"], json!(-32603));
}

#[test]
fn the_row_limit_defaults_and_clamps_to_the_house_cap() {
    // `limit: 5000` once reached the engine untouched and serialized every row it found, which is
    // the payload that pushed a caller's turn out of its own prompt.
    assert_eq!(row_limit(None), DEFAULT_LIMIT);
    assert_eq!(row_limit(Some(5)), 5);
    assert_eq!(row_limit(Some(5_000)), MAX_LIMIT);
    assert_eq!(row_limit(Some(u64::MAX)), MAX_LIMIT);
    assert_eq!(row_limit(Some(0)), 1);
}

#[test]
fn the_wait_budget_defaults_and_clamps() {
    // The transport knob, not a policy one: it can't turn the walk off, and it can't hold a
    // caller's turn open indefinitely either.
    assert_eq!(wait_budget(None), AGENT_WAIT_DEFAULT);
    assert_eq!(wait_budget(Some(45)), Duration::from_secs(45));
    assert_eq!(wait_budget(Some(0)), Duration::from_secs(1));
    assert_eq!(wait_budget(Some(9_000)), AGENT_WAIT_MAX);
}

// ── Refusals ─────────────────────────────────────────────────────────────────

#[test]
fn every_refusal_speaks_its_token_its_facts_and_its_sentence() {
    let wires: Vec<(Value, String)> = SearchRefusal::every_variant()
        .iter()
        .map(|refusal| (wire(refusal), refusal.message()))
        .collect();
    assert_eq!(
        wires,
        vec![
            (
                json!({ "refusal": "badSize", "field": "sizeMin", "got": "lots" }),
                "Couldn't parse size: \"lots\". Use a format like \"1 MB\" (1,000,000 bytes) or \"500 KiB\" (512,000 bytes)."
                    .to_string()
            ),
            (
                json!({ "refusal": "badDate", "field": "modifiedAfter", "got": "yesterday" }),
                "Invalid date 'yesterday'".to_string()
            ),
            (
                json!({ "refusal": "scopeSpansVolumes", "volumeIds": ["root", "test-volume"] }),
                "A search covers one volume at a time. Narrow the scope to a single volume, or search them one by one."
                    .to_string()
            ),
            (
                json!({ "refusal": "outsideGrant", "field": "/volumeId", "path": "test-volume" }),
                "At /volumeId, 'test-volume' is outside the places you've been given, so Cmdr didn't look there."
                    .to_string()
            ),
            (json!({ "refusal": "queryRefused" }), "Invalid pattern".to_string()),
        ]
    );
}

#[test]
fn the_tools_tokens_are_in_the_crates_list() {
    let listed = refusal_tokens();
    for token in [
        "badDate",
        "badSize",
        "outsideGrant",
        "queryRefused",
        "scopeSpansVolumes",
    ] {
        assert!(listed.iter().any(|listed| listed == token), "`{token}` isn't listed");
    }
}

#[tokio::test]
async fn a_bad_size_names_its_field_and_what_it_got() {
    let host = host_over(&FakeSearch::answering(Ok(settled())));
    let refused = call(&host, json!({ "sizeMax": " 12 parsecs " })).await;
    assert_eq!(refused["code"], json!(-32602));
    assert_eq!(
        refused["data"],
        json!({ "refusal": "badSize", "field": "sizeMax", "got": " 12 parsecs " })
    );
    assert_eq!(
        refused["message"],
        json!(
            "Couldn't parse size: \"12 parsecs\". Use a format like \"1 MB\" (1,000,000 bytes) or \"500 KiB\" (512,000 bytes)."
        )
    );
}

#[tokio::test]
async fn a_date_before_the_epoch_is_refused_with_the_parsers_words() {
    let host = host_over(&FakeSearch::answering(Ok(settled())));
    let refused = call(&host, json!({ "modifiedBefore": "1969-12-31" })).await;
    assert_eq!(refused["message"], json!("Date '1969-12-31' is before unix epoch"));
    assert_eq!(
        refused["data"],
        json!({ "refusal": "badDate", "field": "modifiedBefore", "got": "1969-12-31" })
    );
}

/// Decoding is typed: an unknown `sortBy` is an `invalidParams` naming the field and what it takes
/// (the schema hand-off for Ask Cmdr), where the hand parser once refused it in its own words.
#[tokio::test]
async fn an_unknown_sort_is_an_invalid_param_never_a_default() {
    let host = host_over(&FakeSearch::answering(Ok(settled())));
    let refused = call(&host, json!({ "sortBy": "alphabetical" })).await;
    assert_eq!(refused["code"], json!(-32602));
    assert_eq!(refused["data"]["refusal"], json!("invalidParams"));
    assert_eq!(refused["data"]["field"], json!("sortBy"));
    assert_eq!(refused["data"]["got"], json!("alphabetical"));
}

#[tokio::test]
async fn a_scope_across_volumes_is_a_refusal_with_the_volumes() {
    let fake = FakeSearch::answering(Err(LiveSearchError::ScopeSpansVolumes {
        volume_ids: vec![test_volume_id("a"), test_volume_id("b")],
    }));
    let host = host_over(&fake);
    let refused = call(&host, json!({})).await;
    assert_eq!(refused["code"], json!(-32602));
    assert_eq!(
        refused["data"],
        json!({ "refusal": "scopeSpansVolumes", "volumeIds": ["a", "b"] })
    );
}

#[tokio::test]
async fn a_query_the_engine_refuses_is_the_callers_to_narrow() {
    let ending = AnswerEnding::Failed {
        error: SearchRunError::Query,
        message: "Invalid pattern: unclosed group".to_string(),
    };
    let host = host_over(&FakeSearch::answering(Ok(live(ending))));
    let refused = call(&host, json!({})).await;
    assert_eq!(refused["code"], json!(-32602));
    assert_eq!(refused["message"], json!("Invalid pattern: unclosed group"));
    assert_eq!(refused["data"], json!({ "refusal": "queryRefused" }));
}

/// What broke on this side isn't a refusal: no token, JSON-RPC's internal error.
#[tokio::test]
async fn an_index_that_wont_open_and_a_run_that_wont_start_are_internal() {
    let unreadable = AnswerEnding::Failed {
        error: SearchRunError::IndexUnreadable,
        message: "The index couldn't be read".to_string(),
    };
    for (outcome, message) in [
        (Ok(live(unreadable)), "The index couldn't be read"),
        (
            Err(LiveSearchError::CouldntStart(
                "Search couldn't start: no threads".to_string(),
            )),
            "Search couldn't start: no threads",
        ),
    ] {
        let host = host_over(&FakeSearch::answering(outcome));
        let failed = call(&host, json!({})).await;
        assert_eq!(failed["code"], json!(-32603));
        assert_eq!(failed["message"], json!(message));
        assert_eq!(failed["data"], Value::Null);
    }
}

#[tokio::test]
async fn a_host_without_a_live_search_says_so() {
    let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS).build();
    let refused = call(&host, json!({})).await;
    assert_eq!(
        refused["data"],
        json!({ "refusal": "unavailable", "seam": "liveSearch" })
    );
}

// ── What an answer is spoken with ────────────────────────────────────────────

/// A host whose Full Disk Access answer is one value.
struct Grant(bool);

impl DiskAccess for Grant {
    fn before_touch(&self, _place: &Path) -> DiskAccessFact {
        DiskAccessFact::Open
    }
    fn after_denial(&self, _place: &Path) -> DiskAccessFact {
        DiskAccessFact::Open
    }
    fn holds_full_disk_access(&self) -> bool {
        self.0
    }
}

fn refused_by_privacy() -> LiveAnswer {
    let mut refused = coverage();
    refused.permission_denied = vec!["/test_home/Documents".to_string()];
    live(AnswerEnding::Settled(Box::new(refused)))
}

#[tokio::test]
async fn full_disk_access_is_offered_only_while_the_host_lacks_it() {
    for (held, offered) in [(false, true), (true, false)] {
        let fake = FakeSearch::answering(Ok(refused_by_privacy()));
        let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
            .days(pinned_days())
            .live_search(fake as Arc<dyn LiveSearch>)
            .disk_access(Arc::new(Grant(held)))
            .build();
        let answer = call(&host, json!({})).await;
        let notes = answer["notes"].to_string();
        assert!(notes.contains("/test_home/Documents"), "{notes}");
        assert_eq!(notes.contains("Full Disk Access"), offered, "held = {held}: {notes}");
    }
}

/// A host that supplies no such fact can't promise a grant would help, so it offers none.
#[tokio::test]
async fn a_host_with_no_grant_fact_offers_no_advice() {
    let host = host_over(&FakeSearch::answering(Ok(refused_by_privacy())));
    let notes = call(&host, json!({})).await["notes"].to_string();
    assert!(!notes.contains("Full Disk Access"), "{notes}");
}

#[tokio::test]
async fn an_ai_search_answer_leads_with_the_translators_reading_and_caveat() {
    let host = host_over(&FakeSearch::answering(Ok(settled())));
    let query = serde_json::from_value(json!({
        "namePattern": "*invoice*", "minSize": null, "maxSize": null,
        "modifiedAfter": null, "modifiedBefore": null, "isDirectory": null
    }))
    .expect("a query");
    let searched = run_search(&host, query, Duration::from_secs(1))
        .await
        .unwrap_or_else(|failure| panic!("{failure:?}"));
    let answer = shape_ai_search(
        &host,
        searched,
        true,
        Some("Read 'invoices' as a name."),
        "name matches *invoice*".to_string(),
    )
    .expect("a host with a live search");
    assert_eq!(answer["interpretedQuery"], json!("name matches *invoice*"));
    assert_eq!(answer["notes"][0], json!("Note: Read 'invoices' as a name."));
    assert_eq!(answer["matchCountHuman"], json!("0 matches"));
}

// ── Under a grant ────────────────────────────────────────────────────────────

/// A grant of these folders, all on the boot disk.
#[derive(Debug)]
struct Given(&'static [&'static str]);

impl GrantedGround for Given {
    fn holds(&self, path: &str) -> bool {
        let below = |folder: &&str| path == *folder || path.starts_with(&format!("{folder}/"));
        self.0.iter().any(below)
    }

    fn leads_inside(&self, path: &str) -> bool {
        self.0.iter().any(|folder| folder.starts_with(path))
    }

    fn roots_on(&self, volume_id: &VolumeId) -> Vec<String> {
        match volume_id.as_str() {
            "root" => self.0.iter().map(|folder| (*folder).to_string()).collect(),
            _ => Vec::new(),
        }
    }

    fn leaves_out_below(&self, _: &str) -> bool {
        false
    }

    fn holding_ground_outside(&self, _: &VolumeId) -> Vec<String> {
        Vec::new()
    }
}

fn granted(folders: &'static [&'static str]) -> CallCtx {
    CallCtx {
        scope: Some(Arc::new(Given(folders))),
        ..agent_call()
    }
}

/// The boot disk alone, with an index that `standing` describes.
fn boot_disk_host(search: &Arc<FakeSearch>, standing: Option<IndexVolumeFact>) -> Host {
    use crate::read::missed::tests::{BootDisk, Standing};
    let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
        .days(pinned_days())
        .volume_facts(Arc::new(BootDisk))
        .live_search(Arc::clone(search) as Arc<dyn LiveSearch>);
    match standing {
        Some(standing) => host
            .index_reads(Arc::new(Standing(Arc::new(Mutex::new(standing)))))
            .build(),
        None => host.build(),
    }
}

/// With no scope, the search is of everything the grant opens on the boot disk, never of the disk.
#[tokio::test]
async fn a_granted_search_of_no_scope_covers_what_was_given_and_says_so() {
    let fake = FakeSearch::answering(Ok(settled()));
    let host = boot_disk_host(&fake, None);
    let answer = search(&host, &granted(&["/home/a", "/srv/b"]), &json!({ "pattern": "x" }))
        .await
        .expect("answers");
    let given: Vec<String> = ["/home/a", "/srv/b"].map(String::from).into();
    assert_eq!(fake.query().include_paths, Some(given));
    assert_eq!(answer["coverage"]["keptToGrant"], true);
    assert_eq!(answer["coverage"]["complete"], true);
    assert_eq!(answer["notes"], json!([granted::KEPT_TO_GRANT_NOTE]));
}

/// A rescan due outside says something changed there. One inside, or above what's inside, is the caller's.
#[tokio::test]
async fn a_granted_search_hears_of_no_change_outside() {
    let doubted = async |due: &str| {
        let host = boot_disk_host(
            &FakeSearch::answering(Ok(settled())),
            Some(IndexVolumeFact {
                enabled: true,
                freshness: Some(cmdr_index::Freshness::Fresh),
                signals_lost: false,
                rescans_due: vec![due.to_string()],
            }),
        );
        let answer = search(&host, &granted(&["/home/a"]), &json!({ "pattern": "x" })).await;
        answer.expect("answers")["coverage"].get("missedChanges").is_some()
    };
    assert!(doubted("/home/a/work").await);
    assert!(doubted("/home").await);
    assert!(!doubted("/home/b").await);
}

/// The folders no index covers are named up to a cap, and the count goes past it.
#[tokio::test]
async fn a_granted_search_names_the_folders_it_couldnt_search() {
    let folders: Vec<String> = (0..25).map(|n| format!("/home/a/{n:02}")).collect();
    let host = boot_disk_host(&FakeSearch::leaving(Ok(settled()), folders), None);
    let answer = search(&host, &granted(&["/home/a"]), &json!({ "pattern": "x" }))
        .await
        .expect("answers");
    let coverage = &answer["coverage"];
    assert_eq!(coverage["complete"], false);
    assert_eq!(coverage["notIndexed"].as_array().map(Vec::len), Some(20));
    assert_eq!(coverage["notIndexedCount"], 25);
    assert_eq!(answer["matchCountHuman"], "≥ 0 matches");
    let note = answer["notes"][1].as_str().expect("a note");
    assert!(note.contains("/home/a/19, and 5 more folders"), "{note}");
}
