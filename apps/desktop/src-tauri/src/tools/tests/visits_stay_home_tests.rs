//! How often and how recently a person visits a folder reaches no agent (`docs/security.md`
//! § Folder-importance visit signal): every read an agent can make, walked over a folder someone
//! visits a lot and over the same folder never visited, answers the same.
//!
//! The walk comes from the tool table and the resource registry, so a new tool or view is in it
//! the day it lands, and a new required parameter fails here until [`value_for`] has a value for it.
//! A tool whose own store isn't here (search's index, the photo index) only refuses in this walk, so
//! [`only_known_code_reads_the_visit_signal`] holds the code behind it: nothing but the places
//! listed there can put a visit into an answer, a log line, or a report.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cmdr_fs::testing::test_volume_id;
use cmdr_index::importance::testing::{ImportanceWriter, WeightRow, importance_db_path};
use cmdr_index::importance::{FolderSignals, PathClass, Score, SignalSet, Weights};
use serde_json::{Map, Value, json};
use tauri::Manager;
use tauri::test::MockRuntime;
use tokio_util::sync::CancellationToken;

use crate::test_support::{TestDir, capture_logs, ensure_system_drive_root_volume, isolate_secrets, native_app_path};
use crate::tools::resources::get_all_resources;
use crate::tools::table_tools;
use crate::tools::{Access, Caller, ToolCtx, agent_tool_declarations, execute_tool, tool_access, tool_schema};
use cmdr_main_db::types::TurnOrigin;
use cmdr_ui_state::PaneStateStore;

/// A count no other number in an answer looks like.
const VISITS: u32 = 48_211;
/// Days since the folder was last opened, as odd.
const OPENED_DAYS_AGO: u64 = 173;
/// Long past what a read of a scratch folder takes. A call still out then waits for a window, which
/// this test doesn't open, so the walk leaves it out.
const NO_ANSWER: Duration = Duration::from_secs(2);

/// What else there is to say about the visited folder. An answer names three reasons at most, so
/// visits show in one of two ways, and each needs its own folder to catch.
#[derive(Clone, Copy)]
enum Reasons {
    /// One reason besides visits: a reason about visits would be named.
    One,
    /// Three weak ones: a reason about visits would push one of them out.
    Three,
}

/// The visited folder, with the file and the places the walk asks about.
struct Fixture {
    scratch: TestDir,
    data_dir: TestDir,
    reasons: Reasons,
}

impl Fixture {
    fn new(reasons: Reasons) -> Self {
        let data_dir = isolate_secrets();
        // `cmdr://importance?path=` answers for the boot disk, which on a Windows CI runner isn't where
        // the temp folder is.
        ensure_system_drive_root_volume();
        let scratch = TestDir::on_system_drive("visits-stay-home");
        std::fs::create_dir(scratch.join("ledger")).expect("make the folder");
        std::fs::create_dir(scratch.join("atlas")).expect("make the other folder");
        std::fs::write(scratch.join("ledger/notes.txt"), "hello").expect("write the file");
        Self {
            scratch,
            data_dir,
            reasons,
        }
    }

    fn app_path(&self, relative: &str) -> String {
        native_app_path(self.scratch.join(relative)).wire().into_owned()
    }

