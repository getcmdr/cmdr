//! Who hears that the license changed. Licensing knows none of them: each one subscribes.

use std::sync::{Arc, RwLock};

use crate::ignore_poison::RwLockIgnorePoison;

/// What runs when the license status may have changed.
type StatusListener = Arc<dyn Fn() + Send + Sync>;

static STATUS_LISTENERS: RwLock<Vec<StatusListener>> = RwLock::new(Vec::new());

/// Adds a listener that runs on every `app_status::refresh_window_title`, so on every license change, on the
/// thread that made it. Keep it quick.
pub fn on_status_changed(listener: impl Fn() + Send + Sync + 'static) {
    STATUS_LISTENERS.write_ignore_poison().push(Arc::new(listener));
}

/// Runs every listener, in the order they subscribed, on this thread.
pub(super) fn tell_status_listeners() {
    // Taken out of the lock first, so a listener may ask for the status.
    let listeners = STATUS_LISTENERS.read_ignore_poison().clone();
    for listener in listeners {
        listener();
    }
}
