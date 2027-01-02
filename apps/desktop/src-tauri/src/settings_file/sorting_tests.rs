//! The lists against the source: the real setting ids, file names, tables, and `localStorage` users,
//! read out of the code, so what nobody sorted fails here by name.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use super::*;

/// Names the scan finds that aren't in Cmdr's data folder, and what each is.
const NOT_STORES: &[(&str, &[&str])] = &[
    (
        "another program's file that Cmdr reads or watches out for",
        &[
            ".credentials.json",
            "claude_desktop_config.json",
            "mcp-config.json",
            "auth.json",
            "config.json",
            "credentials.tfrc.json",
            "package.json",
            "Thumbs.db",
            "ehthumbs.db",
            "ehthumbs_vista.db",
            "mirror_metadata_sqlite.db",
            "mirror_sqlite.db",
            "public.json",
            "applications",
            "globs2",
            "mime",
            "mimeapps.list",
            "mimeinfo.cache",
            "subclasses",
            "platform-tools",
            "imageres.dll",
            "shell32.dll",
            "notepad.exe",
            "Packages",
            ".hidden",
            ".git",
            "Google/DriveFS",
            "Library/CloudStorage",
        ],
    ),
    ("compiled in", &["policies.json", "verbs.json"]),
    ("the app itself, where Homebrew or the command's link has it", &["cmdr"]),
    ("in the app, beside the llama.cpp it ships", &[".version"]),
    (
        "in the cache, log, or temp folder, or in a test's",
        &[
            "{seq:03}_{direction}_{slug}.json",
            "cmdr.log",
            "cmdr-holder",
            "cmdr-update",
            "downloads",
            "multi-rename",
            ".cmdr-open-with-types",
            ".cmdr-quick-look-no-preview",
            "sample-file",
            "probe.db",
            "test-index.db",
            ".expected.json",
            "writer-{writers}-{i}.db",
            "cmdr-demo-operation-log-{}-{}.db",
            "{name}.labels.json",
            "{name}.scenario.json",
        ],
    ),
];

/// Files whose code never runs in a shipped Cmdr.
fn is_test_code(path: &Path) -> bool {
    static NAMES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"([/_]tests?|test_support|test_trees|testing|fixtures?|[/_](live_)?bench|real_image)\.rs$|/(tests?|testing|test_support|evals|fuzzing|golden|dev_fixtures)/|_tests?/")
            .expect("a valid pattern")
    });
    NAMES.is_match(&path.to_string_lossy().replace('\\', "/"))
}

fn rust_sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in cmdr_fs::dir_read::read_dir(dir)
        .expect("read a source folder")
        .flatten()
    {
        let path = entry.path();
        if path.is_dir() {
            rust_sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The shipped code of every Rust file, comments and trailing test modules cut.
fn shipped_rust() -> Vec<(PathBuf, String)> {
    static TESTS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^#\[cfg\((?:all\(|any\()?test[^\n]*\n(?:#\[[^\n]*\n)*(?:pub(?:\([a-z]+\))? )?mod \w+ \{")
            .expect("a valid pattern")
    });
    let mut files = Vec::new();
    rust_sources(&manifest_dir().join("src"), &mut files);
    for entry in cmdr_fs::dir_read::read_dir(manifest_dir().join("../../../crates"))
        .expect("read the crates")
        .flatten()
    {
        let src = entry.path().join("src");
        if src.is_dir() {
            rust_sources(&src, &mut files);
        }
    }
    files
        .into_iter()
        .filter(|path| !is_test_code(path) && !path.ends_with("settings_file/sorting.rs"))
        .map(|path| {
            let text = fs::read_to_string(&path)
                .expect("read a source file")
                .replace("\r\n", "\n");
            let shipped = TESTS.find(&text).map_or(text.as_str(), |tests| &text[..tests.start()]);
            let code = shipped
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            (path, code)
        })
        .collect()
}

/// What's joined onto a data folder by a constant's name (`data_dir.join(store::FOLDER)`): the
/// constant's text, from the same file, else from the module the name says, else every one of that name.
fn joined_by_constant(files: &[(PathBuf, String)]) -> BTreeSet<String> {
    let constant = Regex::new(r#"const (\w+): &(?:'static )?str\s*=\s*"([^"]*)""#).expect("a valid pattern");
    let joined =
        Regex::new(r"\w*dir\w*(?:\([^()]*\))?\??\)?\s*\.join\(\s*&?(?:(?:\w+::)*(\w+)::)?([A-Z][A-Z0-9_]+)\s*\)")
            .expect("a valid pattern");
    let constants: Vec<(&Path, String, String)> = files
        .iter()
        .flat_map(|(path, code)| {
            constant
                .captures_iter(code)
                .map(|hit| (path.as_path(), hit[1].to_string(), hit[2].to_string()))
        })
        .collect();
    let is_module = |path: &Path, module: &str| {
        let folder = path.parent().and_then(Path::file_name);
        path.file_stem().is_some_and(|name| name == module) || folder.is_some_and(|name| name == module)
    };
    let mut found = BTreeSet::new();
    for (path, code) in files {
        for hit in joined.captures_iter(code) {
            let named: Vec<_> = constants.iter().filter(|(_, name, _)| *name == hit[2]).collect();
            assert!(!named.is_empty(), "what is {} in {}?", &hit[2], path.display());
            let module = hit.get(1).map(|module| module.as_str());
            let texts = |fits: &dyn Fn(&Path) -> bool| -> Vec<String> {
                let fitting = named.iter().filter(|(at, _, _)| fits(at));
                fitting.map(|(_, _, text)| text.clone()).collect()
            };
            let nearest = [
                texts(&|at| at == path),
                texts(&|at| module.is_some_and(|module| is_module(at, module))),
                texts(&|_| true),
            ];
            found.extend(nearest.into_iter().find(|texts| !texts.is_empty()).unwrap_or_default());
        }
    }
    found
}

fn sorted_names(groups: &[Group]) -> Vec<&'static str> {
    groups.iter().flat_map(|(_, _, names)| names.iter().copied()).collect()
}

