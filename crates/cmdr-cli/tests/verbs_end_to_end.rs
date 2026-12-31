//! `cmdr <verb>` as a shell runs it: the built command, a folder to run it in, and a stand-in for Cmdr on
//! the agent socket that writes down what it hears. The rule every test here holds: a command line that's
//! wrong in any way reaches nobody.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc::{self, Receiver};

use cmdr_cli::address::{socket_dir, socket_path};
use cmdr_cli::answer_code::{CAPABILITY, META_KEY, SIZE_UNITS, WAIT_KEY};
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
    /// Starts a job, and settles it at the first wait, or once it's cancelled.
    Copies {
        until_cancelled: bool,
    },
}

/// A tool's answer with its code, and the jobs it leaves going.
fn answer(text: &Value, exit: u8, jobs: Value) -> Value {
    json!({ "result": {
        "content": [{ "type": "text", "text": text.to_string() }],
        "_meta": { META_KEY: exit, WAIT_KEY: jobs },
    }})
}

/// What each call gets while a copy runs: the number of the call, or an older one's, with its answer.
fn copy_answers(call: &Value, until_cancelled: bool, waiting: &mut Value) -> Vec<(Value, Value)> {
    let id = call["id"].clone();
    let ended = |ending: &str, exit| {
        let status = json!({ "operationId": "op-1", "state": "settled", "outcome": { "ending": ending } });
        answer(&status, exit, Value::Null)
    };
    match call["params"]["name"].as_str() {
        Some("copy") => {
            let started = json!({ "started": "copy", "operationId": "op-1" });
            vec![(
                id,
                answer(&started, 10, json!({ "operationIds": ["op-1"], "exit": null })),
            )]
        }
        Some("operation_status") if until_cancelled => {
            *waiting = id;
            vec![]
        }
        Some("operation_status") => vec![(id, ended("completed", 0))],
        Some("queue") => vec![
            (id, answer(&json!({ "action": "cancel" }), 10, Value::Null)),
            (waiting.take(), ended("cancelled", 9)),
        ],
        other => panic!("nobody asks for {other:?}"),
    }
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
                let mut waiting = Value::Null;
                for line in lines.map_while(Result::ok) {
                    let message: Value = serde_json::from_str(&line).expect("JSON");
                    let mut reply = json!({ "jsonrpc": "2.0", "id": message["id"] });
                    match message["method"].as_str() {
                        Some("initialize") => {
                            reply["result"] =
                                json!({ "capabilities": { "experimental": { CAPABILITY: { SIZE_UNITS: "binary" } } } });
                        }
                        Some("tools/call") => {
                            let _ = heard.send(message["params"].clone());
                            if let Does::Copies { until_cancelled } = does {
                                for (id, mut said) in copy_answers(&message, until_cancelled, &mut waiting) {
                                    said["id"] = id;
                                    // The command may be gone by now.
                                    let _ = writeln!(connection, "{said}");
                                }
                                continue;
                            }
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
    // On, so a run of these tests in a release build holds the same.
    command
        .env("CMDR_DATA_DIR", data)
        .env("CMDR_CLI_VERBS", "1")
        .env_remove("CMDR_BUNDLE_ID");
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
    // Past `--`, `--json` is a name, so this is what a person reads.
    assert_eq!(stdout(&output), "miss: notFound\n");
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

/// `line` and what a script does after it, in a real shell: whether that ran, and what stderr said.
fn what_follows(cmdr: &Cmdr, line: &str) -> (bool, String) {
    let after = cmdr.work.path().join("after");
    let output = in_a_shell(cmdr, &format!("\"$CMDR\" {line} && touch after"));
    (after.exists(), stderr(&output))
}

fn in_a_shell(cmdr: &Cmdr, script: &str) -> Output {
    Command::new("sh")
        .args(["-c", script])
        .env("CMDR", env!("CARGO_BIN_EXE_cmdr-cli"))
        .env("CMDR_DATA_DIR", cmdr.data.path())
        .env("CMDR_CLI_VERBS", "1")
        .env_remove("CMDR_BUNDLE_ID")
        .current_dir(cmdr.work.path())
        .output()
        .expect("the shell runs")
}

/// ❗ The lines this is all for: `cmdr move a b && rm -r c`, `cmdr copy a b && rm a`.
#[test]
fn what_follows_a_change_runs_only_once_all_of_it_is_done() {
    let done = Cmdr::that(Does::Copies { until_cancelled: false });
    let (ran, said) = what_follows(&done, "copy a b");
    assert!(ran, "{said}");
    assert_eq!(said, "cmdr: started job op-1\n");
    // Each way it can end short of that.
    for exit in [1, 3, 5, 8, 9, 10, 11, 64, 200] {
        let cmdr = Cmdr::answering(&json!({ "state": "settled" }), exit);
        for line in ["copy a b", "move a b", "job op-1 --wait", "cancel op-1"] {
            assert!(!what_follows(&cmdr, line).0, "{line} with {exit}");
        }
    }
    let gone = Cmdr::that(Does::HangsUp);
    assert!(!what_follows(&gone, "move a b").0);
}

/// A running `cmdr copy a b`, once Cmdr has heard its first wait.
fn copy_that_runs(cmdr: &Cmdr) -> std::process::Child {
    let child = command(cmdr.data.path())
        .args(["copy", "a", "b"])
        .current_dir(cmdr.work.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the command runs");
    let mut heard = cmdr.calls.iter();
    assert!(heard.any(|call| call["name"] == "operation_status"));
    child
}

fn send(signal: libc::c_int, child: &std::process::Child) {
    let pid = libc::pid_t::try_from(child.id()).expect("a pid");
    // SAFETY: a plain call. The child is ours and not waited for yet, so its pid is still its own.
    assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
}

/// ❗ Ended by the signal, not with a code that says 130: a shell goes on with a script after a command that
/// took the signal for itself.
#[test]
fn ctrl_c_cancels_the_job_and_ends_the_command_by_the_signal() {
    let cmdr = Cmdr::that(Does::Copies { until_cancelled: true });
    let child = copy_that_runs(&cmdr);
    send(libc::SIGINT, &child);
    let output = child.wait_with_output().expect("it ends");
    assert_eq!(output.status.signal(), Some(libc::SIGINT), "{}", stderr(&output));
    assert_eq!(
        cmdr.heard(),
        [json!({ "name": "queue", "arguments": { "action": "cancel", "operationIds": ["op-1"] } })]
    );
    let out = stdout(&output);
    assert_eq!(out, "Canceled.\n");
    assert!(
        stderr(&output).contains("nothing was rolled back"),
        "{}",
        stderr(&output)
    );
}

/// A closed terminal and a `kill`: nobody asked for less than the whole copy, so it goes on in Cmdr.
#[test]
fn a_command_that_goes_away_otherwise_leaves_the_job_going() {
    for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGKILL] {
        let cmdr = Cmdr::that(Does::Copies { until_cancelled: true });
        let child = copy_that_runs(&cmdr);
        send(signal, &child);
        let output = child.wait_with_output().expect("it ends");
        assert_eq!(output.status.signal(), Some(signal));
        assert_eq!(cmdr.heard(), Vec::<Value>::new(), "nothing is cancelled");
    }
}

/// `nohup cmdr copy a b &` starts with Ctrl-C ignored, and it stays that way.
#[test]
fn a_command_that_was_started_to_ignore_ctrl_c_ignores_it() {
    let cmdr = Cmdr::that(Does::Copies { until_cancelled: false });
    let output = in_a_shell(&cmdr, "trap '' INT; \"$CMDR\" copy a b & kill -INT $!; wait $!");
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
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
        &["list", "a", "--no-wait"],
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
fn help_reaches_nobody_and_needs_no_cmdr() {
    let cmdr = Cmdr::answering(&json!({}), 0);
    for line in [
        &["copy", "--help"][..],
        &["copy", "a", "b", "-h"],
        &["copy", "--froce", "--help"],
    ] {
        let output = cmdr.run(line);
        assert_eq!(output.status.code(), Some(0), "{line:?}: {}", stderr(&output));
        assert!(stdout(&output).starts_with("Usage: cmdr copy "), "{line:?}");
    }
    assert_eq!(cmdr.heard(), Vec::<Value>::new());
    // Past `--`, it's a name.
    cmdr.run(&["trash", "--", "--help"]);
    assert_eq!(cmdr.heard()[1]["arguments"]["paths"], json!([cmdr.here("--help")]));
}

/// Example 1 of the contract, and a name that tries to be a row and to clear the screen.
#[test]
fn a_list_is_a_table_with_the_rest_of_it_named_on_stderr() {
    let cmdr = Cmdr::answering(
        &json!({
            "children": [
                { "name": "b\nc.txt  1 B\u{1b}[2J", "size": 1000, "sizeHuman": "1000 B", "modifiedHuman": "2023-11-14" },
                { "name": "a.txt", "size": 3, "sizeHuman": "3 B", "modifiedHuman": "2023-11-14" },
            ],
            "total": 3, "returned": 2, "truncated": true,
        }),
        0,
    );
    let output = cmdr.run(&["list", "--limit", "2"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        concat!(
            "NAME                    SIZE        MODIFIED\n",
            "b\\nc.txt  1 B\\u{1b}[2J  1000 bytes  2023-11-14\n",
            "a.txt                   3 bytes     2023-11-14\n",
        )
    );
    assert_eq!(stderr(&output), "cmdr: 2 of 3 shown. Go on with --offset 2.\n");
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

// ── Off, as a release build has them ─────────────────────────────────────────

/// What `cmdr copy a b` is without the verbs: three words for the script to open. Outside a bundle there's
/// none, so the command says what it can do, and names no verb.
#[test]
fn with_the_verbs_off_every_first_word_is_a_path() {
    let cmdr = Cmdr::answering(&json!({}), 0);
    for line in [&["copy", "a", "b"][..], &["trash", "a", "--json"], &["list"]] {
        let output = command(cmdr.data.path())
            .env("CMDR_CLI_VERBS", "0")
            .args(line)
            .output()
            .expect("the command runs");
        assert_eq!(output.status.code(), Some(2), "{line:?}");
        assert_eq!(stdout(&output), "", "{line:?}");
        let said = stderr(&output);
        assert!(said.contains("only knows `cmdr mcp`"), "{line:?}: {said}");
        assert!(!said.contains("verb"), "{line:?}: {said}");
    }
    assert_eq!(cmdr.heard(), Vec::<Value>::new());
}

/// The build decides when nothing else does.
#[test]
fn a_dev_build_has_the_verbs_and_a_release_build_doesnt() {
    let cmdr = Cmdr::answering(&json!({}), 0);
    let output = command(cmdr.data.path())
        .env_remove("CMDR_CLI_VERBS")
        .arg("volumes")
        .output()
        .expect("the command runs");
    let expected = if cfg!(debug_assertions) { 0 } else { 2 };
    assert_eq!(output.status.code(), Some(expected), "{}", stderr(&output));
    assert_eq!(cmdr.heard().is_empty(), !cfg!(debug_assertions));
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

/// Runs the script as a link from before the binary does (`None`), or as the binary does, with its word on
/// the verbs.
fn run_script(script: &Path, folder: &Path, binary_says: Option<&str>, line: &[&str]) -> Output {
    let mut command = Command::new("sh");
    command
        .arg(script)
        .args(line)
        .current_dir(folder)
        .env_remove("CMDR_BUNDLE_ID")
        .env_remove("CMDR_BINARY_SAYS");
    if let Some(says) = binary_says {
        command.env("CMDR_BINARY_SAYS", says);
    }
    command.output().expect("the script runs")
}

/// The script never decides what a first word is, so a link that points at it gets what the binary says.
#[test]
fn the_script_hands_every_line_to_the_binary_word_for_word() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = bundle(dir.path());
    let run = |line: &[&str]| run_script(&script, dir.path(), None, line);
    let output = run(&["copy", "a  b", "*", "", "--", "-x"]);
    assert_eq!(stdout(&output), "[copy][a  b][*][][--][-x]", "{}", stderr(&output));
    assert_eq!(stdout(&run(&["mcp"])), "[mcp]");
    assert_eq!(stdout(&run(&["--help"])), "[--help]");
    assert_eq!(stdout(&run(&["./copy"])), "[./copy]");
}

/// ❗ The binary hands back what isn't a verb, so the script never sends that to the binary again.
#[test]
fn what_the_binary_sends_stays_with_the_script() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = bundle(dir.path());
    std::fs::create_dir(dir.path().join("copy")).expect("mkdir");
    for says in ["verbs", "paths", "something newer"] {
        for line in [
            &["--print-url", "./copy"][..],
            &["--print-url", "copy"],
            &["--print-url", "--", "copy"],
            &["copy", "--print-url"],
        ] {
            let output = run_script(&script, dir.path(), Some(says), line);
            assert!(
                stdout(&output).starts_with("cmdr-cli://open?path="),
                "{says} {line:?}: {}",
                stderr(&output)
            );
        }
    }
}

#[test]
fn the_help_lists_verbs_only_where_they_run() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = bundle(dir.path());
    let help = |says| stdout(&run_script(&script, dir.path(), Some(says), &["--help"]));
    let on = help("verbs");
    assert!(on.contains("cmdr <verb>") && on.contains("copy, move, trash"), "{on}");
    let off = help("paths");
    assert!(off.contains("cmdr mcp"), "{off}");
    for word in ["verb", "copy", "--json"] {
        assert!(!off.contains(word), "{word}: {off}");
    }
    // Nothing else differs, down to the empty lines.
    let shared: Vec<&str> = on
        .split("\n\n")
        .filter(|part| {
            !part.starts_with("Verbs run") && !part.starts_with("`cmdr <verb>") && !part.starts_with("The first word")
        })
        .collect();
    assert_eq!(
        shared
            .join("\n\n")
            .replace("       cmdr <verb> [options] [arguments]\n", ""),
        off
    );
}

/// A script from the source tree, or a bundle from before the binary, has nothing that could run a verb.
#[test]
fn with_no_binary_beside_it_the_script_reads_every_word_as_a_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = bundle(dir.path());
    std::fs::remove_file(dir.path().join("Cmdr.app/Contents/Helpers/cmdr")).expect("rm");
    std::fs::create_dir(dir.path().join("copy")).expect("mkdir");
    let output = run_script(&script, dir.path(), None, &["copy", "--print-url"]);
    assert!(
        stdout(&output).starts_with("cmdr-cli://open?path="),
        "{}",
        stderr(&output)
    );
    let mcp = run_script(&script, dir.path(), None, &["mcp"]);
    assert_eq!(mcp.status.code(), Some(1));
    assert!(stderr(&mcp).contains("no 'cmdr mcp' yet"), "{}", stderr(&mcp));
}

#[test]
fn the_script_says_that_a_typo_is_no_verb_where_there_are_verbs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = bundle(dir.path());
    let output = run_script(&script, dir.path(), Some("verbs"), &["trahs", "a.txt"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(stderr(&output).contains("no 'trahs' verb"), "{}", stderr(&output));
    let path = run_script(&script, dir.path(), Some("verbs"), &["./trahs"]);
    assert!(!stderr(&path).contains("verb"), "{}", stderr(&path));

    let off = run_script(&script, dir.path(), Some("paths"), &["trahs", "a.txt"]);
    assert_eq!(off.status.code(), Some(1));
    assert_eq!(stderr(&off), "cmdr: there's no file or folder at trahs\n");
}
