//! The stack an error was logged from, and the debug record that carries it.
//!
//! In a stripped build naming a stack takes about 0.1 s (`own_frames`), and errors are logged from
//! any thread, the main one included. So there an error only walks its stack, and the storm guard,
//! which every record passes, hands it to its [`StackNamer`]: one background thread that names it
//! and writes the record, a moment after the error line.

use std::backtrace::Backtrace;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, OnceLock};

use log::kv;

use crate::own_frames;

/// Stacks that may wait for their names. Past this they're written as they are, so a burst of errors
/// costs no memory.
const WAITING: usize = 32;

/// A captured stack, for [`report_error`](super::report_error).
#[derive(Debug)]
pub struct CallStack(Stack);

#[derive(Debug)]
enum Stack {
    /// This build's file names its own frames, and `std` reads it.
    Std(Backtrace),
    /// Return addresses in this process, to be named on the background thread.
    Addresses(Vec<u64>),
    /// Frames somebody else named already, one per line.
    Named(String),
}

impl CallStack {
    /// The caller's stack. Cheap, and never looks a name up in a shipped Mac app.
    pub fn capture() -> Self {
        Self(match own_frames::addresses_std_cannot_name() {
            Some(addresses) => Stack::Addresses(addresses),
            None => Stack::Std(Backtrace::force_capture()),
        })
    }

    /// Frames named elsewhere, one per line: a panic's, captured on the thread that panicked.
    pub fn named(frames: String) -> Self {
        Self(Stack::Named(frames))
    }

    /// Writes the stack as a debug record that opens with `heading`.
    pub(super) fn log_under(self, heading: String) {
        match self.0 {
            Stack::Std(backtrace) => write(&heading, &backtrace),
            Stack::Named(frames) => write(&heading, &frames),
            Stack::Addresses(addresses) => {
                let stack = Unnamed { heading, addresses };
                log::logger().log(
                    &log::Record::builder()
                        .level(log::Level::Debug)
                        .target(super::BACKTRACE_TARGET)
                        .module_path_static(Some(module_path!()))
                        .args(format_args!("{}\n{}", stack.heading, Bare(&stack.addresses)))
                        .key_values(&stack)
                        .build(),
                );
            }
        }
    }
}

fn write(heading: &str, frames: &dyn std::fmt::Display) {
    log::debug!(target: super::BACKTRACE_TARGET, "{heading}\n{frames}");
}

/// A stack without its names, rendered only if somebody writes it: `Cmdr+0x…`, which the release's
/// unstripped binary resolves.
struct Bare<'a>(&'a [u64]);

impl std::fmt::Display for Bare<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&number(&own_frames::bare_frames(self.0)))
    }
}

/// A stack that still needs its names. It travels beside its record's text, as the record's
/// key-values, so whoever names it reads numbers and never the text.
#[derive(Debug, Default, PartialEq, Eq)]
struct Unnamed {
    heading: String,
    addresses: Vec<u64>,
}

const HEADING: &str = "heading";
const ADDRESS: &str = "address";

impl kv::Source for Unnamed {
    fn visit<'kvs>(&'kvs self, visitor: &mut dyn kv::VisitSource<'kvs>) -> Result<(), kv::Error> {
        visitor.visit_pair(kv::Key::from(HEADING), kv::Value::from(self.heading.as_str()))?;
        for &address in &self.addresses {
            visitor.visit_pair(kv::Key::from(ADDRESS), kv::Value::from(address))?;
        }
        Ok(())
    }
}

impl<'kvs> kv::VisitSource<'kvs> for Unnamed {
    fn visit_pair(&mut self, key: kv::Key<'kvs>, value: kv::Value<'kvs>) -> Result<(), kv::Error> {
        if key == kv::Key::from(HEADING) {
            self.heading = value.to_string();
        } else if let Some(address) = value.to_u64() {
            self.addresses.push(address);
        }
        Ok(())
    }
}

impl Unnamed {
    /// What `record` carries, or `None` when its stack is named already.
    fn of(record: &log::Record<'_>) -> Option<Self> {
        let mut stack = Self::default();
        record.key_values().visit(&mut stack).ok()?;
        (!stack.addresses.is_empty()).then_some(stack)
    }
}

