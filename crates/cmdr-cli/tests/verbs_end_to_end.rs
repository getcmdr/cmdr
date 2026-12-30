//! `cmdr <verb>` as a shell runs it: the built command, a folder to run it in, and a stand-in for Cmdr on
//! the agent socket that writes down what it hears. The rule every test here holds: a command line that's
//! wrong in any way reaches nobody.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc::{self, Receiver};

use cmdr_cli::address::{socket_dir, socket_path};
use cmdr_cli::answer_code::{CAPABILITY, META_KEY};
use serde_json::{Value, json};
// The package's other dependencies, which its library and binary use.
use libc as _;
use {serde as _, sha2 as _};

/// A data folder short enough for a socket's address, with a Cmdr on it.
struct Cmdr {
    data: tempfile::TempDir,
    work: tempfile::TempDir,
    calls: Receiver<Value>,
}

/// What the stand-in does with a `tools/call`.
#[derive(Clone)]
enum Does {
    Answers(Value),
    HangsUp,
}

impl Cmdr {
    fn that(does: Does) -> Self {
        let short = || {
            tempfile::Builder::new()
                .prefix("cv")
                .tempdir_in("/tmp")
                .expect("tempdir")
        };
        let (data, work) = (short(), short());
        std::fs::create_dir(socket_dir(data.path())).expect("mkdir");
        std::fs::set_permissions(socket_dir(data.path()), std::fs::Permissions::from_mode(0o700)).expect("chmod");
        let listener = UnixListener::bind(socket_path(data.path())).expect("bind");
        let (heard, calls) = mpsc::channel();
        // Ends with the test's process.
        std::thread::spawn(move || {
            for connection in listener.incoming() {
                let mut connection = connection.expect("a connection");
                let lines = BufReader::new(connection.try_clone().expect("clone")).lines();
                // Heard before the answer goes out, so it's there once the command ends.
                let _ = heard.send(json!("connected"));
                for line in lines.map_while(Result::ok) {
                    let message: Value = serde_json::from_str(&line).expect("JSON");
                    let mut reply = json!({ "jsonrpc": "2.0", "id": message["id"] });
                    match message["method"].as_str() {
                        Some("initialize") => {
                            reply["result"] = json!({ "capabilities": { "experimental": { CAPABILITY: {} } } });
                        }
                        Some("tools/call") => {
                            let _ = heard.send(message["params"].clone());
                            let Does::Answers(answer) = &does else { break };
                            for (key, value) in answer.as_object().expect("an object") {
                                reply[key] = value.clone();
                            }
                        }
                        _ => continue,
                    }
                    writeln!(connection, "{reply}").expect("write");
                }
            }
        });
        Self { data, work, calls }
    }

    fn answering(text: &Value, exit: u8) -> Self {
        Self::that(Does::Answers(json!({ "result": {
            "content": [{ "type": "text", "text": text.to_string() }],
            "_meta": { META_KEY: exit },
        }})))
    }

    fn run(&self, line: &[&str]) -> Output {
        command(self.data.path())
            .args(line)
            .current_dir(self.work.path())
            .output()
            .expect("the command runs")
    }

    /// Every `tools/call` it heard, or an empty list with nobody ever connecting.
    fn heard(&self) -> Vec<Value> {
        self.calls.try_iter().collect()
    }

    /// The folder the command runs in, as the OS names it.
    fn here(&self, name: &str) -> String {
        let folder = self.work.path().canonicalize().expect("a real folder");
        folder.join(name).to_str().expect("Unicode").to_string()
    }
}

