//! Opening a share again after macOS dropped its mount, while an operation waits for it.
//!
//! The wait itself is the write engine's (`cmdr_operations`' `transfer/volume_outage.rs`), which
//! asks here on each tick once nothing serves its share any more ([`reopen`]). `network/DETAILS.md`
//! § "Opening a dropped share again" has the why of each rule:
//!
//! - **Only a share that went by itself.** [`note_left`] files one only when nobody asked the OS
//!   to unmount it AND its connection was lost by then. Anything else ("ejected", "can't tell") has
//!   no entry in [`DROPPED`], and no entry means the person opens it.
//! - **Only as whoever was signed in**: the lost session's own account, and the mount's was the
//!   same. ❌ The Keychain is never read here, and nothing asks for a password.
//! - **One refused sign-in is the last.** The server is asked over smb2 first, so a password it
//!   turns down never reaches the OS's mount.
//! - **The same share, server, and path**, or the mount goes away again.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_smb::volume::{SmbConnectionParams, SmbVolume};
use tokio_util::sync::CancellationToken;

use crate::ignore_poison::IgnorePoison;
use crate::network::dial_flights::{DialFlights, Share};
use crate::network::from_app::FromApp;
use crate::network::os_mount::{self, Landed, MountError, MountResult};
use crate::network::os_mount_notice::FallbackNotice;
use crate::network::server_guid::ServerGuid;
use crate::network::server_identity::{SmbServer, mount_is_from};
use crate::network::smb_connect_failure::RefusedAt;
use crate::network::smb_in_app_only::{WayIn, is_in_app_root, way_in};
use crate::network::smb_upgrade::MountToUpgrade;
use crate::volumes::SmbMountInfo;

/// How long the server gets to say who it is, per step. A tick that finds nobody costs this.
const PROBE_LIMIT: Duration = Duration::from_secs(3);
/// How long the sign-in check gets, per step.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(10);

/// A share's system mount, as the OS records it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SystemMount {
    /// The mount path, as the volume's root spells it.
    path: String,
    info: SmbMountInfo,
}

/// A share that left by itself.
#[derive(Clone)]
struct DroppedShare {
    mount: SystemMount,
    /// Who the lost connection was signed in as.
    account: SmbConnectionParams,
}

/// What an attempt came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShareReopening {
    /// Not back yet, or no share at all: ask again later.
    StillOut,
    /// It's mounted where it was, and served again.
    Opened,
    /// Cmdr doesn't open this one, so the person has to.
    UpToPerson,
}

/// The mount beside each direct session, by volume id. The OS forgets how a share was mounted
/// once it's gone, so this is read while it's there.
static MOUNTED: LazyLock<Mutex<HashMap<VolumeId, SystemMount>>> = LazyLock::new(Mutex::default);

/// The shares that left by themselves and may be opened again. Whatever makes one the person's
/// again takes it out.
static DROPPED: LazyLock<Mutex<HashMap<VolumeId, DroppedShare>>> = LazyLock::new(Mutex::default);

/// One attempt per share, however many files of however many operations wait for it. Called off
/// when the last of them stops waiting.
static ATTEMPTS: LazyLock<DialFlights<ShareReopening>> = LazyLock::new(DialFlights::new);
static NEXT_WAITER: AtomicU64 = AtomicU64::new(0);

/// A direct session to `volume_id` is about to serve the system mount at `root`: keeps how the OS
/// mounted it. Reads the mount table only, ❌ never the mount.
pub(crate) fn note_mount(volume_id: &VolumeId, root: &str) {
    if is_in_app_root(root) {
        return;
    }
    if let Some(info) = crate::volumes::smb_mount_info_at(root) {
        file_mount(volume_id, root, info);
    }
}

fn file_mount(volume_id: &VolumeId, root: &str, info: SmbMountInfo) {
    let mount = SystemMount {
        path: root.to_string(),
        info,
    };
    MOUNTED.lock_ignore_poison().insert(volume_id.clone(), mount);
}

