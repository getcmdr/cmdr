//! The JSON edits, on text alone.

use proptest::prelude::*;
use serde_json::json;

use super::*;

const JSONC: Format = Format::JsonWithComments;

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
    written(connect(JSONC, text.as_bytes(), &entry(), None))
}

fn removed(text: &str) -> String {
    written(disconnect(JSONC, text.as_bytes(), &entry(), None))
}

fn refusal(format: Format, text: &[u8]) -> Problem {
    let connected = connect(format, text, &entry(), None).expect_err("it should refuse");
    let disconnected = disconnect(format, text, &entry(), None).expect_err("it should refuse");
    assert_eq!(connected, disconnected);
    connected
}

#[test]
fn a_new_file_holds_the_entry_and_nothing_else() {
    let bytes = new_file(Format::PlainJson, &entry()).unwrap();
    let expected = r#"{
  "mcpServers": {
    "cmdr": {
      "command": "/Applications/cmdr",
      "args": ["mcp"]
    }
  }
}
"#;
    assert_eq!(String::from_utf8(bytes).unwrap(), expected);
}

#[test]
fn an_empty_file_keeps_its_blanks_and_its_mark() {
    assert!(added("").starts_with("{\n  \"mcpServers\""));
    assert!(added("\u{feff}\r\n \r\n").starts_with("\u{feff}\r\n \r\n{\r\n  \"mcpServers\""));
    for blank in ["", " \n", "\u{feff}"] {
        assert_eq!(disconnect(JSONC, blank.as_bytes(), &entry(), None), Ok(Plan::Nothing));
    }
}

#[test]
fn the_entry_takes_the_files_own_layout() {
    let tabs = "{\r\n\t\"mcpServers\": {\r\n\t\t\"a\": {}\r\n\t}\r\n}";
    let expected = "{\r\n\t\"mcpServers\": {\r\n\t\t\"a\": {},\r\n\t\t\"cmdr\": {\r\n\t\t\t\"command\": \"/Applications/cmdr\",\r\n\t\t\t\"args\": [\"mcp\"]\r\n\t\t}\r\n\t}\r\n}";
    assert_eq!(added(tabs), expected);
    let one_line = r#"{"mcpServers":{"a":{}}}"#;
    let expected = r#"{"mcpServers":{"a":{}, "cmdr": {"command": "/Applications/cmdr", "args": ["mcp"]}}}"#;
    assert_eq!(added(one_line), expected);
}

/// Files that already have a place for the entry: what's added comes off again to the byte.
const WITH_SERVERS: &[&str] = &[
    "{\"mcpServers\":{}}",
    "{\"mcpServers\":{ }}",
    "{\n  \"mcpServers\": {}\n}\n",
    "\u{feff}{\r\n\t\"mcpServers\": {\r\n\t\t\"a\": {\"command\": \"x\"}\r\n\t}\r\n}\r\n",
    // Mixed line endings, no final one.
    "{\r\n  \"mcpServers\": {\n    \"a\": {}\r\n  },\n  \"z\": 1.50e+3\r\n}",
    // Comments at every seam, and a trailing comma.
    "// top\n{\n  /* one */ \"mcpServers\" /* two */ : { // three\n    \"a\": {}, // about a\n    // \"cmdr\": {}\n  }, // four\n}\n// end",
    "{\n  \"mcpServers\": {\n    \"a\": {} // about a\n    /* last */\n  }\n}",
    "{\n  \"mcpServers\": { // only a comment\n  }\n}",
    "{\n  \"mcpServers\": { /* only a comment */ }\n}",
    "{\"mcpServers\": {\"a\": {} // about a\n}}",
    "{\"mcpServers\": {\"a\": 1 /* c */ , /* d */ }}",
    // Look-alikes: in a string, in a comment, deeper down, in another case.
    "{\n  \"note\": \"\\\"mcpServers\\\": {\\\"cmdr\\\": 1}, // no, /* no */\",\n  \"x\": {\"mcpServers\": {\"cmdr\": 1}, \"cmdr\": 2},\n  \"mcpServers\": {\n    \"Cmdr\": {},\n    \"a\": {\"cmdr\": [\"]\", \"}\"]}\n  }\n}",
    // An escaped key, a multi-byte neighbor.
    "{\"mcp\\u0053ervers\": {\"é🎉\": {\"env\": {\"K\": \"ü\"}}}}",
];

