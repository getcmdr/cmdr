//! A slow lookup the caller can't wait on for long: answered from a cache while its key and age
//! say it's still true, else run on its own thread and waited for at most a budget. Past the
//! budget the caller goes on without it, and the thread's answer lands in the cache for the next
//! call. At most one runs at a time, so a lookup stuck on a stalled mount holds one thread, not
//! one per right-click.
//!
//! "Send to" finds its apps through it: each one is a LaunchServices lookup, or a `stat` of a
//! saved path that can hang on a dead mount (`file_system/DETAILS.md` § "Send to").

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::ignore_poison::IgnorePoison;

/// How long an answer stays good for its key. Nothing tells Cmdr an app was dragged into or out
/// of a folder, so this bounds how stale "isn't installed" can get (the "Open with" candidates'
/// cache has the same fallback).
const ANSWER_TTL: Duration = Duration::from_secs(30 * 60);

/// Stack for the lookup thread: LaunchServices can descend into FileProvider XPC, which a
/// small stack can't hold (`file_system/CLAUDE.md` § threading).
const THREAD_STACK_SIZE: usize = 8 * 1024 * 1024;

pub struct Lookup<K, T> {
    state: Arc<Mutex<State<K, T>>>,
}

struct State<K, T> {
    /// The last answer, the key it answers, and when it landed.
    answer: Option<(K, Instant, T)>,
    /// Whether a lookup is running now.
    running: bool,
}

impl<K, T> Default for Lookup<K, T> {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                answer: None,
                running: false,
            })),
        }
    }
}

/// Clears `running` when the lookup thread ends, panic included, so one bad lookup can't stop
/// every later one.
struct RunningGuard<K, T>(Arc<Mutex<State<K, T>>>);

impl<K, T> Drop for RunningGuard<K, T> {
    fn drop(&mut self) {
        self.0.lock_ignore_poison().running = false;
    }
}

impl<K, T> Lookup<K, T>
where
    K: PartialEq + Clone + Send + 'static,
    T: Clone + Send + 'static,
{
    /// The answer for `key`: the cached one while it's fresh, else `work`'s, waited for at most
    /// `budget`. `None` when `work` didn't answer in time, or when another lookup is still
    /// running: the caller goes on without, and a later call finds the answer cached.
    pub fn get(&self, key: K, budget: Duration, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        {
            let mut state = self.state.lock_ignore_poison();
            if let Some((answered, at, value)) = &state.answer
                && *answered == key
                && at.elapsed() < ANSWER_TTL
            {
                return Some(value.clone());
            }
            if state.running {
                return None;
            }
            state.running = true;
        }
        let (tx, rx) = mpsc::channel();
        let state = Arc::clone(&self.state);
        let thread_key = key.clone();
        let spawned = std::thread::Builder::new()
            .name("send_to_lookup".into())
            .stack_size(THREAD_STACK_SIZE)
            .spawn(move || {
                let guard = RunningGuard(Arc::clone(&state));
                let value = work();
                state.lock_ignore_poison().answer = Some((thread_key, Instant::now(), value.clone()));
                drop(guard);
                // The caller may have stopped waiting; the cache has it either way.
                let _ = tx.send(value);
            });
        if let Err(e) = spawned {
            log::warn!(target: "send_to", "Couldn't start a Send to lookup: {e}");
            self.state.lock_ignore_poison().running = false;
            return None;
        }
        rx.recv_timeout(budget).ok()
    }
}
