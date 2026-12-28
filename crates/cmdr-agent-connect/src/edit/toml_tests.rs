//! The TOML edits, on text alone.

use proptest::prelude::*;
use serde_json::json;

use super::*;

const TOML: Format = Format::Toml;

fn entry() -> Entry {
    vec![("command", json!("/Applications/cmdr")), ("args", json!(["mcp"]))]
}

fn written(plan: Result<Plan, Problem>) -> String {
    match plan {
        Ok(Plan::Write(bytes)) => String::from_utf8(bytes).expect("UTF-8 in, UTF-8 out"),
        other => panic!("expected new bytes, got {other:?}"),
    }
}

fn added(text: &str) -> String {
    written(connect(TOML, text.as_bytes(), &entry(), None))
}

fn removed(text: &str) -> String {
    written(disconnect(TOML, text.as_bytes(), &entry(), None))
}

fn seen(text: &str) -> SeenEntry {
    let connecting = connect(TOML, text.as_bytes(), &entry(), None);
    let Ok(Plan::Ask(seen)) = connecting else {
        panic!("{text:?} gave {connecting:?}");
    };
    assert_eq!(
        disconnect(TOML, text.as_bytes(), &entry(), None),
        Ok(Plan::Ask(seen.clone()))
    );
    seen
}

#[test]
fn a_new_file_holds_the_entry_and_nothing_else() {
    let bytes = new_file(TOML, &entry()).unwrap();
    let expected = "[mcp_servers.cmdr]\ncommand = \"/Applications/cmdr\"\nargs = [\"mcp\"]\n";
    assert_eq!(String::from_utf8(bytes).unwrap(), expected);
}

