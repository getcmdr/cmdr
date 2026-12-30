//! `cmdr <verb> --help`, from `verbs.json`, so it reads the same with Cmdr closed.

use crate::command_line::own_flags;
use crate::said::said;
use crate::verbs::{Does, Field, Kind, Verb, Verbs, Waits};

/// How wide the help gets: what a terminal has at least.
const WIDTH: usize = 80;

/// The help of `verb`, with no newline at its end.
pub(crate) fn of(verbs: &Verbs, verb: &Verb) -> String {
    let words: String = verb.args.iter().map(|arg| format!(" {}", as_usage(arg))).collect();
    let mut out = vec![format!("Usage: cmdr {}{words} [options]", verb.name), String::new()];
    out.extend(wrapped(&verb.brief, 0));
    let explained = |field: &Field| {
        let help = field.help.as_deref().map(|help| said(verbs, verb, help));
        match (&field.values, values_beside(field)) {
            (Some(values), None) => {
                let one_of = format!("One of {}.", values.join(", "));
                Some(help.map_or_else(|| one_of.clone(), |help| format!("{help} {one_of}")))
            }
            _ => help,
        }
    };
    if !verb.args.is_empty() {
        out.extend([String::new(), "Arguments:".to_string()]);
        for arg in &verb.args {
            entry(&mut out, &format!("<{}>", arg.name), explained(arg).as_deref());
        }
    }
    out.extend([String::new(), "Options:".to_string()]);
    for flag in &verb.flags {
        entry(
            &mut out,
            &format!("--{}{}", flag.name, takes(flag)),
            explained(flag).as_deref(),
        );
    }
    for flag in own_flags(verb) {
        let (typed, help) = own_flag(flag, verb);
        entry(&mut out, typed, Some(help));
    }
    out.push(String::new());
    out.extend(wrapped(
        match (verb.does, verb.waits) {
            // It's done once the job is, not once there's an answer.
            (_, Some(Waits::IfAsked)) => {
                "Ends with 0 only once all of the job is done, 9 when it ended with something left, and 10 while it isn't over."
            }
            (_, Some(Waits::ForItsOwn)) => {
                "Stays until the job is over. Ends with 0 only when all of it is done, so what comes after `&&` runs only then; 9 when something was left out, 10 when it isn't over, and 11 when nobody knows. Ctrl-C cancels the job, and what has arrived stays."
            }
            (_, Some(Waits::ForWhatItStops)) => {
                "Stays until the jobs have stopped, so their files are free after it. Then it ends with 0."
            }
            (Does::Reads, None) => {
                "Ends with 0 once it has the answer, 6 when there's nothing there, and 7 when Cmdr can't be reached."
            }
            (Does::Changes, None) => "Ends with 0 only when all of it is done, so what comes after `&&` runs only then.",
        },
        0,
    ));
    out.join("\n")
}

/// How one of `cmdr`'s own flags is typed, and what it does for `verb`.
fn own_flag(name: &str, verb: &Verb) -> (&'static str, &'static str) {
    match name {
        "no-wait" => (
            "--no-wait",
            "End once the job has begun, with 0. It isn't done then: `cmdr job <id> --wait` waits for that.",
        ),
        "wait" => ("--wait", "Stay until the job is over."),
        "timeout" if verb.waits == Some(Waits::IfAsked) => (
            "--timeout <seconds>",
            "With --wait: stay this long at most, then end with 10.",
        ),
        "timeout" => (
            "--timeout <seconds>",
            "Stay this long at most, counted from the job's start, then end with 10. The job goes on.",
        ),
        "json" => ("--json", "Print the answer as one line of JSON, a refusal too."),
        "jsonl" => (
            "--jsonl",
            "Print a line of JSON for each thing that happens. The last one has the answer.",
        ),
        _ => ("--help", "Show this help."),
    }
}

/// `<paths>...`, in brackets when it can be left out.
fn as_usage(arg: &Field) -> String {
    let dots = if arg.many { "..." } else { "" };
    match arg.required {
        true => format!("<{}>{dots}", arg.name),
        false => format!("[<{}>{dots}]", arg.name),
    }
}

/// The longest list of values that still reads well beside a flag.
const VALUES_WIDTH: usize = 50;

/// What a flag's value can be, after its name. A bare flag means true.
fn takes(flag: &Field) -> String {
    let value = match (values_beside(flag), flag.kind) {
        (Some(values), _) => values,
        (None, Kind::Boolean) => return String::new(),
        (None, Kind::String) => "text".to_string(),
        (None, Kind::Integer | Kind::Number) => "number".to_string(),
    };
    let again = if flag.many { ", as often as needed" } else { "" };
    format!(" <{value}>{again}")
}

fn values_beside(flag: &Field) -> Option<String> {
    let values = flag.values.as_ref()?.join("|");
    Some(values).filter(|values| values.len() <= VALUES_WIDTH)
}

fn entry(out: &mut Vec<String>, name: &str, help: Option<&str>) {
    out.push(format!("  {name}"));
    out.extend(help.map(|help| wrapped(help, 6)).unwrap_or_default());
}

/// `text` in lines of [`WIDTH`] at most, each `indent` in.
fn wrapped(text: &str, indent: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= WIDTH => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(format!("{:indent$}{word}", "")),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copys_help_says_what_to_type() {
        let verbs = Verbs::read().expect("the embedded file reads");
        let help = of(&verbs, verbs.find("copy").expect("a verb"));
        assert!(
            help.starts_with(
                "Usage: cmdr copy <paths>... <destination> [options]\n\nCopy files and folders into a folder."
            ),
            "{help}"
        );
        assert!(
            help.contains("\n  --on-conflict <skip|keepBoth>\n      What a name already taken"),
            "{help}"
        );
        assert!(help.contains("\n  --dry-run\n"), "{help}");
        assert!(help.contains("\n  --json\n"), "{help}");
        let list = of(&verbs, verbs.find("list").expect("a verb"));
        assert!(list.starts_with("Usage: cmdr list [<path>] [options]\n"), "{list}");
        let jobs = of(&verbs, verbs.find("jobs").expect("a verb"));
        assert!(
            jobs.contains("\n  --kind <text>\n      One of copy, move, delete"),
            "{jobs}"
        );
    }

    #[test]
    fn every_verb_has_help_with_all_it_takes_and_no_name_only_mcp_knows() {
        let verbs = Verbs::read().expect("the embedded file reads");
        for verb in &verbs.verbs {
            let help = of(&verbs, verb);
            for flag in &verb.flags {
                assert!(help.contains(&format!("\n  --{}", flag.name)), "{help}");
            }
            for arg in &verb.args {
                assert!(help.contains(&format!("\n  <{}>", arg.name)), "{help}");
                assert!(arg.help.is_some(), "`{}` doesn't explain `{}`", verb.name, arg.name);
            }
            let long = help.lines().find(|line| line.chars().count() > WIDTH);
            assert_eq!(long, None, "`{}`", verb.name);
            for flag in own_flags(verb) {
                assert!(help.contains(&format!("\n  --{flag}")), "{help}");
            }
            for word in ["cmdr://", "_items", "volumeId", "operationId"] {
                assert!(!help.contains(word), "`{}` says {word}: {help}", verb.name);
            }
        }
    }
}