fn assert_no_repeats(names: &[&str]) {
    let distinct: BTreeSet<&&str> = names.iter().collect();
    let mut repeats = names.to_vec();
    for name in distinct {
        let at = repeats
            .iter()
            .position(|other| other == name)
            .expect("it's in the list");
        repeats.swap_remove(at);
    }
    assert!(repeats.is_empty(), "sorted twice: {repeats:?}");
}

/// The keys of the registry's typed index, which `settings-registry.test.ts` holds equal to the registry.
fn registry_ids() -> BTreeSet<&'static str> {
    const TYPES: &str = include_str!("../../../src/lib/settings/types.ts");
    let start = TYPES
        .find("export interface SettingsValues {")
        .expect("the interface is there");
    let body = &TYPES[start..];
    let body = &body[..body.find("\n}").expect("the interface ends")];
    body.lines()
        .filter_map(|line| line.trim().strip_prefix('\'')?.split_once("':"))
        .map(|(id, _)| id)
        .collect()
}

#[test]
fn every_setting_is_sorted_once() {
    let ids = registry_ids();
    assert!(ids.len() > 150, "the ids didn't read: {}", ids.len());
    let sorted = sorted_names(SETTINGS);
    assert_no_repeats(&sorted);
    let sorted: BTreeSet<&str> = sorted.into_iter().collect();
    let unsorted: Vec<_> = ids.difference(&sorted).collect();
    assert!(
        unsorted.is_empty(),
        "decide in `settings_file/sorting.rs` whether these go into a settings file: {unsorted:?}"
    );
    let gone: Vec<_> = sorted.difference(&ids).collect();
    assert!(gone.is_empty(), "no setting has these ids any more: {gone:?}");
}

#[test]
fn every_store_is_sorted_once() {
    // A data file's name, and a folder or file joined straight onto a data folder.
    let file = Regex::new(r#""([^"\s/\\]+\.(?:json|jsonl|db|enc|sqlite|dat))""#).expect("a valid pattern");
    let joined = Regex::new(r#"\w*dir\w*(?:\(\))?(?:\?|\))?\s*\.join\(\s*"([^"/\\]+)""#).expect("a valid pattern");
    let files = shipped_rust();
    let mut found = joined_by_constant(&files);
    for (_, code) in &files {
        for pattern in [&file, &joined] {
            found.extend(pattern.captures_iter(code).map(|hit| hit[1].to_string()));
        }
    }
    for expected in ["settings.json", "favorites.json", "main.db", "drops", "remote-edits"] {
        assert!(found.contains(expected), "the scan misses {expected}");
    }
    let stores = sorted_names(STORES);
    assert_no_repeats(&stores);
    let known: BTreeSet<&str> = NOT_STORES
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .chain(stores)
        .collect();
    let unsorted: Vec<_> = found.iter().filter(|name| !known.contains(name.as_str())).collect();
    assert!(
        unsorted.is_empty(),
        "decide in `settings_file/sorting.rs` whether these go into a settings file \
         (or name them in NOT_STORES here): {unsorted:?}"
    );
}

/// `main.db` stays whole. A table in it that a person fills by hand would be a store of its own.
#[test]
fn every_table_of_main_db_is_known_to_stay() {
    const STAYS: &[&str] = &[
        "agent_activity",
        "agent_inbox",
        "agent_inbox_v7",
        "conversations",
        "cost_meter",
        "messages",
        "messages_fts",
        "meta",
        "proposal_acceptances",
        "proposal_ops",
        "proposal_rename_evidence",
        "proposal_server_drafts",
        "proposal_sets",
        "proposals",
    ];
    let table = Regex::new(r"CREATE (?:VIRTUAL )?TABLE (?:IF NOT EXISTS )?(\w+)").expect("a valid pattern");
    let found: BTreeSet<String> = shipped_rust()
        .iter()
        .filter(|(path, _)| path.to_string_lossy().contains("cmdr-main-db"))
        .flat_map(|(_, code)| {
            table
                .captures_iter(code)
                .map(|hit| hit[1].to_string())
                .collect::<Vec<_>>()
        })
        .collect();
    let stays: BTreeSet<String> = STAYS.iter().map(ToString::to_string).collect();
    assert_eq!(found, stays);
}

#[test]
fn what_opens_or_protects_something_never_travels() {
    for id in [
        "ai.provider",
        "agents.enabled",
        "analytics.enabled",
        "updates.errorReports",
        "developer.mcpEnabled",
        "behavior.textEditorApp",
        "fileOperations.adbBinaryPath",
        "network.enabled",
        "fileOperations.useTrash",
        "fileOperations.skipConfirmation",
        "fileOperations.undatedOriginals",
        "sync.maxRemovalPercent",
        "operationLog.enabled",
    ] {
        assert_eq!(setting(id), Some(Sort::SetYourself), "{id}");
    }
    for id in [
        "analytics.email",
        "ai.cloudConsentRevokePending",
        "onboarding.termsAcceptedVersion",
    ] {
        assert_eq!(setting(id), Some(Sort::StaysHere), "{id}");
    }
    assert_eq!(setting("something.new"), None);
    assert_eq!(setting("__proto__"), None);
}

#[test]
fn a_backup_holds_every_file_an_import_writes() {
    let files = travelling_files();
    assert_eq!(files.len(), 11);
    assert!(files.iter().any(|file| file == "known-shares.json"));
}