/// The last mount of `volume_id`, at `path`, went away. `asked` is whether somebody asked for it.
///
/// ❗ Before `on_unmount`, which leaves every session reading as lost. A connection that was
/// still up says the server was fine, so what took the mount was no drop, and nobody can say what
/// it was (a raw `umount` reaches no one).
#[allow(
    dead_code,
    reason = "Linux never learns who asked for an unmount, so its watcher files nothing"
)]
pub(crate) fn note_left(volume_id: &VolumeId, volume: &dyn Volume, path: &str, asked: bool) {
    let Some(share) = volume.as_any().downcast_ref::<SmbVolume>() else {
        return;
    };
    // Off the socket, ❌ not the volume's state: macOS can drop the mount within milliseconds of
    // the server hanging up, before any call has failed and moved the state.
    let lost = share.lost_sign_in();
    log::info!(
        target: "volume",
        "{volume_id} unmounted (asked for: {asked}, connection lost: {})",
        lost.is_some(),
    );
    let mount = MOUNTED
        .lock_ignore_poison()
        .get(volume_id)
        .filter(|mount| !asked && mount.path == path)
        .cloned();
    let mut dropped = DROPPED.lock_ignore_poison();
    match mount.zip(lost) {
        Some((mount, account)) => dropped.insert(volume_id.clone(), DroppedShare { mount, account }),
        None => dropped.remove(volume_id),
    };
}

/// The person disconnected `servers`, or had Cmdr forget their passwords: their shares stay away.
pub(crate) fn let_go(servers: &[SmbServer]) {
    let hosts = crate::network::fresh_discovered_hosts();
    DROPPED
        .lock_ignore_poison()
        .retain(|_, share| !mount_is_from(&share.mount.info, servers, &hosts));
}

/// The person had Cmdr forget the saved share `volume_id`.
pub(crate) fn let_go_of(volume_id: &str) {
    DROPPED.lock_ignore_poison().retain(|id, _| id.as_str() != volume_id);
}

fn dropped(volume_id: &VolumeId) -> Option<DroppedShare> {
    DROPPED.lock_ignore_poison().get(volume_id).cloned()
}

/// Whether nothing made `mount` the person's again.
fn is_still_dropped(volume_id: &VolumeId, mount: &SystemMount) -> bool {
    dropped(volume_id).is_some_and(|share| share.mount == *mount)
}

/// Opens the share `volume` served, if it's one Cmdr may open and its server is back, and answers
/// whether that's up to the person. Dropping the answer calls the attempt off once nobody else
/// waits on it.
pub(crate) async fn reopen(app: &FromApp, volume: &Arc<dyn Volume>) -> bool {
    let Some(share) = volume.as_any().downcast_ref::<SmbVolume>() else {
        return false;
    };
    // Where nobody tells a person's unmount from a drop, nothing is ever a drop.
    if !os_mount::TELLS_WHO_UNMOUNTED {
        return true;
    }
    let volume_id = share.volume_id().clone();
    let waiter = format!("share-back-{}", NEXT_WAITER.fetch_add(1, Ordering::Relaxed));
    let place = volume_id.to_string();
    let app = app.clone();
    let answer = ATTEMPTS
        .dial(&place, &waiter, Share::Plain, move |call_off| {
            open(volume_id, call_off, |order| async move {
                mount_and_serve(&app, order).await
            })
        })
        .await;
    answer == Some(ShareReopening::UpToPerson)
}

/// What the OS half of an attempt gets.
struct MountOrder {
    volume_id: VolumeId,
    mount: SystemMount,
    account: SmbConnectionParams,
    call_off: CancellationToken,
}

/// The attempt, with the OS half handed in so its rules run without a real mount.
async fn open<F, Fut>(volume_id: VolumeId, call_off: CancellationToken, mount_and_serve: F) -> ShareReopening
where
    F: FnOnce(MountOrder) -> Fut,
    Fut: Future<Output = ShareReopening>,
{
    let Some(DroppedShare { mount, account }) = dropped(&volume_id) else {
        return ShareReopening::UpToPerson;
    };
    if !may_open(&mount, &account) {
        return ShareReopening::UpToPerson;
    }
    let answered = tokio::select! {
        biased;
        () = call_off.cancelled() => return ShareReopening::StillOut,
        answered = ask_the_server(&volume_id, &account) => answered,
    };
    match answered {
        ServerAnswer::NotThere => return ShareReopening::StillOut,
        ServerAnswer::AnotherServer => return ShareReopening::UpToPerson,
        ServerAnswer::TurnedDown => {
            log::info!(target: "volume", "The server turned down the sign-in {volume_id} had, so Cmdr doesn't try it again");
            let_go_of(volume_id.as_str());
            return ShareReopening::UpToPerson;
        }
        ServerAnswer::LetsIn => {}
    }
    // The server took a while: the person may have ejected or switched off meanwhile.
    if !is_still_dropped(&volume_id, &mount) || !may_open(&mount, &account) {
        return ShareReopening::UpToPerson;
    }
    if call_off.is_cancelled() {
        return ShareReopening::StillOut;
    }
    let answer = mount_and_serve(MountOrder {
        volume_id: volume_id.clone(),
        mount,
        account,
        call_off,
    })
    .await;
    if answer == ShareReopening::UpToPerson {
        // Whatever stopped it stands until the person does something about it.
        let_go_of(volume_id.as_str());
    }
    answer
}