fn command(data: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cmdr-cli"));
    command.env("CMDR_DATA_DIR", data).env_remove("CMDR_BUNDLE_ID");
    command
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("UTF-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("UTF-8")
}

#[test]
fn a_verb_asks_its_tool_with_the_exact_paths_and_prints_the_answer() {
    let cmdr = Cmdr::answering(&json!({ "miss": "notFound" }), 6);
    let name = "two  spaces\nand a line 'é'";
    let output = cmdr.run(&["size", name, "--", "-rf", "--json"]);
    assert_eq!(output.status.code(), Some(6), "{}", stderr(&output));
    let paths = [cmdr.here(name), cmdr.here("-rf"), cmdr.here("--json")];
    assert_eq!(
        cmdr.heard(),
        [
            json!("connected"),
            json!({ "name": "folder_sizes", "arguments": { "paths": paths } })
        ]
    );
    assert_eq!(
        serde_json::from_str::<Value>(&stdout(&output)).expect("JSON"),
        json!({ "miss": "notFound" })
    );
}

/// `cmdr copy a b && rm a`: the copy has only begun, so the `rm` must not run.
#[test]
fn a_copy_that_only_started_stops_what_follows_it() {
    let cmdr = Cmdr::answering(&json!({ "started": "copy", "operationId": "op-1" }), 10);
    let output = cmdr.run(&["copy", "a", "b", "--json"]);
    assert_eq!(output.status.code(), Some(10));
    assert!(stderr(&output).contains("not done yet"), "{}", stderr(&output));
    assert_eq!(stdout(&output).lines().count(), 1);
}

#[test]
fn a_wrong_command_line_reaches_nobody() {
    let cmdr = Cmdr::answering(&json!({}), 0);
    std::fs::write(cmdr.work.path().join("~"), "x").expect("a file named ~");
    for line in [
        &["trash"][..],
        &["trash", ""],
        &["trash", "a", "--froce"],
        &["trash", "a", "-r"],
        &["trash", "~"],
        &["trash", "a", "--volume-id", "vol-1"],
        &["copy", "a"],
        &["copy", "a", "b", "--on-conflict=overwrite"],
        &["copy", "a", "b", "--no-wait"],
        &["copy", "a", "b", "--help"],
        &["mkdir", "a/"],
        &["list", "a", "b"],
    ] {
        let output = cmdr.run(line);
        assert_eq!(output.status.code(), Some(2), "{line:?}: {}", stderr(&output));
        assert_eq!(stdout(&output), "", "{line:?}");
        let with_json = cmdr.run(&[line, &["--json"]].concat());
        assert_eq!(with_json.status.code(), Some(2), "{line:?}");
        let said: Value = serde_json::from_str(&stdout(&with_json)).expect("one JSON object");
        assert!(said["refusal"].is_null() && said["message"].is_string(), "{said}");
    }
    assert_eq!(cmdr.heard(), Vec::<Value>::new());
}

#[test]
fn a_name_with_odd_bytes_reaches_nobody() {
    use std::os::unix::ffi::OsStrExt;
    let cmdr = Cmdr::answering(&json!({}), 0);
    let output = command(cmdr.data.path())
        .arg("trash")
        .arg(std::ffi::OsStr::from_bytes(b"/tmp/\xff"))
        .output()
        .expect("the command runs");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(cmdr.heard(), Vec::<Value>::new());
}

/// A typo, a path, and a word that has no verb yet are what they were before verbs: the script's. Outside a
/// bundle there's none, so the command says no.
#[test]
fn a_first_word_that_isnt_a_verb_reaches_nobody_over_the_socket() {
    let cmdr = Cmdr::answering(&json!({}), 0);
    for line in [
        &["trahs", "a"][..],
        &["Trash", "a"],
        &["./trash"],
        &["--", "trash", "a"],
        &["rollback", "op-1"],
        &["--json", "trash", "a"],
        &[],
    ] {
        let output = cmdr.run(line);
        assert_ne!(output.status.code(), Some(0), "{line:?}");
    }
    assert_eq!(cmdr.heard(), Vec::<Value>::new());
}

#[test]
fn a_connection_that_breaks_after_the_call_is_nobody_knows() {
    let cmdr = Cmdr::that(Does::HangsUp);
    let output = cmdr.run(&["trash", "a", "--json"]);
    assert_eq!(output.status.code(), Some(11));
    let said: Value = serde_json::from_str(&stdout(&output)).expect("JSON");
    assert_eq!(said["refusal"], "outcomeUnknown");
}

#[test]
fn with_no_cmdr_to_reach_a_verb_says_why() {
    let data = tempfile::Builder::new()
        .prefix("cv")
        .tempdir_in("/tmp")
        .expect("tempdir");
    let output = command(data.path())
        .args(["volumes", "--json"])
        .output()
        .expect("the command runs");
    assert_eq!(output.status.code(), Some(7));
    let said: Value = serde_json::from_str(&stdout(&output)).expect("JSON");
    assert_eq!(said["refusal"], "cmdrNotRunning");
}

// ── The bundle's script, which a link from before the binary points at ───────

/// `<dir>/Cmdr.app` with the real script, and a stand-in for the binary that prints its words.
fn bundle(dir: &Path) -> PathBuf {
    let contents = dir.join("Cmdr.app/Contents");
    std::fs::create_dir_all(contents.join("Resources/bin")).expect("mkdir");
    std::fs::create_dir_all(contents.join("Helpers")).expect("mkdir");
    std::fs::write(contents.join("Info.plist"), "<plist/>").expect("write");
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop/src-tauri/resources/bin/cmdr");
    let script = contents.join("Resources/bin/cmdr");
    std::fs::copy(real, &script).expect("copy");
    let binary = contents.join("Helpers/cmdr");
    std::fs::write(&binary, "#!/bin/sh\nprintf '[%s]' \"$@\"\n").expect("write");
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    script
}

fn run_script(script: &Path, folder: &Path, line: &[&str]) -> Output {
    Command::new("sh")
        .arg(script)
        .args(line)
        .current_dir(folder)
        .env_remove("CMDR_BUNDLE_ID")
        .output()
        .expect("the script runs")
}

#[test]
fn the_script_hands_a_verb_over_word_for_word() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = bundle(dir.path());
    let output = run_script(&script, dir.path(), &["copy", "a  b", "*", "", "--", "-x"]);
    assert_eq!(stdout(&output), "[copy][a  b][*][][--][-x]", "{}", stderr(&output));
    assert_eq!(stdout(&run_script(&script, dir.path(), &["mcp"])), "[mcp]");
}

#[test]
fn a_folder_with_a_verbs_name_still_opens() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = bundle(dir.path());
    std::fs::create_dir(dir.path().join("copy")).expect("mkdir");
    // The first word is the option here, so what follows is a path as it always was.
    for line in [
        &["--print-url", "./copy"][..],
        &["--print-url", "copy"],
        &["--print-url", "--", "copy"],
    ] {
        let output = run_script(&script, dir.path(), line);
        assert!(
            stdout(&output).starts_with("cmdr-cli://open?path="),
            "{line:?}: {}",
            stderr(&output)
        );
    }
}

#[test]
fn the_script_says_that_a_typo_is_no_verb() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = bundle(dir.path());
    let output = run_script(&script, dir.path(), &["trahs", "a.txt"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("no 'trahs' verb"), "{}", stderr(&output));
    let path = run_script(&script, dir.path(), &["./trahs"]);
    assert!(!stderr(&path).contains("verb"), "{}", stderr(&path));
}