    /// Stores the folder's score and signals. The score is the same whoever visited, since the
    /// ranking may leave: what's under test is everything else.
    fn store(&self, visited: bool) {
        let now = now_secs();
        const DAY: u64 = 86_400;
        let mut signals = FolderSignals::neutral();
        signals.path_class = PathClass::UserContent;
        let mut busy = signals.clone();
        let opened_days_ago = match self.reasons {
            Reasons::One => OPENED_DAYS_AGO,
            Reasons::Three => {
                // Changed long ago and nearly all one type: both weigh less than the two about visits.
                signals.mtime_secs = Some(now - 60 * DAY - DAY / 2);
                signals.file_count = 9;
                signals.distinct_extension_count = 1;
                busy = signals.clone();
                1
            }
        };
        busy.visit_count = Some(VISITS);
        busy.last_used_secs = Some(now - opened_days_ago * DAY);
        let score: Score = cmdr_index::importance::score(&busy, &SignalSet::all(), &Weights::default(), now);
        let stored = if visited { &busy } else { &signals };

        let in_store = |relative: &str| {
            let folder = self.app_path(relative);
            cmdr_agent_tools::place::to_store_path(&folder, &fs_root(&folder)).expect("on the disk")
        };
        let store_path = in_store("ledger");
        // Never visited, and level with it: a tie broken by visits would put it second.
        let level = WeightRow {
            path: in_store("atlas"),
            score: score.value(),
            signals_json: serde_json::to_string(&signals).expect("signals serialize"),
        };
        let data_dir: &Path = self.data_dir.as_ref();
        let writer = ImportanceWriter::spawn(
            &importance_db_path(data_dir, &test_volume_id("root")),
            Some(&data_dir.join("visits-root.db")),
        )
        .expect("spawn the writer");
        if visited {
            for _ in 0..12 {
                writer.record_visit(&store_path, now).expect("record a visit");
            }
        }
        writer
            .write_weights(
                1,
                vec![
                    WeightRow {
                        path: store_path,
                        score: score.value(),
                        signals_json: serde_json::to_string(stored).expect("signals serialize"),
                    },
                    level,
                ],
            )
            .expect("write");
        writer.flush_blocking().expect("flush");
        writer.shutdown();
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_secs()
}

/// The volume root of an app path: `/`, or `C:/`.
fn fs_root(app_path: &str) -> String {
    match app_path.split_once(":/") {
        Some((drive, _)) => format!("{drive}:/"),
        None => "/".to_string(),
    }
}

/// Whether a class of tool hands an agent what Cmdr knows. The others change something and answer
/// with an acknowledgment. Exhaustive, so a new class is a decision here.
fn answers_with_what_cmdr_knows(access: Access) -> bool {
    match access {
        Access::Read | Access::ReadContents | Access::AskCmdrOnly(_) => true,
        Access::Propose
        | Access::Memory
        | Access::Session
        | Access::AppState
        | Access::Initiate
        | Access::LightWrite
        | Access::Sensitive
        | Access::GrantRequest
        | Access::DevOnly(_) => false,
    }
}

/// What the walk passes for a parameter: the visited folder wherever a place goes. `None` for one
/// that names no place.
fn value_for(fixture: &Fixture, name: &str) -> Option<Value> {
    let folder = fixture.app_path("ledger");
    let file = fixture.app_path("ledger/notes.txt");
    Some(match name {
        "path" | "under" | "scope" => json!(folder),
        "paths" => json!([folder]),
        "files" => json!([file]),
        "left" | "right" => json!({ "path": folder }),
        "pattern" | "query" => json!("ledger"),
        _ => return None,
    })
}

/// A value for a required parameter that names no place.
fn filler_for(tool: &str, name: &str) -> Value {
    match name {
        "operationId" => json!("op-none"),
        "groupId" => json!(1),
        "reason" => json!("nothing here"),
        "condition" => json!("path"),
        "name" => json!("important_folders"),
        "names" => json!(["important_folders", "folder_importance"]),
        "params" => json!({}),
        _ => panic!("`{tool}` takes a new required parameter, `{name}`: say what this walk passes for it"),
    }
}

/// Every call the walk makes of one tool: with only what it requires, with every place filled in,
/// and with every switch on too.
fn calls_of(fixture: &Fixture, tool: &str) -> Vec<Value> {
    if tool == "read_resource" {
        return view_uris(fixture)
            .into_iter()
            .map(|uri| json!({ "uri": uri }))
            .collect();
    }
    let schema = tool_schema(tool).expect("a table entry has a schema");
    let required: Vec<&str> = schema["required"]
        .as_array()
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let empty = Map::new();
    let properties = schema["properties"].as_object().unwrap_or(&empty);

    let mut least = Map::new();
    for name in &required {
        let value = value_for(fixture, name).unwrap_or_else(|| filler_for(tool, name));
        least.insert((*name).to_string(), value);
    }
    let mut placed = least.clone();
    for (name, property) in properties {
        if let Some(value) = value_for(fixture, name) {
            let value = if property["type"] == "array" && !value.is_array() {
                json!([value])
            } else {
                value
            };
            placed.insert(name.clone(), value);
        }
    }
    let mut switched = placed.clone();
    for (name, property) in properties {
        if property["type"] == "boolean" {
            switched.insert(name.clone(), json!(true));
        }
    }
    let mut calls: Vec<Value> = Vec::new();
    for call in [least, placed, switched].map(Value::Object) {
        if !calls.contains(&call) {
            calls.push(call);
        }
    }
    calls
}

/// Every `cmdr://` view, bare and with each query one of them takes.
fn view_uris(fixture: &Fixture) -> Vec<String> {
    let folder = fixture.app_path("ledger");
    let queries = [
        String::new(),
        "?volume=root".to_string(),
        format!("?path={folder}"),
        "?top=5".to_string(),
        format!("?top=5&under={folder}"),
        "?threshold=0.1&volume=root".to_string(),
    ];
    get_all_resources()
        .iter()
        .flat_map(|view| queries.iter().map(move |query| format!("{}{query}", view.uri)))
        .collect()
}

/// One call an agent can make.
#[derive(Debug, Clone)]
struct Call {
    tool: String,
    params: Value,
    caller: Caller,
}

impl Call {
    fn name(&self) -> String {
        format!("{} {} for {:?}", self.tool, self.params, self.caller)
    }