/// Whether everything the person set, and the mount itself, leaves room for opening `mount` as
/// `account`. No I/O beyond the mount table.
fn may_open(mount: &SystemMount, account: &SmbConnectionParams) -> bool {
    let info = &mount.info;
    let servers = [info.server.as_str(), account.server.as_str()];
    crate::network::is_network_enabled()
        // The wait is for the direct session, so without one there's nothing to open it for.
        && crate::network::smb_direct_off::switched_off(&servers, &info.share).is_none()
        // "Keep SMB shares inside Cmdr only" promises no system mount.
        && way_in(&servers, &info.share, info.port) == WayIn::SystemMount
        && same_account(info.username.as_deref(), &account.username)
        && os_would_mount_there(mount)
}

/// Whether the mount and the session were signed in as one account. Another one would give every
/// other app different rights on the share than it had.
fn same_account(mounted_as: Option<&str>, session: &str) -> bool {
    let mounted_as = mounted_as.filter(|name| !name.is_empty()).unwrap_or(GUEST);
    mounted_as.eq_ignore_ascii_case(session)
}

const GUEST: &str = "guest";

/// Whether the OS picks this path by itself: `/Volumes/<share>`, or a `-1` beside one that's
/// taken, for a mount of the whole share. ❗ Only a filter that saves pointless mounts: the path
/// it really picked is checked once it's there.
fn os_would_mount_there(mount: &SystemMount) -> bool {
    let share = nfc(&mount.info.share).to_lowercase();
    mount.info.subpath.is_none()
        && nfc(&mount.path)
            .to_lowercase()
            .strip_prefix("/volumes/")
            .and_then(|name| name.strip_prefix(share.as_str()))
            .is_some_and(|rest| {
                rest.is_empty()
                    || rest
                        .strip_prefix('-')
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()))
            })
}

fn nfc(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.nfc().collect()
}

/// What the server said, before anything is mounted.
#[derive(Debug, PartialEq, Eq)]
enum ServerAnswer {
    /// Nobody there yet, or it isn't serving the share yet.
    NotThere,
    /// Somebody else answers at that address, or nobody can tell. No password went out.
    AnotherServer,
    /// It turned the account down. ❗ The last time it's asked.
    TurnedDown,
    LetsIn,
}

/// Asks who answers first, and signs in only at the server the session was on.
async fn ask_the_server(volume_id: &VolumeId, account: &SmbConnectionParams) -> ServerAnswer {
    let was_on = crate::network::smb_server_guid::live_share(volume_id.as_str()).map(|live| live.server_guid);
    let Ok(guid) = cmdr_smb::connection::probe_server_guid(&account.server, account.port, PROBE_LIMIT).await else {
        return ServerAnswer::NotThere;
    };
    if was_on.is_none() || ServerGuid::from_negotiated(guid) != was_on {
        log::info!(target: "volume", "What answers at {volume_id}'s address isn't provably the same server, so Cmdr doesn't sign in");
        return ServerAnswer::AnotherServer;
    }
    match cmdr_smb::try_open_share(account, SIGN_IN_LIMIT).await {
        Ok(()) => ServerAnswer::LetsIn,
        Err(error) if turned_down(&error) => ServerAnswer::TurnedDown,
        Err(error) => {
            log::debug!(target: "volume", "{volume_id}'s server is back but not its share: {:?}", error.kind());
            ServerAnswer::NotThere
        }
    }
}

/// Whether the server judged the account. ❗ Any status at session setup counts, known or not (a
/// locked account, an expired password): asking again is what locks one.
fn turned_down(error: &smb2::Error) -> bool {
    RefusedAt::of(error).is_some()
        || matches!(
            error,
            smb2::Error::Protocol {
                command: smb2::types::Command::SessionSetup,
                ..
            }
        )
}

