//! What a command says while it runs: lines for a person on stderr, one of them live on a terminal, and
//! with `--jsonl` an event a line on stdout.

use std::io::Write;

use serde_json::{Value, json};

use crate::plain::{json_line, shown};
use crate::sentences;
use crate::sizes::Units;

/// How an answer comes out on stdout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    /// For a person.
    Plain,
    /// `--json`: one object.
    Json,
    /// `--jsonl`: an object for each thing that happens, `end` last.
    JsonLines,
}

pub(crate) struct Voice<'o> {
    pub(crate) out: &'o mut dyn Write,
    pub(crate) err: &'o mut dyn Write,
    pub(crate) format: Format,
    /// Whether stderr is a terminal, so a line there can change.
    pub(crate) live: bool,
    /// How long the live line is now.
    pub(crate) on_screen: usize,
    /// How the person's window writes a size, once Cmdr has said.
    pub(crate) units: Units,
}

impl Voice<'_> {
    /// A line for a person.
    pub(crate) fn say(&mut self, line: &str) {
        self.clear();
        let _ = writeln!(self.err, "cmdr: {}", shown(line));
    }

    /// `event`, with `--jsonl` alone.
    pub(crate) fn event(&mut self, event: &Value) {
        if self.format == Format::JsonLines {
            // A reader that left is found out at the end, and the job goes on without it.
            let _ = writeln!(self.out, "{}", json_line(event)).and_then(|()| self.out.flush());
        }
    }

    /// How far a job is, as `operation_status` answered it.
    pub(crate) fn progress(&mut self, id: &str, status: &Value) {
        self.event(&json!({
            "event": "progress",
            "operationId": id,
            "state": status["state"],
            "progress": status["progress"],
        }));
        if !self.live {
            return;
        }
        let line = match (
            status["state"].as_str(),
            sentences::how_far(&status["progress"], self.units),
        ) {
            (Some("queued"), _) => "waiting for its turn".to_string(),
            (_, Some(far)) => far,
            _ => "getting ready".to_string(),
        };
        let line = format!("cmdr: {line}");
        let width = line.chars().count();
        let gap = " ".repeat(self.on_screen.saturating_sub(width));
        let _ = write!(self.err, "\r{line}{gap}").and_then(|()| self.err.flush());
        self.on_screen = width.max(self.on_screen);
    }

    /// Takes the live line away, so what comes next starts on an empty one.
    pub(crate) fn clear(&mut self) {
        if self.on_screen > 0 {
            let _ = write!(self.err, "\r{}\r", " ".repeat(self.on_screen));
            self.on_screen = 0;
        }
    }
}