    /// What the agent reads back, a refusal included. `None`: nothing came in time.
    async fn answer(&self, app: &tauri::AppHandle<MockRuntime>) -> Option<String> {
        let ctx = ToolCtx::for_test(self.caller, CancellationToken::new());
        let answer = tokio::time::timeout(NO_ANSWER, execute_tool(app, &ctx, &self.tool, &self.params)).await;
        Some(match answer.ok()? {
            Ok(value) => value.to_string(),
            Err(refused) => format!("refused: {} {:?}", refused.message, refused.data),
        })
    }
}

/// Every read an agent can make of the fixture.
fn every_call(fixture: &Fixture) -> Vec<Call> {
    let callers = [
        Caller::Agent {
            origin: TurnOrigin::Text,
        },
        Caller::External { direct: true },
    ];
    let mut calls = Vec::new();
    for tool in table_tools() {
        if !answers_with_what_cmdr_knows(tool_access(&tool.name).expect("listed")) {
            continue;
        }
        for params in calls_of(fixture, &tool.name) {
            for caller in callers {
                calls.push(Call {
                    tool: tool.name.clone(),
                    params: params.clone(),
                    caller,
                });
            }
        }
    }
    calls
}

/// The calls that answer at all, asked together: one that waits for a window waits only once.
async fn answering(app: &tauri::AppHandle<MockRuntime>, calls: Vec<Call>) -> Vec<Call> {
    let answers = futures_util::future::join_all(calls.iter().map(|call| call.answer(app))).await;
    calls
        .into_iter()
        .zip(answers)
        .filter_map(|(call, answer)| answer.map(|_| call))
        .collect()
}

/// Each call's answer, by call, asked one at a time: two reads of one drive at once answer
/// differently.
async fn walk(app: &tauri::AppHandle<MockRuntime>, calls: &[Call]) -> BTreeMap<String, String> {
    let mut answers = BTreeMap::new();
    for call in calls {
        answers.insert(call.name(), call.answer(app).await.unwrap_or_default());
    }
    answers
}

/// The answers about the ranking, which prove the walk reached the stored folder.
fn answers_of<'a>(walked: &'a BTreeMap<String, String>, call: &str) -> Vec<&'a String> {
    walked
        .iter()
        .filter(|(made, _)| made.starts_with(call))
        .map(|(_, answer)| answer)
        .collect()
}

#[test]
fn no_answer_an_agent_gets_depends_on_how_often_or_when_a_folder_was_visited() {
    walk_both_ways(Reasons::One);
}

#[test]
fn no_answer_an_agent_gets_misses_a_reason_that_visits_pushed_out() {
    walk_both_ways(Reasons::Three);
}