#[test]
fn adding_then_removing_gives_the_original_back() {
    for original in WITH_SERVERS {
        let with = added(original);
        assert_ne!(&with, original);
        assert_eq!(removed(&with), *original, "by way of {with}");
        assert_eq!(connect(JSONC, with.as_bytes(), &entry(), None), Ok(Plan::Nothing));
    }
}

#[test]
fn a_file_without_servers_keeps_everything_and_gains_them() {
    for (original, start, end) in [
        ("{}", "{\n  \"mcp", "\n  }\n}"),
        (
            "{\n  \"theme\": \"dark\" // mine\n}\n",
            "{\n  \"theme\": \"dark\", // mine\n  \"mcp",
            "\n  }\n}\n",
        ),
        ("{\"a\": [1, 2,],}", "{\"a\": [1, 2,], \"mcp", "}},}"),
        ("{\n}", "{\n  \"mcp", "\n  }\n}"),
    ] {
        let with = added(original);
        assert!(with.starts_with(start) && with.ends_with(end), "{with}");
        // Taking the entry off leaves an empty list of servers: that key isn't ours to remove.
        let without = removed(&with);
        assert!(without.contains("\"mcpServers\": {}"), "{without}");
        assert_eq!(value_of(JSONC, &without).unwrap()["mcpServers"], json!({}));
    }
}

#[test]
fn an_entry_between_others_leaves_them_as_they_were() {
    let file = "{\"mcpServers\": {\n  \"a\": 1, // about a\n  \"cmdr\": {\"command\": \"/Applications/cmdr\", \"args\": [\"mcp\"]} /* x */ , // y\n  \"b\": 2\n}}";
    let expected = "{\"mcpServers\": {\n  \"a\": 1, // about a /* x */  // y\n  \"b\": 2\n}}";
    // The blank before it goes, so what stood behind it moves up; `// y` still ends its line.
    let result = removed(file);
    assert_eq!(value_of(JSONC, &result), value_of(JSONC, expected));
    assert!(result.contains("/* x */") && result.contains("// about a") && result.contains("// y\n  \"b\""));
    let first =
        "{\"mcpServers\": { // c\n\"cmdr\": {\"command\": \"/Applications/cmdr\", \"args\": [\"mcp\"]}, \"b\": 2}}";
    assert_eq!(removed(first), "{\"mcpServers\": { // c\n \"b\": 2}}");
}

#[test]
fn another_entry_is_shown_and_waits_for_a_yes_to_that_very_text() {
    let (before, after) = ("{ // mine\n\t\"mcpServers\": {\n\t\t", ",\n\t\t\"b\": {},\n\t}\n}");
    let theirs =
        "\"\\u0063mdr\" : {\"command\": \"/Applications/cmdr\", \"args\": [\"mcp\"], \"env\": {\"T\": \"secret\"}}";
    let file = format!("{before}{theirs}{after}");
    let Ok(Plan::Ask(seen)) = connect(JSONC, file.as_bytes(), &entry(), None) else {
        panic!("it should ask");
    };
    assert_eq!(seen.text(), theirs);
    assert!(!format!("{seen:?}").contains("secret"));
    assert_eq!(
        disconnect(JSONC, file.as_bytes(), &entry(), None),
        Ok(Plan::Ask(seen.clone()))
    );

    let changed = file.replace("secret", "other");
    let asked_again = connect(JSONC, changed.as_bytes(), &entry(), Some(&seen));
    assert!(matches!(asked_again, Ok(Plan::Ask(now)) if now != seen));

    let Ok(Plan::Write(replaced)) = connect(JSONC, file.as_bytes(), &entry(), Some(&seen)) else {
        panic!("it should write");
    };
    let replaced = String::from_utf8(replaced).unwrap();
    assert!(replaced.starts_with(before) && replaced.ends_with(after), "{replaced}");
    assert_eq!(connect(JSONC, replaced.as_bytes(), &entry(), None), Ok(Plan::Nothing));

    let Ok(Plan::Write(without)) = disconnect(JSONC, file.as_bytes(), &entry(), Some(&seen)) else {
        panic!("it should write");
    };
    assert_eq!(
        String::from_utf8(without).unwrap(),
        "{ // mine\n\t\"mcpServers\": {\n\t\t\"b\": {},\n\t}\n}"
    );
}