/// Mounts the share through the OS, where it was or not at all, and puts the direct session on it.
async fn mount_and_serve(app: &FromApp, order: MountOrder) -> ShareReopening {
    let MountOrder {
        volume_id,
        mount,
        account,
        call_off,
    } = order;
    if !is_free_or_the_share(&mount).await {
        log::info!(target: "volume", "Something else is at {volume_id}'s mount path, so Cmdr doesn't mount it beside that");
        return ShareReopening::UpToPerson;
    }
    let is_guest = account.username.eq_ignore_ascii_case(GUEST);
    let username = (!is_guest).then(|| account.username.clone());
    let password = (!is_guest).then(|| account.password.clone());

    // Over once this stops waiting, for whichever reason: a mount that lands later isn't wanted.
    let waited_for = call_off.child_token();
    let _over = waited_for.clone().drop_guard();
    let keep = {
        let (volume_id, mount, waited_for) = (volume_id.clone(), mount.clone(), waited_for.clone());
        move |landed: &MountResult| !waited_for.is_cancelled() && is_back(&volume_id, &mount, landed)
    };
    let landed = os_mount::mount_share_if(
        os_mount::ShareToMount {
            server: mount.info.server.clone(),
            share: mount.info.share.clone(),
            username: username.clone(),
            password: password.clone(),
            port: mount.info.port,
        },
        None,
        &call_off,
        keep,
    )
    .await;
    match landed {
        Ok(Landed::Kept(_)) => {}
        Ok(Landed::TakenBack) if call_off.is_cancelled() => return ShareReopening::StillOut,
        Ok(Landed::TakenBack) => {
            log::info!(target: "volume", "{volume_id} came back somewhere else, so Cmdr took that mount away again");
            return ShareReopening::UpToPerson;
        }
        // The server went again under it.
        Err(
            away @ (MountError::HostUnreachable { .. } | MountError::Timeout { .. } | MountError::Cancelled { .. }),
        ) => {
            log::info!(target: "volume", "{volume_id} didn't mount again yet: {away:?}");
            return ShareReopening::StillOut;
        }
        Err(refusal) => {
            log::info!(target: "volume", "{volume_id} didn't mount again: {refusal:?}");
            return ShareReopening::UpToPerson;
        }
    }

    let to_upgrade = MountToUpgrade {
        server: &mount.info.server,
        share: &mount.info.share,
        mount_path: &mount.path,
        port: mount.info.port,
        username: username.as_deref(),
        password: password.as_deref(),
    };
    crate::network::smb_upgrade::register_smb_volume(app, to_upgrade, FallbackNotice::StayQuiet).await;
    if !crate::network::smb_upgrade::is_already_direct(app.live.registry, volume_id.as_str()) {
        return ShareReopening::UpToPerson;
    }
    log::info!(target: "volume", "Opened {} again for the operation waiting for it", LogPrivate::dir_path(&mount.path));
    ShareReopening::Opened
}

/// Whether `landed` is the share, server, and path `mount` was, still wanted. ❗ Runs on the
/// mount's own thread, before anyone hears of it.
fn is_back(volume_id: &VolumeId, mount: &SystemMount, landed: &MountResult) -> bool {
    let same_share = crate::volumes::smb_mount_info_at(&landed.mount_path).is_some_and(|info| {
        info.subpath.is_none() && cmdr_fs::volume::smb_volume_id(&info.server, info.port, &info.share) == *volume_id
    });
    same_share && nfc(&landed.mount_path) == nfc(&mount.path) && is_still_dropped(volume_id, mount)
}

/// Whether the mount path is free, or the share is back there already (somebody else opened it).
/// Anything else would send the OS to a `-1` beside it.
async fn is_free_or_the_share(mount: &SystemMount) -> bool {
    let mount = mount.clone();
    cmdr_fs::deadline::blocking_with_timeout(PROBE_LIMIT, false, move || {
        match crate::volumes::smb_mount_info_at(&mount.path) {
            Some(there) => there == mount.info,
            None => std::fs::symlink_metadata(crate::volumes::os_mount_path(&mount.path))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
        }
    })
    .await
}

#[cfg(test)]
#[path = "smb_share_back_test.rs"]
mod tests;
