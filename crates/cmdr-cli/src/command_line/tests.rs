use std::ffi::OsString;

use super::*;
use crate::platform;
use crate::verbs::Verbs;

/// The params of `cmdr <line>`, run in `folder`.
fn run_in(folder: &str, line: &[&str]) -> Result<Value, String> {
    let verbs = Verbs::read().expect("the embedded file reads");
    let (name, words) = line.split_first().expect("a verb");
    let verb = verbs.find(name).expect("a known verb");
    let words: Vec<OsString> = words.iter().map(|word| word.into()).collect();
    read(verb, &words, Shell::at(folder)).map(|line| line.params)
}

fn run(line: &[&str]) -> Result<Value, String> {
    run_in("/work", line)
}

fn here(name: &str) -> String {
    format!("/work{}{name}", platform::SEPARATOR)
}

#[track_caller]
fn assert_refused(line: &[&str], says: &str) {
    let why = run(line).expect_err("a wrong command line");
    assert!(why.contains(says), "{line:?} says: {why}");
}

#[test]
fn a_list_takes_every_word_the_others_leave() {
    assert_eq!(
        run(&["copy", "a.txt", "b c.txt", "~/out"]),
        Ok(json!({ "paths": [here("a.txt"), here("b c.txt")], "destination": "~/out" }))
    );
    assert_eq!(run(&["trash", "/a", "/b"]), Ok(json!({ "paths": ["/a", "/b"] })));
    assert_eq!(run(&["volumes"]), Ok(json!({})));
}

#[test]
fn a_field_that_sits_deeper_lands_there() {
    assert_eq!(
        run(&["rename", "/x/a.txt", "b.txt"]),
        Ok(json!({ "renames": [{ "path": "/x/a.txt", "newName": "b.txt" }] }))
    );
    assert_eq!(
        run(&["read", "/x", "--find-query", "word", "--find-regex"]),
        Ok(json!({ "paths": ["/x"], "find": { "query": "word", "regex": true } }))
    );
    assert_eq!(run(&["mkdir", "/x/new"]), Ok(json!({ "parent": "/x", "name": "new" })));
}

#[test]
fn a_verb_fixes_what_it_stands_for() {
    assert_eq!(
        run(&["pause", "op-1"]),
        Ok(json!({ "action": "pause", "operationId": "op-1" }))
    );
    assert_eq!(run(&["resume-all"]), Ok(json!({ "action": "resume_all" })));
}

#[test]
fn flags_go_anywhere_after_the_verb_and_take_their_value_both_ways() {
    let expected = json!({ "paths": ["/a"], "destination": "/b", "onConflict": "keepBoth", "dryRun": true });
    for line in [
        ["copy", "--dry-run", "/a", "--on-conflict", "keepBoth", "/b"],
        ["copy", "/a", "/b", "--on-conflict=keepBoth", "--dry-run=true", "--json"],
    ] {
        assert_eq!(run(&line), Ok(expected.clone()), "{line:?}");
    }
    assert_eq!(
        run(&["tag", "/a", "--colors", "red", "--colors", "blue"]),
        Ok(json!({ "action": "set", "paths": ["/a"], "colors": ["red", "blue"] }))
    );
    assert_eq!(
        run(&["list", "/a", "--limit", "5"]),
        Ok(json!({ "path": "/a", "limit": 5 }))
    );
}

#[test]
fn list_with_no_path_is_the_shells_folder() {
    assert_eq!(run(&["list"]), Ok(json!({ "path": "/work" })));
    assert_eq!(
        run(&["list", "--limit", "5"]),
        Ok(json!({ "path": "/work", "limit": 5 }))
    );
    assert!(run(&["list", "--volume-id", "vol-1"]).is_err());
}

/// `cmdr trash .*`, which `sh` and macOS's `bash` turn into `. .. .hidden`. `rm` and `mv` refuse those two.
#[test]
fn a_verb_that_takes_things_away_never_takes_a_folder_by_its_dots() {
    for dots in [".", "..", "./", "../", "a/..", "a/.", "/x/../", "~/..", "a/..//"] {
        assert_refused(&["trash", "/a", dots], "own path");
        assert_refused(&["move", dots, "/b"], "own path");
        assert_refused(&["rename", dots, "b"], "own path");
    }
    // Everywhere else the dots are as good as the folder's name.
    assert_eq!(
        run(&["move", "/a", "."]),
        Ok(json!({ "paths": ["/a"], "destination": here(".") }))
    );
    assert_eq!(
        run(&["copy", "..", "/b"]),
        Ok(json!({ "paths": [here("..")], "destination": "/b" }))
    );
    for name in [".hidden", "..x", "...", "a/.b"] {
        assert_eq!(run(&["trash", name]), Ok(json!({ "paths": [here(name)] })));
    }
}

