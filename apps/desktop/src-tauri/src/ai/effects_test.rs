//! A stop's order, and that nobody listening is said out loud. What the app really connects:
//! `crate::ai_effects`' tests.

use std::sync::{Arc, Mutex};

use super::*;
use crate::ai::stream_registry::{register_stream, unregister_stream};
use crate::ignore_poison::IgnorePoison;
use crate::test_support::capture_logs;

/// Turns first, then the suggestion streams, then the verdict, each over before the next.
#[test]
fn a_stop_ends_turns_then_streams_then_verdicts() {
    let stream = register_stream("effects-order-test");
    let heard: Arc<Mutex<Vec<(&str, bool)>>> = Arc::default();
    let note = |what: &'static str, count: usize| {
        let (heard, stream) = (Arc::clone(&heard), stream.clone());
        Box::new(move || {
            heard.lock_ignore_poison().push((what, stream.is_cancelled()));
            count
        })
    };
    connect(AiEffects {
        stop_turns: note("turns", 2),
        stop_verdicts: note("verdicts", 1),
        readiness_moved: Box::new(|| {}),
        provider_configured: Box::new(|_| {}),
    });

    let stopped = stop_calls();
    unregister_stream("effects-order-test");

    assert_eq!(
        *heard.lock_ignore_poison(),
        [("turns", false), ("verdicts", true)],
        "with whether the suggestion stream had already stopped"
    );
    assert_eq!((stopped.turns, stopped.verdicts), (2, 1));
    assert!(stopped.requests >= 1);
}

/// A stop nobody listens to still ends what this module owns, and leaves an error behind.
#[test]
fn a_stop_with_nobody_connected_is_an_error_in_the_log() {
    let stream = register_stream("effects-unconnected-test");

    let (stopped, logs) = capture_logs(stop_calls);
    unregister_stream("effects-unconnected-test");

    assert!(stream.is_cancelled());
    assert_eq!((stopped.turns, stopped.verdicts), (0, 0));
    assert!(
        logs.iter()
            .any(|line| line.target == "ai::effects" && line.level == log::Level::Error),
        "nothing said that the running turns went on"
    );
}

/// Two lists can't both run, so the one that lost says so.
#[test]
fn a_second_connect_is_an_error_in_the_log() {
    let list = || AiEffects {
        stop_turns: Box::new(|| 0),
        stop_verdicts: Box::new(|| 0),
        readiness_moved: Box::new(|| {}),
        provider_configured: Box::new(|_| {}),
    };
    connect(list());

    let ((), logs) = capture_logs(|| connect(list()));

    assert!(
        logs.iter()
            .any(|line| line.target == "ai::effects" && line.level == log::Level::Error)
    );
}
