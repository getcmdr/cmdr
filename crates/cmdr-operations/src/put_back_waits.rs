//! [`PutBackWaits`]: the waiting one operation may do for originals something else holds. A
//! leaf of its own, since the operation's state holds it and `put_back.rs` reads that state.

#[cfg(test)]
use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::rollback::InUseWaits;

/// The waiting one operation may still do for originals going back to their names.
// DEFAULT-OK: a fresh operation has waited for nothing and nobody stopped its waiting.
#[derive(Default)]
pub(crate) struct PutBackWaits {
    left: Mutex<InUseWaits<'static>>,
    /// Somebody stopped the waiting: nothing of this operation waits any more.
    over: AtomicBool,
    /// Answers for the next local renames home, and what else happens at each: no portable
    /// test can make the OS call a file busy.
    #[cfg(test)]
    script: Mutex<Option<LocalScript>>,
}

/// What a test makes the local rename home meet, given how many there were before it.
#[cfg(test)]
type LocalScript = Box<dyn FnMut(usize) -> Option<io::Error> + Send>;

impl PutBackWaits {
    /// No original of this operation waits any more, and one waiting now stops.
    pub(crate) fn end(&self) {
        self.over.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// How long to wait before an original's next try, after `retries` of them.
    pub(crate) fn next(&self, retries: usize) -> Option<Duration> {
        if self.is_over() {
            return None;
        }
        self.left.lock_ignore_poison().before_put_back(retries)
    }

    /// Makes this operation's local renames home answer what `script` says; `None` lets the
    /// real rename run.
    #[cfg(test)]
    pub(crate) fn script_local(&self, script: impl FnMut(usize) -> Option<io::Error> + Send + 'static) {
        *self.script.lock_ignore_poison() = Some(Box::new(script));
    }

    #[cfg(test)]
    pub(crate) fn scripted(&self, tried: usize) -> Option<io::Error> {
        self.script
            .lock_ignore_poison()
            .as_mut()
            .and_then(|script| script(tried))
    }
}