/// Cmdr drops a slash at the end, so `link/` would be the link. `rm` refuses it, and `cp` copies what's
/// behind it.
#[cfg(unix)]
#[test]
fn a_slash_after_a_link_or_a_file_is_refused_where_the_item_itself_is_meant() {
    let dir = tempfile::tempdir().expect("tempdir");
    let folder = dir.path().to_str().expect("a Unicode temp folder");
    std::fs::create_dir(dir.path().join("real")).expect("mkdir");
    std::fs::write(dir.path().join("file"), "x").expect("write");
    std::os::unix::fs::symlink("real", dir.path().join("link")).expect("a link");
    let whole = format!("{folder}/link/");
    for typed in ["link/", "link//", "link/.", "file/", &whole] {
        for line in [
            &["copy", typed, "/b"][..],
            &["move", typed, "/b"],
            &["trash", "/a", typed],
            &["compress", typed, "/b.zip"],
            &["tag", typed, "--colors", "red"],
        ] {
            assert!(run_in(folder, line).is_err(), "{line:?}");
        }
    }
    for typed in ["real/", "link", "file", "not-here/"] {
        assert_eq!(
            run_in(folder, &["trash", typed]),
            Ok(json!({ "paths": [format!("{folder}/{typed}")] }))
        );
    }
    // A place to put things in, or to look into, is the folder behind the link either way.
    assert!(run_in(folder, &["copy", "file", "link/"]).is_ok());
    assert!(run_in(folder, &["list", "link/"]).is_ok());
    // On another volume, what this disk has there says nothing.
    assert!(run_in(folder, &["trash", &whole, "--volume-id", "vol-1"]).is_ok());
}

/// ❗ Only `list` does that. A change with its path forgotten touches nothing.
#[test]
fn every_other_verb_that_needs_a_word_is_refused_without_it() {
    let verbs = Verbs::read().expect("the embedded file reads");
    for verb in &verbs.verbs {
        let needs_one = verb.args.iter().any(|arg| arg.required);
        let answer = read(verb, &[], Shell::at("/work")).map(|line| line.params);
        assert_eq!(answer.is_err(), needs_one, "{}", verb.name);
        let falls_back = verb.args.iter().any(|arg| arg.or_here);
        assert_eq!(falls_back, verb.name == "list", "{}", verb.name);
    }
    assert_refused(&["copy", "a.txt"], "needs <paths> and <destination>");
}

/// `cmdr trash "$OLD"` with nothing in `$OLD`, for every verb and every place a word goes.
#[test]
fn an_empty_word_is_refused_wherever_it_stands() {
    let verbs = Verbs::read().expect("the embedded file reads");
    for verb in &verbs.verbs {
        for empty_at in 0..verb.args.len() {
            let words: Vec<OsString> = (0..verb.args.len())
                .map(|at| OsString::from(if at == empty_at { "" } else { "/x/y" }))
                .collect();
            assert!(
                read(verb, &words, Shell::at("/work")).is_err(),
                "{} {words:?}",
                verb.name
            );
        }
        for flag in &verb.flags {
            let mut words: Vec<OsString> = verb.args.iter().map(|_| "/x/y".into()).collect();
            words.push(format!("--{}=", flag.name).into());
            assert!(
                read(verb, &words, Shell::at("/work")).is_err(),
                "{} {words:?}",
                verb.name
            );
        }
    }
}

#[test]
fn an_option_nobody_knows_is_refused_with_the_ones_there_are() {
    assert_refused(&["copy", "/a", "/b", "--dry-rnu"], "--dry-run");
    for typed in [
        "-r",
        "-",
        "--on_conflict=skip",
        "--dry",
        "--yes",
        "--force",
        "--json=true",
    ] {
        assert_refused(&["copy", "/a", "/b", typed], "option");
    }
}

#[test]
fn an_option_that_comes_later_is_refused() {
    assert_refused(&["copy", "/a", "/b", "--params"], "isn't ready yet");
}

fn wait_of(words: &[&str]) -> Wait {
    let verbs = Verbs::read().expect("the embedded file reads");
    let (name, words) = words.split_first().expect("a verb");
    let words: Vec<OsString> = words.iter().map(|word| word.into()).collect();
    read(verbs.find(name).expect("a verb"), &words, Shell::here())
        .expect("a good line")
        .wait
}

