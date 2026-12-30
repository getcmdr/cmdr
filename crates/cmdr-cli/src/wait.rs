//! A verb's jobs, waited for until they're over (`docs/specs/cli-output-contract.md` § Changes, waiting, and
//! people). Each wait is one `operation_status` with `untilProgress`, which Cmdr holds until something
//! happens, so nothing here polls.
//!
//! ❗ Nothing here calls a job done. The code is Cmdr's (`exit_code.rs`), and every way a wait ends without
//! the job over has a code that isn't 0.

use std::io::Write;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::forward::{Next, Reply, Talk};
use crate::said::said;
use crate::verbs::{Verb, Verbs, Waits};
use crate::voice::Voice;

/// The most one `operation_status` may wait, which the tool's schema says.
const ONE_WAIT: u64 = 55;

/// How long past its own wait an answer may take. No person is behind it, so a Cmdr that takes longer hangs.
/// Given twice: a computer that slept wakes with the time up and the answer still on its way.
const PATIENCE: Duration = Duration::from_secs(30);

/// The gap between two looks at a paused job that's being cancelled. Cmdr answers at once about one that's
/// paused, and it's paused until it has stopped, which takes milliseconds.
const STOPPING: Duration = Duration::from_millis(100);

/// The exit codes a wait looks at (the contract's § Exit codes).
const NOT_THERE: u8 = 6;
const NOT_OVER: u8 = 10;

/// How the wait for one job ended. `status` is `operation_status`' last answer about it.
#[derive(Debug, PartialEq)]
pub(crate) enum Ended {
    /// It's over, and Cmdr reads it as `exit`.
    Over { status: Value, exit: Option<u8> },
    /// Cmdr knows no such job.
    Unknown { status: Value },
    /// It stopped on a question, or somebody paused it.
    NeedsSomeone { status: Value },
    /// `--timeout` is up, and it goes on.
    TimeIsUp { status: Value },
    /// Ctrl-C, for a job that isn't this command's own, or that Cmdr won't cancel.
    LeftAlone,
    /// Cmdr refused to say, or something in it broke.
    Refused(Reply),
    /// The connection broke, or Cmdr stopped answering.
    Lost,
}

/// One command's wait, over all its jobs.
pub(crate) struct Waiting<'w, 'o, W> {
    pub(crate) verbs: &'w Verbs,
    pub(crate) verb: &'w Verb,
    pub(crate) talk: &'w mut Talk<W>,
    pub(crate) voice: &'w mut Voice<'o>,
    pub(crate) waits: Waits,
    /// When `--timeout` is up.
    pub(crate) until: Option<Instant>,
    /// Ctrl-C came, so the job is being cancelled.
    pub(crate) interrupted: bool,
    /// The call that cancels it, which only answers when it can't.
    pub(crate) cancelling: Option<u64>,
    /// Cmdr refused to cancel it.
    pub(crate) goes_on: bool,
}

impl<W: Write> Waiting<'_, '_, W> {
    /// Cancels job `id`, for a Ctrl-C.
    pub(crate) fn cancel(&mut self, id: &str) {
        self.interrupted = true;
        self.voice
            .say("Cancelling. What has arrived stays. Ctrl-C again ends this command right away.");
        let cancel = json!({ "action": "cancel", "operationIds": [id] });
        // A connection that broke is found out by the wait.
        self.cancelling = self.talk.ask("queue", &cancel).ok();
    }

    /// Waits until job `id` is over, or until something else ends the wait.
    pub(crate) fn for_job(&mut self, id: &str) -> Ended {
        loop {
            let wait = self.until.map_or(ONE_WAIT, |until| {
                let left = until.saturating_duration_since(Instant::now()).as_secs_f64().ceil();
                ONE_WAIT.min(left as u64)
            });
            let ask = json!({ "operationId": id, "waitSeconds": wait, "untilProgress": true });
            let Ok(asked) = self.talk.ask("operation_status", &ask) else {
                return Ended::Lost;
            };
            let (text, exit) = match self.answer_to(asked, id, Duration::from_secs(wait) + PATIENCE) {
                Ok(Reply::Answer { text, exit, .. }) => (text, exit),
                Ok(refusal) => return Ended::Refused(refusal),
                Err(ended) => return ended,
            };
            let Ok(status) = serde_json::from_str::<Value>(&text) else {
                return Ended::Lost;
            };
            match exit {
                Some(NOT_OVER) => {}
                Some(NOT_THERE) => return Ended::Unknown { status },
                exit => return Ended::Over { status, exit },
            }
            match status["waited"].as_str() {
                Some("progress") => self.voice.progress(id, &status),
                Some(_) if self.until.is_none_or(|until| Instant::now() < until) => {}
                Some(_) => return Ended::TimeIsUp { status },
                None if wait == 0 => return Ended::TimeIsUp { status },
                None if self.goes_on => return Ended::LeftAlone,
                // Paused until it has stopped.
                None if self.interrupted || self.waits == Waits::ForWhatItStops => std::thread::sleep(STOPPING),
                None => return Ended::NeedsSomeone { status },
            }
        }
    }

    /// The answer to call `asked`, with a Ctrl-C on the way taken care of.
    fn answer_to(&mut self, asked: u64, id: &str, patience: Duration) -> Result<Reply, Ended> {
        let mut until = Instant::now() + patience;
        let mut was_late = false;
        loop {
            match self.talk.next(Some(until)) {
                Next::Reply(replied, reply) if replied == asked => return Ok(reply),
                Next::Reply(replied, Reply::Refusal { message, .. }) if Some(replied) == self.cancelling => {
                    self.voice.say(&said(self.verbs, self.verb, &message));
                    self.goes_on = true;
                }
                Next::Reply(..) => {}
                Next::CtrlC if self.waits == Waits::ForItsOwn => self.cancel(id),
                Next::CtrlC => return Err(Ended::LeftAlone),
                Next::Late if !was_late => {
                    was_late = true;
                    until = Instant::now() + PATIENCE;
                }
                Next::Late | Next::Gone => return Err(Ended::Lost),
            }
        }
    }
}