#[test]
fn a_comment_inside_our_entry_asks_before_it_goes() {
    let file = "{\"mcpServers\": {\"cmdr\": {\"command\": \"/Applications/cmdr\", /* keep */ \"args\": [\"mcp\"]}}}";
    assert_eq!(connect(JSONC, file.as_bytes(), &entry(), None), Ok(Plan::Nothing));
    assert!(matches!(
        disconnect(JSONC, file.as_bytes(), &entry(), None),
        Ok(Plan::Ask(_))
    ));
}

#[test]
fn the_order_of_fields_is_no_difference() {
    let file = r#"{"mcpServers": {"cmdr": {"args": ["mcp"], "command": "/Applications/cmdr"}}}"#;
    assert_eq!(connect(JSONC, file.as_bytes(), &entry(), None), Ok(Plan::Nothing));
}

#[test]
fn what_cant_be_edited_is_refused_by_kind() {
    for (text, problem) in [
        ("{", Problem::NotParsed),
        ("{\"a\": 1,, }", Problem::NotParsed),
        ("[,]", Problem::NotParsed),
        ("{,}", Problem::NotParsed),
        ("{} x", Problem::NotParsed),
        ("{} /* open", Problem::NotParsed),
        ("// only a comment", Problem::NotParsed),
        ("{\"mcpServers\": {\"a\": \"open}}", Problem::NotParsed),
        ("{'mcpServers': {}}", Problem::NotParsed),
        ("[]", Problem::NotATable),
        ("null", Problem::NotATable),
        ("\"mcpServers\"", Problem::NotATable),
        ("{\"mcpServers\": null}", Problem::NotATable),
        ("{\"mcpServers\": []}", Problem::NotATable),
        ("{\"mcpServers\": \"{}\"}", Problem::NotATable),
        ("{\"mcpServers\": {}, \"mcpServers\": {}}", Problem::DuplicateKey),
        ("{\"mcpServers\": {}, \"mcp\\u0053ervers\": {}}", Problem::DuplicateKey),
        (
            "{\"mcpServers\": {\"cmdr\": {}, \"\\u0063mdr\": {}}}",
            Problem::DuplicateKey,
        ),
    ] {
        assert_eq!(refusal(JSONC, text.as_bytes()), problem, "{text}");
    }
    assert_eq!(refusal(JSONC, b"{\"a\": \"\xff\"}"), Problem::NotUtf8);
    // UTF-16 with its mark, as Notepad can save it.
    assert_eq!(refusal(JSONC, b"\xff\xfe{\0}\0"), Problem::NotUtf8);
}

#[test]
fn an_app_that_reads_plain_json_only_gets_no_file_it_cant_read() {
    for text in ["{} // c", "{\"a\": 1,}", "/* c */ {}"] {
        assert_eq!(
            refusal(Format::PlainJson, text.as_bytes()),
            Problem::NotPlainJson,
            "{text}"
        );
    }
    let url = br#"{"a": "https://example.com/*,}*/"}"#;
    assert!(matches!(
        connect(Format::PlainJson, url, &entry(), None),
        Ok(Plan::Write(_))
    ));
}

#[test]
fn nesting_too_deep_is_refused_without_a_crash() {
    let deep = |levels: usize| format!("{{\"a\": {}{}}}", "[".repeat(levels), "]".repeat(levels));
    assert_eq!(refusal(JSONC, deep(200_000).as_bytes()), Problem::NotParsed);
    assert!(removed(&added(&deep(100))).contains("mcpServers"));
}

/// A blank or a comment, wherever JSON allows one.
fn gap() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "",
        " ",
        "\n",
        "\r\n\t",
        " // a \"{,\n",
        "/* } , */",
        "\n  /* b */\n  ",
    ])
    .prop_map(str::to_owned)
}

fn value() -> impl Strategy<Value = String> {
    let leaf = prop::sample::select(vec![
        "1",
        "null",
        "\"}\"",
        "\"\\\\\\\"\"",
        "\"// é\"",
        "-1.5e3",
        "{}",
        "[]",
    ]);
    leaf.prop_map(str::to_owned).prop_recursive(3, 12, 3, |inner| {
        prop::collection::vec((gap(), inner, gap()), 1..3).prop_map(|items| {
            let items: Vec<_> = items.into_iter().map(|(a, item, b)| format!("{a}{item}{b}")).collect();
            format!("[{}]", items.join(","))
        })
    })
}