#[test]
fn a_windows_path_survives_the_quoting() {
    let entry = vec![("command", json!(r#"C:\new\"x"\cmdr.exe"#)), ("args", json!(["mcp"]))];
    let bytes = new_file(TOML, &entry).unwrap();
    let value = value_of(TOML, std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(entry_in(TOML, &value), Some(&value_of_entry(&entry)));
}

const FILES: &[&str] = &[
    "",
    "\n",
    "model = \"x\"",
    "model = \"x\" # mine",
    "\u{feff}model = \"x\"\r\n\r\n[a]\r\nb = 1\r\n",
    "a = 1\r\nb = 2\n\n\n",
    "[mcp_servers.other]\ncommand = \"x\"\n\n[tui]\n\tnotify = true\n# end\n",
    "[mcp_servers]\n",
    "[mcp_servers]\nother = { command = \"x\" }\n",
    "[mcp_servers]\nother.command = \"x\"\n",
    "mcp_servers.other.command = \"x\"\n",
    "mcp_servers = {}\nmodel = \"x\"\n",
    "mcp_servers = { }",
    "'mcp_servers' = { \"other\" = { command = \"x\" } } # mine\n",
    "mcp_servers = {\n  other = { command = \"x\" }, # about it\n}\n",
    "mcp_servers = {\n  other = { command = \"x\" } # about it\n}\n",
    // Look-alikes: in strings, comments, and other tables.
    "x = \"\"\"\n[mcp_servers.cmdr]\ncommand = 1\n\"\"\"\n# [mcp_servers.cmdr]\n[other.mcp_servers.cmdr]\na = 1\n[mcp_servers.cmdr2]\ncommand = '[mcp_servers.cmdr]'\n[\"mcp_servers.cmdr\"]\nb = 2\n",
    "when = 1979-05-27T07:32:00Z\nn = [nan, inf, 0x1F, 1_000, 1e3]\n",
];

#[test]
fn adding_then_removing_gives_the_original_back() {
    for original in FILES {
        let with = added(original);
        assert_ne!(&with, original);
        assert_eq!(removed(&with), *original, "by way of {with}");
        assert_eq!(connect(TOML, with.as_bytes(), &entry(), None), Ok(Plan::Nothing));
    }
}

#[test]
fn an_inline_list_of_servers_gets_an_inline_entry() {
    let file = "mcp_servers = { other = { command = \"x\" } }\n";
    let expected = "mcp_servers = { other = { command = \"x\" }, cmdr = { command = \"/Applications/cmdr\", args = [\"mcp\"] } }\n";
    assert_eq!(added(file), expected);
}

/// Every way to spell the same entry, with something of the person's before and after it.
const SPELLINGS: &[(&str, &str, &str)] = &[
    (
        "a = 1\n\n",
        "[mcp_servers.cmdr]\ncommand = \"y\"\n",
        "\n# about b\n[b]\nc = 2\n",
    ),
    (
        "a = 1\n\n",
        "  [ mcp_servers . \"cmdr\" ] # x\r\n  command = \"y\" # z\r\n",
        "\n[b]\n",
    ),
    (
        "[mcp_servers]\n",
        "cmdr = { command = \"y\" }\n",
        "# about o\no = { command = \"x\" }\n",
    ),
    (
        "[mcp_servers]\n",
        "cmdr.command = \"y\"\ncmdr.env.T = \"secret\"\n",
        "o.command = \"x\"\n",
    ),
    (
        "",
        "mcp_servers.cmdr.command = \"y\"\n",
        "mcp_servers.o.command = \"x\"\n",
    ),
    (
        "",
        "'mcp_servers'.\"\\u0063mdr\" = { command = \"y\" }\n",
        "mcp_servers.o.command = \"x\"\n",
    ),
    (
        "a = 1\n",
        "[mcp_servers.cmdr]\ncommand = \"y\"\n\n# note\n[mcp_servers.cmdr.env]\nT = \"secret\"",
        "",
    ),
];

#[test]
fn every_spelling_is_seen_whole_and_only_it_changes() {
    for (before, theirs, after) in SPELLINGS {
        let file = format!("{before}{theirs}{after}");
        let seen = seen(&file);
        assert_eq!(seen.text(), *theirs);
        let replaced = written(connect(TOML, file.as_bytes(), &entry(), Some(&seen)));
        assert!(replaced.starts_with(before) && replaced.ends_with(after), "{replaced}");
        assert_eq!(connect(TOML, replaced.as_bytes(), &entry(), None), Ok(Plan::Nothing));
        let without = written(disconnect(TOML, file.as_bytes(), &entry(), Some(&seen)));
        assert!(
            without.starts_with(before.trim_end()) && without.ends_with(after),
            "{without}"
        );
        assert_eq!(disconnect(TOML, without.as_bytes(), &entry(), None), Ok(Plan::Nothing));
    }
}

#[test]
fn an_inline_entry_is_replaced_in_place() {
    let file = "mcp_servers = { a = 1, cmdr = { command = \"y\" }, b = 2 } # mine\n";
    let seen = seen(file);
    assert_eq!(seen.text(), "cmdr = { command = \"y\" }");
    let replaced = written(connect(TOML, file.as_bytes(), &entry(), Some(&seen)));
    assert!(replaced.starts_with("mcp_servers = { a = 1, cmdr = {") && replaced.ends_with("}, b = 2 } # mine\n"));
    let without = written(disconnect(TOML, file.as_bytes(), &entry(), Some(&seen)));
    assert_eq!(without, "mcp_servers = { a = 1, b = 2 } # mine\n");
}

#[test]
fn an_entry_scattered_over_the_file_is_one_entry() {
    let file = "[mcp_servers.cmdr.env]\nT = \"secret\"\n\n[a]\nb = 1\n\n[mcp_servers.cmdr]\ncommand = \"/Applications/cmdr\"\nargs = [\"mcp\"]\n\n[c]\nd = 1\n\n[mcp_servers.cmdr.tools.x]\ny = 1\n";
    let seen = seen(file);
    assert!(seen.text().contains("secret") && seen.text().contains("args") && seen.text().ends_with("y = 1\n"));
    let without = written(disconnect(TOML, file.as_bytes(), &entry(), Some(&seen)));
    assert_eq!(without, "\n[a]\nb = 1\n\n[c]\nd = 1\n");
    let replaced = written(connect(TOML, file.as_bytes(), &entry(), Some(&seen)));
    let ours = "[mcp_servers.cmdr]\ncommand = \"/Applications/cmdr\"\nargs = [\"mcp\"]\n";
    assert_eq!(replaced, format!("{ours}{without}"));
}

#[test]
fn a_yes_covers_only_the_text_it_was_given_for() {
    let file = "[mcp_servers.cmdr]\ncommand = \"y\"\n";
    let yes = seen(file);
    let changed = "[mcp_servers.cmdr]\ncommand = \"y\"\nenabled = false\n";
    let again = connect(TOML, changed.as_bytes(), &entry(), Some(&yes));
    assert_eq!(again, Ok(Plan::Ask(seen(changed))));
}

#[test]
fn a_comment_inside_our_entry_asks_before_it_goes() {
    let file = "[mcp_servers.cmdr]\n# keep\ncommand = \"/Applications/cmdr\"\nargs = [\"mcp\"]\n";
    assert_eq!(connect(TOML, file.as_bytes(), &entry(), None), Ok(Plan::Nothing));
    assert!(matches!(
        disconnect(TOML, file.as_bytes(), &entry(), None),
        Ok(Plan::Ask(_))
    ));
}

#[test]
fn what_cant_be_edited_is_refused_by_kind() {
    let deep = format!("a = {}{}", "[".repeat(200_000), "]".repeat(200_000));
    for (text, problem) in [
        ("a = ", Problem::NotParsed),
        ("a = 1\na = 2\n", Problem::NotParsed),
        ("[mcp_servers.cmdr]\n[mcp_servers.cmdr]\n", Problem::NotParsed),
        (deep.as_str(), Problem::NotParsed),
        ("mcp_servers = 1\n", Problem::NotATable),
        ("[[mcp_servers]]\na = 1\n", Problem::NotATable),
        (
            "mcp_servers = { cmdr.command = \"x\", cmdr.args = [] }\n",
            Problem::CantEditShape,
        ),
    ] {
        assert_eq!(connect(TOML, text.as_bytes(), &entry(), None), Err(problem));
        assert_eq!(disconnect(TOML, text.as_bytes(), &entry(), None), Err(problem));
    }
    assert_eq!(connect(TOML, b"a = \"\xff\"", &entry(), None), Err(Problem::NotUtf8));
}

proptest! {
    #[test]
    fn any_mix_of_statements_comes_back_to_the_byte(
        picks in prop::collection::vec(0usize..8, 0..6),
        eols in prop::collection::vec(any::<bool>(), 32),
        ends in any::<bool>(),
    ) {
        let blocks = ["# c", "", "[t{}]\nk = 1", "[[l]]\nk = '''\n[x\n'''", "[mcp_servers.s{}]\ncommand = \"é\"",
            "[mcp_servers.s{}.env]\nA = \"1\" # c", "  [u{}]\n  k = [ 1, # c\n  2 ]", "[mcp_servers.\"cmdr {}\"]"];
        let lines: Vec<String> = picks.iter().enumerate()
            .map(|(at, pick)| blocks[*pick].replace("{}", &at.to_string())).collect();
        let mut file = String::new();
        for (line, crlf) in lines.iter().flat_map(|block| block.split('\n')).zip(&eols) {
            file.push_str(line);
            file.push_str(if *crlf { "\r\n" } else { "\n" });
        }
        if ends && !file.trim().is_empty() {
            file.truncate(file.trim_end().len());
        }
        prop_assume!(value_of(TOML, &file).is_ok());
        let with = added(&file);
        prop_assert!(with.starts_with(&file));
        prop_assert_eq!(removed(&with), file);
    }

    #[test]
    fn a_yes_for_another_entry_changes_nothing_around_it(
        (before, after) in (prop::collection::vec(0usize..7, 0..4), prop::collection::vec(0usize..7, 0..4)),
        spelling in 0usize..6,
        (crlf, ends) in (any::<bool>(), any::<bool>()),
    ) {
        let blocks = ["# c\n", "\n", "[t{}]\nk = 1\n", "[[l]] # [mcp_servers.cmdr]\nk = \'\'\'\n[mcp_servers.cmdr]\n\'\'\'\n",
            "[mcp_servers.s{}]\ncommand = \"é\"\n\n# end\n", "[mcp_servers.s{}.env]\nA = \"1\" # c\n", "  [mcp_servers.\"cmdr {}\"]\n\tk = [ 1, # c\n  2 ]\n"];
        let spellings = ["[mcp_servers.cmdr]\ncommand = \"y\" # z\n", "  [ mcp_servers . \'cmdr\' ]\n\n  # in\n  env = { A = \"1\" }\n",
            "[mcp_servers.cmdr.env]\nA = \"1\"\n", "[mcp_servers.cmdr]\ncommand = \"y\"\n\n# in\n[mcp_servers.cmdr.env]\nA = \"1\"\n",
            "[[mcp_servers.cmdr]]\na = 1\n[[mcp_servers.cmdr]]\n", "[\"mcp_servers\".\"\\u0063mdr\"]\n"];
        let build = |picks: &[usize], from: usize| -> String {
            picks.iter().enumerate().map(|(at, pick)| blocks[*pick].replace("{}", &(from + at).to_string())).collect()
        };
        let eol = |text: String| if crlf { text.replace('\n', "\r\n") } else { text };
        let (start, theirs) = (eol(build(&before, 0)), eol(spellings[spelling].to_owned()));
        let mut end = eol(build(&after, 10));
        if ends {
            end.truncate(end.trim_end().len());
        }
        let file = format!("{start}{theirs}{end}");
        prop_assume!(value_of(TOML, &file).is_ok());

        let seen = seen(&file);
        prop_assert_eq!(seen.text(), &theirs);
        let replaced = written(connect(TOML, file.as_bytes(), &entry(), Some(&seen)));
        prop_assert!(replaced.starts_with(&start) && replaced.ends_with(&end), "{file:?} became {replaced:?}");
        // One blank line above a header is the entry's own.
        let without = written(disconnect(TOML, file.as_bytes(), &entry(), Some(&seen)));
        let above = start.strip_suffix(eol("\n".into()).as_str()).filter(|rest| rest.is_empty() || rest.ends_with('\n'));
        prop_assert_eq!(without, format!("{}{end}", above.unwrap_or(&start)));
    }
}
