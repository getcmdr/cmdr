//! What stderr says about a read's answer: that it's only a page of what's there, and what Cmdr's own notes
//! say it didn't cover. With `--json` too, since a script's person reads stderr.

use serde_json::Value;

use crate::plain::shown;
use crate::said::said;
use crate::verbs::{Verb, Verbs};

/// A line for each, with nothing in it that a terminal obeys. None for a verb whose answer isn't a list:
/// plain output shows all of that.
pub(crate) fn of(verbs: &Verbs, verb: &Verb, params: &Value, answer: &Value) -> Vec<String> {
    if verb.rows.is_none() {
        return Vec::new();
    }
    let notes = answer["notes"].as_array().into_iter().flatten();
    let notes = std::iter::once(&answer["coverage"]["note"])
        .chain(notes)
        .filter_map(Value::as_str)
        .map(|note| shown(said(verbs, verb, note)));
    cut_short(verb, params, answer).into_iter().chain(notes).collect()
}

/// That there's more, and how to get to it.
fn cut_short(verb: &Verb, params: &Value, answer: &Value) -> Option<String> {
    let count = |key: &str| answer[key].as_u64();
    let returned = count("returned")?;
    if params["countOnly"] == Value::Bool(true) {
        return None;
    }
    // `search` counts its matches, and may stop counting: `≥` says so.
    if let Some(matches) = count("matchCount") {
        let all = answer["matchCountHuman"]
            .as_str()
            .map_or_else(|| format!("{} matches", grouped(matches)), shown);
        return (returned < matches).then(|| {
            format!(
                "{} of {all} shown. Raise --limit, or narrow the search down.",
                grouped(returned)
            )
        });
    }
    let has_an_offset = verb.flags.iter().any(|flag| flag.name == "offset");
    let next = params["offset"].as_u64().unwrap_or(0) + returned;
    let total = count("total").filter(|total| has_an_offset && returned > 0 && next < *total)?;
    let at_least = match answer["totalIsLowerBound"] == Value::Bool(true) {
        true => "at least ",
        false => "",
    };
    Some(format!(
        "{} of {at_least}{} shown. Go on with --offset {next}.",
        grouped(returned),
        grouped(total)
    ))
}

/// `1234567` as `1,234,567`.
fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn notes(verb: &str, params: &Value, answer: &Value) -> Vec<String> {
        let verbs = Verbs::read().expect("the embedded file reads");
        of(&verbs, verbs.find(verb).expect("a verb"), params, answer)
    }

    #[test]
    fn a_page_says_where_the_next_one_starts_and_the_last_one_says_nothing() {
        let page = json!({ "returned": 50, "total": 12_345, "truncated": true });
        assert_eq!(
            notes("list", &json!({ "offset": 1000 }), &page),
            ["50 of 12,345 shown. Go on with --offset 1050."]
        );
        // `job-items` says `truncated` on its last page too.
        let last = json!({ "returned": 1, "total": 3, "truncated": true });
        assert_eq!(notes("job-items", &json!({ "offset": 2 }), &last), Vec::<String>::new());
        assert_eq!(
            notes("list", &json!({}), &json!({ "returned": 3, "total": 3 })),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_search_says_what_it_left_out_and_what_it_didnt_cover() {
        let answer = json!({
            "matchCount": 3, "matchCountHuman": "≥ 3 matches", "returned": 1, "truncated": false,
            "notes": ["Note: Cmdr can't search /srv\u{1b}[2J yet. Browse it with list_dir instead."],
        });
        assert_eq!(
            notes("search", &json!({}), &answer),
            [
                "1 of ≥ 3 matches shown. Raise --limit, or narrow the search down.",
                r"Note: Cmdr can't search /srv\u{1b}[2J yet. Browse it with cmdr list instead.",
            ]
        );
        let counted = json!({ "matchCount": 3, "returned": 0 });
        assert_eq!(
            notes("search", &json!({ "countOnly": true }), &counted),
            Vec::<String>::new()
        );
    }
}
