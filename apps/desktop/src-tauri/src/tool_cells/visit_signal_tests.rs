//! Which code names the stored visit signal. What an answer says of it: `apps/desktop/src-tauri/src/tool_cells/tests/visits_stay_home_tests.rs`.

use std::path::{Path, PathBuf};

/// The app's, the assistant's, and the tools' own code that names the stored visit signal, with why no agent, log, or report gets it
/// from there. A new file here is a new way out to think through, ❌ never a line to add in passing.
const READS_THE_VISIT_SIGNAL: [(&str, &str); 9] = [
    (
        "about/index.rs",
        "the card's Importance row, for the person and the card's own AI take, whose consent line names it, \
         and the reasons an agent's lookup gets instead, picked without either signal",
    ),
    (
        "app_lifecycle.rs",
        "has the last visits saved before the app quits, and reads none",
    ),
    (
        "commands/go_to_path.rs",
        "hands the store to `go_to_path/by_name.rs`, for two commands only the app's own window calls",
    ),
    ("commands/importance.rs", "records a visit and reads none"),
    (
        "drive_indexing.rs",
        "deletes a drive's visits when the person forgets it, and reads none",
    ),
    (
        "go_to_path/by_name.rs",
        "\"Go to folder\", for the person at the keyboard: rows in their order, never a count or a time",
    ),
    (
        "host_wiring/visits.rs",
        "builds the store at launch and hands its counts to the folder scorer, which stays on this machine",
    ),
    (
        "resources/importance.rs",
        "the match that leaves the two signals out of a folder's reasons",
    ),
    ("visits_host.rs", "holds the one store for the callers above"),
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
        crates.join("cmdr-agent/src"),
        crates.join("cmdr-agent-tools/src"),
        crates.join("cmdr-tools/src"),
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
                        "cmdr_visits",
                        "visits_host",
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
