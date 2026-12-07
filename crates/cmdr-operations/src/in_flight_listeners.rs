//! How the ledger hears about volumes: the registry's arrival announcement,
//! and a pane listing a folder, which settles the originals and edits waiting in it.
//!
//! **Decision: a listing settles a waiting aside or landing, and nothing else.**
//! A listing is a read, and a read that writes is a surprise, so this trigger
//! is held to the narrowest write there is. An ASIDE holds bytes that were
//! already the user's, hidden from the pane under a `.cmdr-temp-*` name, and a
//! LANDING the complete new bytes on their way to their name, so the folder the
//! user just opened is missing a file they expect to see. When a swap or an
//! overwrite couldn't put one back (a refused put-back, a dropped landing) on a
//! share that never left, no arrival comes, and before this it stayed hidden
//! until the next launch (#591). Now the listing of its folder settles it under
//! the sweep's own rules, the ones an arrival applies unprompted: to its own
//! EMPTY name with a no-clobber rename, or kept beside a taken one under a
//! ` (recovered)` name, a swap's landing before its aside (the set's order).
//! Temps and staging folders wait for the arrival or the launch, as before. A server that refuses is asked once per
//! record per session (`Store::tried_on_listing`), ❌ never on every refresh; the
//! drive's next arrival and the next launch still try again.
//!
//! Cheap when nothing waits, which is every listing but the rare one after a
//! failed swap: one lock and an emptiness check, and the listener only exists
//! once the ledger has held something for a volume. The settling runs in the
//! background ([`sweep::settle_in_background`]), so a listing never waits on the
//! share.

use std::sync::Arc;

use super::{Ledger, Record, Store, sweep};
use crate::host::EngineHost;
use cmdr_fs::app_path::AppPath;

/// The listener [`Ledger::ensure_arrival_listener`] installs on
/// `OperationVolumes::on_folder_listed`.
fn on_folder_listed(ledger: &Ledger, host: &Arc<EngineHost>, volume_id: &str, folder: &AppPath) {
    if ledger.store().pending.is_empty() {
        return;
    }
    let Some(volume) = host.volumes().get(volume_id) else {
        return;
    };
    let claimed = ledger.claim_listed(volume_id, volume.root(), folder);
    sweep::settle_in_background(ledger, host, volume_id, claimed);
}

impl Ledger {
    /// Asks the registry to tell this ledger when a volume arrives, and when
    /// a pane lists a folder (this module), once.
    ///
    /// Installed lazily, so an app whose ledger stays clean (the overwhelming
    /// case) carries no listener at all. The listener is `host`'s registry's,
    /// and the sweep it starts runs on `host`. It holds both weakly: a ledger
    /// or an engine that's gone stops answering rather than living on in the
    /// registry.
    pub(super) fn ensure_arrival_listener(&self, host: &Arc<EngineHost>) {
        self.0.arrival_listener.call_once(|| {
            let ledger = Arc::downgrade(&self.0);
            let weak_host = Arc::downgrade(host);
            host.volumes().on_volume_arrival(Box::new(move |volume_id: &str| {
                if let (Some(inner), Some(host)) = (ledger.upgrade(), weak_host.upgrade()) {
                    sweep::on_volume_arrival(&Ledger(inner), &host, volume_id);
                }
            }));
            let (ledger, weak_host) = (Arc::downgrade(&self.0), Arc::downgrade(host));
            host.volumes().on_folder_listed(Box::new(move |volume_id, folder| {
                if let (Some(inner), Some(host)) = (ledger.upgrade(), weak_host.upgrade()) {
                    on_folder_listed(&Ledger(inner), &host, volume_id, folder);
                }
            }));
        });
    }

    /// Takes the pending asides and landings on `volume_id` that sit directly in `folder`
    /// and that no listing has tried yet this session, in one lock, as
    /// `claim_pending` takes an arrival's. `root` is the volume's own, which a
    /// mount-homed record is stated relative to.
    fn claim_listed(&self, volume_id: &str, root: &AppPath, folder: &AppPath) -> Vec<Record> {
        let mut store = self.store();
        let Store {
            pending,
            tried_on_listing,
            ..
        } = &mut *store;
        let in_the_folder = |record: &Record| {
            matches!(record, Record::Tracked(item) if item.kind.holds_bytes_the_user_misses())
                && !tried_on_listing.contains(record)
                && record.sits_in(volume_id, root, folder)
        };
        let claimed: Vec<Record> = pending.extract_if(.., in_the_folder).collect();
        tried_on_listing.extend(claimed.iter().cloned());
        claimed
    }
}