/// Names the stacks that pass the storm guard without names, on a thread of its own that starts
/// with the first one, and writes them to `inner`.
pub(super) struct StackNamer {
    inner: Arc<dyn log::Log>,
    /// `None` when the thread couldn't start.
    queue: OnceLock<Option<SyncSender<Unnamed>>>,
}

impl StackNamer {
    pub(super) fn new(inner: Arc<dyn log::Log>) -> Self {
        Self {
            inner,
            queue: OnceLock::new(),
        }
    }

    /// Takes over a backtrace record that has no names yet. `false` leaves it to the caller: it's
    /// named, or too many are waiting.
    pub(super) fn takes_over(&self, record: &log::Record<'_>) -> bool {
        let Some(stack) = Unnamed::of(record) else {
            return false;
        };
        let queue = self.queue.get_or_init(|| {
            let (sender, waiting) = sync_channel(WAITING);
            let inner = Arc::clone(&self.inner);
            std::thread::Builder::new()
                .name("stack-namer".to_string())
                .spawn(move || name_and_write(&waiting, &*inner))
                .ok()
                .map(|_| sender)
        });
        queue.as_ref().is_some_and(|queue| queue.try_send(stack).is_ok())
    }
}

/// Names whatever is waiting in one go, since a lookup costs the same for one stack as for many.
fn name_and_write(waiting: &Receiver<Unnamed>, inner: &dyn log::Log) {
    while let Ok(first) = waiting.recv() {
        let (headings, stacks): (Vec<String>, Vec<Vec<u64>>) = std::iter::once(first)
            .chain(waiting.try_iter().take(WAITING))
            .map(|stack| (stack.heading, stack.addresses))
            .unzip();
        for (heading, frames) in headings.iter().zip(own_frames::name_stacks(&stacks)) {
            inner.log(
                &log::Record::builder()
                    .level(log::Level::Debug)
                    .target(super::BACKTRACE_TARGET)
                    .module_path_static(Some(module_path!()))
                    .args(format_args!("{heading}\n{}", number(&frames)))
                    .build(),
            );
        }
    }
}

/// `   0: cmdr_lib::run`, as `std` prints a backtrace.
fn number(frames: &[String]) -> String {
    let lines: Vec<String> = frames
        .iter()
        .enumerate()
        .map(|(index, frame)| format!("{index:>4}: {frame}"))
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::capture_logs;

    #[test]
    fn a_named_stack_is_written_under_its_heading() {
        let ((), logs) =
            capture_logs(|| CallStack::named("a\nb".to_string()).log_under("Backtrace for it:".to_string()));
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].target, super::super::BACKTRACE_TARGET);
        assert_eq!(logs[0].message, "Backtrace for it:\na\nb");
    }

    #[test]
    fn frames_are_numbered_as_std_prints_them() {
        assert_eq!(
            number(&["main".to_string(), "start".to_string()]),
            "   0: main\n   1: start"
        );
    }

    /// Collects what the namer writes, and says when it has.
    struct Sink(std::sync::mpsc::Sender<String>);

    impl log::Log for Sink {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            let _ = self.0.send(format!("{} {}", record.target(), record.args()));
        }
        fn flush(&self) {}
    }

    #[test]
    fn a_stack_without_names_is_written_later_with_them() {
        let (sender, written) = std::sync::mpsc::channel();
        let namer = StackNamer::new(Arc::new(Sink(sender)));
        let stack = Unnamed {
            heading: "Backtrace for it:".to_string(),
            addresses: vec![0],
        };
        assert!(namer.takes_over(&log::Record::builder().key_values(&stack).build()));
        let line = written
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the namer writes it");
        assert_eq!(
            line,
            format!(
                "{} Backtrace for it:\n   0: 0x0000000000000000",
                super::super::BACKTRACE_TARGET
            )
        );
    }

    #[test]
    fn a_record_with_names_stays_with_the_guard() {
        let (sender, _written) = std::sync::mpsc::channel();
        assert!(!StackNamer::new(Arc::new(Sink(sender))).takes_over(&log::Record::builder().build()));
    }

    #[test]
    fn without_a_guard_a_stack_keeps_its_addresses() {
        let stack = CallStack(Stack::Addresses(vec![0x10]));
        let ((), logs) = capture_logs(|| stack.log_under("Backtrace for it:".to_string()));
        assert_eq!(logs[0].message, "Backtrace for it:\n   0: 0x0000000000000010");
    }
}
