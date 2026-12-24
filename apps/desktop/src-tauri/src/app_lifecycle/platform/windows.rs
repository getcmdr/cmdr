//! Windows: reveals from other apps arrive, so they park while there is no window.

pub(crate) fn forget_parked_reveals() {
    crate::reveal::delivery::forget_frontend();
}
