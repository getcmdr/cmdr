//! A virtual drag's data object (a phone, a server Cmdr reaches itself, the inside of an
//! archive): Explorer's virtual-file formats, `CFSTR_FILEDESCRIPTORW` (the flat entry list,
//! folders included) and `CFSTR_FILECONTENTS` (one `IStream` per file, read off the volume).
//! The walk, the reader, and the outcome fold are plain Rust in `../../virtual_offer/`; this is
//! the COM shell around them.
//!
//! **Where it runs**: the object lives in the multithreaded apartment, ❌ never the UI thread's.
//! It's created and marshaled on an MTA thread ([`marshaled_object`]) and reaches the UI thread
//! as a proxy, so every call Explorer makes from its process (the descriptor walk, each stream's
//! `Read`) is served on COM's MTA threads, which may block on the volume. Both objects are
//! `Agile = false` for that: an agile (free-threaded) object would be called on whichever thread
//! holds it, the UI thread included. Decision and the manual checklist:
//! `apps/desktop/src/lib/file-explorer/drag/DETAILS.md` § Windows.

mod object;
mod stream;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use windows::Win32::System::Com::Marshal::{CoMarshalInterThreadInterfaceInStream, CoReleaseMarshalData};
use windows::Win32::System::Com::StructuredStorage::CoGetInterfaceAndReleaseStream;
use windows::Win32::System::Com::{IDataObject, IStream};
use windows::core::Interface;

use super::super::virtual_offer::{OfferOutcomes, OfferPlan, Resolve, plan_offer};
use crate::system_events::SessionCompleteEvent;
use object::VirtualDataObject;

/// Finds the volume that serves a dragged path (`virtual_offer::Resolve`).
pub(super) type ResolveFn = Resolve;

/// Where a session's failure toast goes (`drag-out-session-complete`).
pub(super) type Report = Box<dyn Fn(SessionCompleteEvent) + Send + Sync>;

/// One virtual drag: its items, the plan made the first time a target asks, and how the reads
/// went. Shared by the data object and every stream it hands out, so it ends (and says how the
/// drop went) when the target has let go of all of them.
pub(super) struct Session {
    key: i64,
    items: Vec<AppPathBuf>,
    resolve: Arc<Resolve>,
    plan: Mutex<Option<Arc<OfferPlan>>>,
    outcomes: Mutex<OfferOutcomes>,
    report: Report,
}

/// Each session's toast id; -1 is the refused drag's (`drag_out.rs`).
static NEXT_KEY: AtomicI64 = AtomicI64::new(1);

impl Session {
    pub(super) fn new(items: Vec<AppPathBuf>, resolve: Arc<Resolve>, report: Report) -> Self {
        let leaves = items
            .iter()
            .map(|item| item.shown_name().map(|name| name.into_owned()).unwrap_or_default())
            .collect();
        Self {
            key: NEXT_KEY.fetch_add(1, Ordering::Relaxed),
            items,
            resolve,
            plan: Mutex::new(None),
            outcomes: Mutex::new(OfferOutcomes::new(leaves)),
            report,
        }
    }

    /// The offer, walked the first time anyone asks (blocking on the volume: MTA threads only)
    /// and kept for the session. A drop target may ask for the descriptors on every hover; the
    /// walk runs once.
    pub(super) fn plan(&self) -> Arc<OfferPlan> {
        let mut plan = self.plan.lock_ignore_poison();
        if let Some(plan) = plan.as_ref() {
            return Arc::clone(plan);
        }
        let walked = Arc::new(tauri::async_runtime::block_on(plan_offer(
            self.resolve.as_ref(),
            &self.items,
        )));
        self.outcomes.lock_ignore_poison().planned(&walked);
        *plan = Some(Arc::clone(&walked));
        walked
    }

    fn resolve(&self) -> Arc<Resolve> {
        Arc::clone(&self.resolve)
    }

    fn read_whole(&self, item: usize, entry: usize) {
        self.outcomes.lock_ignore_poison().read_whole(item, entry);
    }

    fn failed(&self, item: usize) {
        self.outcomes.lock_ignore_poison().failed(item);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Explorer shows the drop's progress and result; Cmdr adds a toast only for a failure it
        // saw (a read that failed, an item left out).
        if let Some(summary) = self.outcomes.lock_ignore_poison().summary() {
            (self.report)(SessionCompleteEvent {
                session_key: self.key,
                files_succeeded: summary.files_succeeded,
                folders_succeeded: summary.folders_succeeded,
                failures: summary.failures,
                // Only a success says what the archive still holds, and Explorer tells those itself.
                unlisted_in_archive: 0,
            });
        }
    }
}

/// The data object for `session`, marshaled out of the multithreaded apartment for the UI
/// thread to take ([`Marshaled::into_object`]).
pub(super) struct Marshaled(Option<IStream>);

// SAFETY: the stream `CoMarshalInterThreadInterfaceInStream` returns exists to carry an
// interface to another thread of the process; it's read once, by the one thread that takes it.
unsafe impl Send for Marshaled {}

impl Marshaled {
    /// The object as a proxy for this thread (the UI thread, an STA). Its calls run in the MTA.
    pub(super) fn into_object(mut self) -> windows::core::Result<IDataObject> {
        let stream = self
            .0
            .take()
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        // SAFETY: `stream` holds one marshaled `IDataObject`, unmarshaled exactly once here; the
        // call releases the marshal data and the stream.
        unsafe { CoGetInterfaceAndReleaseStream(&stream) }
    }
}

impl Drop for Marshaled {
    fn drop(&mut self) {
        // Never taken (the drag gave way before it started): free the object the marshal data
        // holds, or it would outlive the drag.
        if let Some(stream) = self.0.take() {
            // SAFETY: the stream still holds its one marshaled interface, released here once.
            let _released = unsafe { CoReleaseMarshalData(&stream) };
        }
    }
}

/// Builds `session`'s data object in the multithreaded apartment and marshals it for another
/// thread. Call it on a fresh thread.
///
/// # Errors
///
/// The `HRESULT` when the apartment can't be joined or the object can't be marshaled.
pub(super) fn marshaled_object(session: Session) -> windows::core::Result<Marshaled> {
    let marshaled = cmdr_os_shell::platform::windows::apartment::in_multithreaded_apartment(move || {
        let object: IDataObject = VirtualDataObject::new(Arc::new(session)).into();
        // SAFETY: `object` is a live interface of this apartment, and the IID is its own; the
        // stream holds a reference until it's unmarshaled or released.
        unsafe { CoMarshalInterThreadInterfaceInStream(&IDataObject::IID, &object) }
    });
    match marshaled {
        Ok(stream) => stream.map(|stream| Marshaled(Some(stream))),
        Err(hresult) => Err(windows::core::Error::from(windows::core::HRESULT(hresult))),
    }
}