/// ❗ A change waits unless it's told not to: `cmdr copy a b && rm a`.
#[test]
fn a_change_waits_and_a_read_of_a_job_waits_when_asked() {
    let for_good = Wait::UntilOver(None);
    assert_eq!(wait_of(&["copy", "/a", "/b"]), for_good);
    assert_eq!(wait_of(&["mkdir", "/a"]), for_good);
    assert_eq!(wait_of(&["cancel", "op-1"]), for_good);
    assert_eq!(wait_of(&["copy", "/a", "/b", "--no-wait"]), Wait::No);
    assert_eq!(wait_of(&["job", "op-1"]), Wait::No);
    assert_eq!(wait_of(&["job", "op-1", "--wait"]), for_good);
    let five = Wait::UntilOver(Some(Duration::from_secs(5)));
    assert_eq!(wait_of(&["copy", "--timeout", "5", "/a", "/b"]), five);
    assert_eq!(wait_of(&["job", "op-1", "--wait", "--timeout=5"]), five);
}

/// ❌ Never ignored: whoever typed it counts on what it does.
#[test]
fn a_wait_option_that_would_do_nothing_is_refused() {
    for line in [
        &["list", "--no-wait"][..],
        &["list", "--timeout", "5"],
        &["copy", "/a", "/b", "--wait"],
        &["pause", "op-1", "--timeout", "5"],
        &["cancel", "op-1", "--no-wait"],
        &["job", "op-1", "--no-wait"],
        &["copy", "/a", "/b", "--no-wait=false"],
    ] {
        assert_refused(line, "option");
    }
    assert_refused(&["job", "op-1", "--timeout", "5"], "needs `--wait`");
    assert_refused(&["copy", "/a", "/b", "--no-wait", "--timeout", "5"], "Pick one");
    assert_refused(&["copy", "/a", "/b", "--json", "--jsonl"], "Pick one");
    assert_refused(&["copy", "/a", "/b", "--timeout", "5", "--timeout", "6"], "twice");
    assert_refused(&["copy", "/a", "/b", "--timeout"], "needs a value");
    for bad in ["-1", "1.5", "soon", "99999999999999"] {
        assert_refused(&["copy", "/a", "/b", &format!("--timeout={bad}")], "whole number");
    }
}

#[test]
fn a_value_that_doesnt_fit_is_refused() {
    assert_refused(&["copy", "/a", "/b", "--on-conflict", "overwrite"], "skip and keepBoth");
    assert_refused(&["copy", "/a", "/b", "--on-conflict"], "needs a value");
    assert_refused(&["copy", "/a", "/b", "--on-conflict", "--dry-run"], "needs a value");
    assert_refused(&["copy", "/a", "/b", "--dry-run=maybe"], "true or false");
    assert_refused(&["list", "/a", "--limit", "many"], "a whole number");
    assert_refused(&["list", "/a", "--limit", "5", "--limit", "6"], "twice");
}

#[test]
fn a_word_too_many_is_refused() {
    assert_refused(&["list", "/a", "/b"], "`/b`");
    assert_refused(&["mkdir", "My", "folder"], "in quotes");
    assert_refused(&["pause-all", "op-1"], "`op-1`");
}

#[test]
fn after_two_dashes_every_word_is_a_name() {
    assert_eq!(
        run(&["trash", "--", "-rf", "--json", "-", "--"]),
        Ok(json!({ "paths": [here("-rf"), here("--json"), here("-"), here("--")] }))
    );
    assert_eq!(format(&["--".into(), "--json".into()]), Format::Plain);
    assert_eq!(format(&["--bogus".into(), "--json".into()]), Format::Json);
    assert_eq!(format(&["--bogus".into(), "--jsonl".into()]), Format::JsonLines);
}

#[test]
fn beside_a_volume_a_relative_path_is_refused() {
    assert_refused(&["trash", "a.txt", "--volume-id", "vol-1"], "whole");
    assert_refused(&["copy", "/a", "out", "--destination-volume-id=vol-1"], "whole");
    assert_eq!(
        run(&["trash", "/a.txt", "--volume-id", "vol-1"]),
        Ok(json!({ "paths": ["/a.txt"], "volumeId": "vol-1" }))
    );
}

/// A name JSON can't hold would reach Cmdr as another one.
#[cfg(unix)]
#[test]
fn a_name_with_odd_bytes_is_refused_in_any_place() {
    use std::os::unix::ffi::OsStringExt;
    let odd = || OsString::from_vec(b"/x/\xff.txt".to_vec());
    let verbs = Verbs::read().expect("the embedded file reads");
    let trash = verbs.find("trash").expect("a verb");
    let why = read(trash, &["/a".into(), odd()], Shell::at("/work")).expect_err("odd bytes");
    assert!(why.contains("exactly"), "{why}");
    let list = verbs.find("list").expect("a verb");
    assert!(read(list, &["--volume-id".into(), odd()], Shell::at("/work")).is_err());
    let flag = OsString::from_vec(b"--volume-id=\xff".to_vec());
    assert!(read(list, &["/a".into(), flag], Shell::at("/work")).is_err());
}