prop_compose! {
    /// An object of `names`, laid out any way it can be.
    fn object(names: &'static [&'static str])(
        members in prop::collection::vec((gap(), gap(), gap(), value(), gap()), 0..=names.len()),
        trailing in any::<bool>(),
        tail in gap(),
    ) -> String {
        let members: Vec<_> = members.iter().zip(names).map(|((a, b, c, value, d), name)| {
            format!("{a}\"{name}\"{b}:{c}{value}{d}")
        }).collect();
        let comma = if trailing && !members.is_empty() { "," } else { "" };
        format!("{{{}{comma}{tail}}}", members.join(","))
    }
}

proptest! {
    #[test]
    fn any_layout_comes_back_to_the_byte(
        servers in object(&["a", "b", "Cmdr"]),
        (a, b, c, d) in (gap(), gap(), gap(), gap()),
        other in value(),
        first in any::<bool>(),
    ) {
        let servers = format!("{a}\"mcpServers\"{b}:{c}{servers}{d}");
        let other = format!("{b}\"other\":{a}{other}{c}");
        let file = if first { format!("{a}{{{servers},{other}}}{b}") } else { format!("{{{other},{servers}}}{c}") };
        let with = added(&file);
        prop_assert_eq!(connect(JSONC, with.as_bytes(), &entry(), None), Ok(Plan::Nothing));
        let without = removed(&with);
        // The one thing two files can't be told apart by: braces that held only blank lines.
        let blank = |text: &str| {
            let braces = json::Json::read(text).expect("it parsed").servers_text().to_owned();
            braces.trim().is_empty() && braces.contains('\n')
        };
        if blank(&file) {
            prop_assert_eq!(value_of(JSONC, &without), value_of(JSONC, &file));
        } else {
            prop_assert_eq!(without, file);
        }
    }

    #[test]
    fn a_yes_for_another_entry_changes_nothing_around_it(
        (before, after) in (prop::collection::vec((gap(), value(), gap()), 0..3), prop::collection::vec((gap(), value(), gap()), 0..3)),
        (a, b, c, d) in (gap(), gap(), gap(), gap()),
        (theirs, trailing) in (value(), any::<bool>()),
    ) {
        let members = |list: &[(String, String, String)], name: &str| -> Vec<String> {
            list.iter().enumerate().map(|(at, (a, value, b))| format!("{a}\"{name}{at}\": {value}{b}")).collect()
        };
        let start: String = members(&before, "b").iter().map(|member| format!("{member},")).collect();
        let mut end: String = members(&after, "a").iter().map(|member| format!(",{member}")).collect();
        end.push_str(if trailing { "," } else { "" });
        let (start, end) = (format!("{a}{{\"mcpServers\":{b}{{{start}{c}"), format!("{d}{end}{a}}}{b}}}{c}"));
        let file = format!("{start}\"cmdr\":{b}{theirs}{end}");

        let Ok(Plan::Ask(seen)) = connect(JSONC, file.as_bytes(), &entry(), None) else {
            panic!("{file:?} should ask");
        };
        let replaced = written(connect(JSONC, file.as_bytes(), &entry(), Some(&seen)));
        prop_assert!(replaced.starts_with(&start) && replaced.ends_with(&end), "{file:?} became {replaced:?}");

        let without = written(disconnect(JSONC, file.as_bytes(), &entry(), Some(&seen)));
        let solid = |text: &str| text.split_whitespace().collect::<String>();
        let commas = |text: &str| text.matches(',').count();
        let others = !before.is_empty() || !after.is_empty() || trailing;
        prop_assert_eq!(solid(&without).replace(',', ""), solid(&format!("{start}{end}")).replace(',', ""));
        prop_assert_eq!(commas(&without) + usize::from(others), commas(&format!("{start}{end}")));
        // Every comment is still one, and says what it said.
        let around = file.replacen(seen.text(), "\"cmdr\": 0", 1);
        let comments = |text: &str| -> Vec<String> {
            json::Json::read(text).expect("it parsed").comment_texts().iter().map(ToString::to_string).collect()
        };
        prop_assert_eq!(comments(&without), comments(&around), "{:?} became {:?}", file, without);
    }

    #[test]
    fn any_text_gets_an_answer(text in "[{}\\[\\]\",:/*\\\\ \na-z0-9]{0,60}") {
        let _ = connect(JSONC, text.as_bytes(), &entry(), None);
        let _ = disconnect(JSONC, format!("{{\"mcpServers\": {text}").as_bytes(), &entry(), None);
    }
}