fn walk_both_ways(reasons: Reasons) {
    let fixture = Fixture::new(reasons);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");

    let ((never, leaks, visited), logs) = capture_logs(|| {
        let app = tauri::test::mock_app();
        app.manage(PaneStateStore::new());
        fixture.store(false);
        let calls = runtime.block_on(answering(app.handle(), every_call(&fixture)));
        let never = runtime.block_on(walk(app.handle(), &calls));
        fixture.store(true);
        let visited = runtime.block_on(walk(app.handle(), &calls));

        // Never visited again: an answer that doesn't come back changes by itself (a clock, a memory
        // reading), so it's held to the numbers below alone.
        let differing: Vec<Call> = calls
            .into_iter()
            .filter(|call| never[&call.name()] != visited[&call.name()])
            .collect();
        fixture.store(false);
        let mut back = runtime.block_on(walk(app.handle(), &differing));
        back.retain(|call, answer| never[call] == *answer);
        (never, back, visited)
    });

    let leaks: Vec<String> = leaks
        .into_keys()
        .map(|call| {
            format!(
                "{call}\n  never visited: {}\n  visited: {}",
                never[&call], visited[&call]
            )
        })
        .collect();
    assert!(leaks.is_empty(), "visits show in:\n{}", leaks.join("\n"));

    for (call, holds) in [
        ("important_folders {}", "userContent"),
        ("folder_importance ", "userContent"),
        ("about_item ", "userContent"),
        ("read_resource {\"uri\":\"cmdr://importance?path=", "userContent"),
        ("read_resource {\"uri\":\"cmdr://importance?top=5\"", "userContent"),
        ("read_resource {\"uri\":\"cmdr://importance?threshold=", "userContent"),
    ] {
        let answers = answers_of(&visited, call);
        assert!(!answers.is_empty(), "the walk never made `{call}`");
        for answer in answers {
            assert!(answer.contains(holds), "`{call}` didn't reach the folder: {answer}");
        }
    }

    let logged = logs
        .iter()
        .map(|record| ("cmdr.log".to_string(), record.message.clone()));
    for (from, text) in visited.into_iter().chain(logged) {
        for tell in [
            VISITS.to_string(),
            "48,211".to_string(),
            format!("{OPENED_DAYS_AGO}d ago"),
        ] {
            assert!(!text.contains(&tell), "{from} says `{tell}`: {text}");
        }
    }
}

/// What a tool or a view says about itself never offers visits either (the agent's own prompts:
/// `agent/prompts/mod.rs`).
#[test]
fn no_tool_or_view_description_offers_visits() {
    let declared = format!("{:?}", agent_tool_declarations());
    let views: String = get_all_resources()
        .iter()
        .map(|view| view.description.clone())
        .collect();
    for text in [declared, crate::tools::deferred_tool_lines(), views] {
        assert!(!text.to_lowercase().contains("visit"), "{text}");
    }
}

/// The app's own code that names the stored visit signal, with why no agent, log, or report gets it
/// from there. A new file here is a new way out to think through, ❌ never a line to add in passing.
const READS_THE_VISIT_SIGNAL: [(&str, &str); 2] = [
    (
        "about/index.rs",
        "the card's Importance row, for the person and the card's own AI take, whose consent line names it, \
         and the reasons an agent's lookup gets instead, picked without either signal",
    ),
    (
        "tools/resources/importance.rs",
        "the match that leaves the two signals out of a folder's reasons",
    ),
];

fn rust_files(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in cmdr_fs::dir_read::read_dir(folder).expect("a source folder") {
        let path = entry.expect("readable").path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    files
}

#[test]
fn only_known_code_reads_the_visit_signal() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../crates");
    let mut found = Vec::new();
    for root in [
        src,
        crates.join("cmdr-agent-tools/src"),
        crates.join("cmdr-search/src"),
        crates.join("cmdr-operation-log/src"),
        crates.join("cmdr-suggested-ops/src"),
        crates.join("cmdr-main-db/src"),
        crates.join("cmdr-agent-memory/src"),
        crates.join("cmdr-ui-state/src"),
    ] {
        for path in rust_files(&root) {
            let relative = path
                .strip_prefix(&root)
                .expect("under the root")
                .to_string_lossy()
                .replace('\\', "/");
            if relative.contains("test") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("readable source");
            // Up to the file's own test module, and code only.
            let code = source.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
            let names_it = code
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .any(|line| {
                    [
                        "visit_count",
                        "VisitActivity",
                        "visitActivity",
                        "last_visit",
                        "visits_db",
                        "VolumeStore::Visits",
                        ".contributions",
                    ]
                    .iter()
                    .any(|name| line.contains(name))
                });
            if names_it {
                found.push(relative);
            }
        }
    }
    found.sort();
    assert_eq!(found, READS_THE_VISIT_SIGNAL.map(|(file, _)| file));
}
