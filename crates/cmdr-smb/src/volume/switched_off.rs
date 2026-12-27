//! A person switched the direct connection off: this share's sessions close now, and
//! none comes back.
//!
//! Unlike an unmount, the share may be fine, and the app serves it another way a moment
//! later. Unlike a drop, there's nothing to wait for. So everything on this share fails
//! with one typed reason, [`VolumeError::DirectConnectionOff`], and stops there:
//!
//! - **A call in flight** is dropped where it stands ([`SmbVolumeInner::unless_switched_off`],
//!   which every fallible `Volume` method runs through). What the server did with it is
//!   as unknown as after any cut-off call, which is why the error is a transport fault:
//!   the copy engine settles it the same way, and only the retry and the wait are off.
//! - **Every connection** is closed: the main session, the transfer session, the scan and
//!   tag pools, the watcher, and the DFS link watches. A connection to a link's TARGET has
//!   no owner here to close it by, but it dies with the call or the download using it.
//! - **Nothing dials again.** `switched_off` is one-way, and it also sets `unmounted`,
//!   which every reconnect, pool, and lease already asks. ❌ `rejoin_as_superseded` never
//!   undoes this one.
//!
//! The app reaches every session it opened through [`OffSwitch`], the ones a newer
//! instance replaced included.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::Ordering;

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::host::runtime::run_on;
use cmdr_fs::volume::{OffSwitch, SwitchesOff, VolumeError};

use super::{SmbVolume, SmbVolumeInner};

impl SmbVolumeInner {
    /// Whether a person switched this share's direct connection off.
    pub(super) fn is_switched_off(&self) -> bool {
        self.switched_off.is_cancelled()
    }

    /// What everything on a switched-off share answers.
    pub(super) fn switched_off_error(&self) -> VolumeError {
        VolumeError::DirectConnectionOff(self.share_name.clone())
    }

    /// `error`, or the switch as the reason when that's what cut the call off: a loss
    /// met after the switch flipped is the switch's own doing.
    pub(super) fn named_if_switched_off(&self, error: VolumeError) -> VolumeError {
        if self.is_switched_off() && error.transport_fault().is_some() {
            return self.switched_off_error();
        }
        error
    }

    /// Runs `call`, and drops it the moment the connection is switched off.
    ///
    /// ❗ On the host's runtime: a call may dial (a reconnect, a pool, a DFS link's
    /// target), and smb2 starts a connection's loop with a bare `tokio::spawn`.
    pub(super) async fn unless_switched_off<T>(
        &self,
        call: impl Future<Output = Result<T, VolumeError>>,
    ) -> Result<T, VolumeError> {
        tokio::select! {
            biased;
            () = self.switched_off.cancelled() => Err(self.switched_off_error()),
            answer = run_on(self.host.runtime(), call) => answer.map_err(|error| self.named_if_switched_off(error)),
        }
    }

    async fn close_for_good(&self) {
        // ❗ In this order, and with no await before the last connection reachable
        // without a lock is dead: the reason first, so whatever fails from here on is
        // named; then the flags every dial asks; then the connections.
        self.switched_off.cancel();
        self.unmounted.store(true, Ordering::Relaxed);
        self.state.shut_down();
        self.stop_watcher();
        self.link_watches.stop_all();
        for live in [&self.live_connection, &self.transfer.live] {
            live.with_connection(smb2::client::Connection::mark_dead);
        }
        self.transfer.close();

        // The locks below are held for moments only: the switch just dropped every call
        // that could hold one across a round trip.
        if let Some(session) = self.session.lock().await.take() {
            session.client.connection().mark_dead();
        }
        self.live_connection.replace(None);
        let scan_pool = self.scan_pool.write().await.take();
        if let Some(pool) = scan_pool {
            pool.hang_up().await;
        }
        let tag_pool = self.tag_pool.write().await.take();
        if let Some(pool) = tag_pool {
            pool.hang_up().await;
        }
        log::info!(
            "SmbVolume share={:?}: direct connection switched off; its sessions are closed",
            LogPrivate::volume(&self.share_name)
        );
    }
}

impl SwitchesOff for SmbVolumeInner {
    fn switch_off<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(self.close_for_good())
    }
}

impl SmbVolume {
    /// [`SmbVolumeInner::unless_switched_off`], boxed the way the `Volume` methods
    /// return it.
    pub(super) fn guarded<'a, T: 'a>(
        &'a self,
        call: impl Future<Output = Result<T, VolumeError>> + Send + 'a,
    ) -> Pin<Box<dyn Future<Output = Result<T, VolumeError>> + Send + 'a>> {
        // `call` in a box of its own, so the guard's frame holds a pointer to it, not a copy.
        Box::pin(self.inner.unless_switched_off(Box::pin(call)))
    }

    /// `Volume::off_switch`. Share-scoped, so an instance the registry re-rooted goes
    /// with the one it came from.
    pub(super) fn off_switch_impl(&self) -> OffSwitch {
        OffSwitch::new(self.inner.me.clone())
    }
}

#[cfg(test)]
#[path = "switched_off_test.rs"]
mod switched_off_test;
