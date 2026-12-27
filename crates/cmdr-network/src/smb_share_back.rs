//! Opening a share again after macOS dropped its mount, while an operation waits for it.
//!
//! The wait itself is the write engine's (`cmdr_operations`' `transfer/volume_outage.rs`), which
//! asks here on each tick once nothing serves its share any more ([`reopen`]). `crates/cmdr-network/DETAILS.md`
//! § "Opening a dropped share again" has the why of each rule:
//!
//! - **Only a share that went by itself.** [`note_left`] files one only when nobody asked the OS
//!   to unmount it AND its connection was lost by then, or had only just come back. Anything else
//!   ("ejected", "can't tell") has no entry in `DROPPED`, and no entry means the person opens it.
//! - **Only as whoever was signed in**: the lost session's own account, and the mount's was the
//!   same. ❌ The Keychain is never read here, and nothing asks for a password.
//! - **One refused sign-in is the last.** The server is asked over smb2 first, so a password it
//!   turns down never reaches the OS's mount.
//! - **The same server, with the same things on it, at the same path.** A Samba server's GUID is
//!   only its name, so the share's top folder has to look as it did, too. A mount at another path
//!   goes away again.
//! - **What the person said stands**, said before the drop or during an attempt ([`let_go`],
//!   [`let_go_of`], `may_open`).

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use cmdr_fs::log_detail::LogDetail;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_smb::volume::{SmbConnectionParams, SmbVolume};
use cmdr_volumes::VolumeManager;
use tokio_util::sync::CancellationToken;

use crate::dial_flights::{DialFlights, Share};
use crate::from_app::FromApp;
use crate::os_mount::{self, Landed, MountError, MountResult};
use crate::os_mount_notice::FallbackNotice;
use crate::server_guid::{GuidOrigin, ServerGuid};
use crate::server_identity::{SmbServer, mount_is_from};
use crate::smb_connect_failure::RefusedAt;
use crate::smb_in_app_only::{WayIn, is_in_app_root, way_in};
use crate::smb_server_address::{
    ServerAddress, dialable_name, discover_server, is_service_name, is_single_label_name, resolve_server_address,
};
use crate::smb_top_folder::{Likeness, TopFolder};
use crate::smb_upgrade::MountToUpgrade;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_volumes::discovery::SmbMountInfo;

/// How long after its connection came back a share's mount can still go because of the outage. macOS
/// keeps a dead mount until the server answers, and drops it 30 ms to 12 s later (measured on 27.2.0,
/// Docker Samba, 2026-12-27), when Cmdr's own connection is often back already.
const DROPS_LATE_WITHIN: Duration = Duration::from_secs(60);
/// How long the server gets to say who it is, per step. A tick that finds nobody costs this.
const PROBE_LIMIT: Duration = Duration::from_secs(3);
/// How long the sign-in check gets, per step.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(10);
/// How long discovery gets to find a server the mount names by its Bonjour name.
const DISCOVERY_LIMIT: Duration = Duration::from_millis(1500);

/// A share's system mount, as the OS records it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SystemMount {
    /// The mount path, as the volume's root spells it.
    path: String,
    info: SmbMountInfo,
}

/// What told the share apart while it was there.
#[derive(Clone, Default)]
struct Marks {
    server: Option<ServerGuid>,
    /// `None` until the session has listed it ([`learn_top_folder`]).
    top: Option<TopFolder>,
}

/// A share that left by itself.
#[derive(Clone)]
struct DroppedShare {
    mount: SystemMount,
    marks: Marks,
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
/// once it's gone, so this is read while it's there. Whoever lets a share go takes it out here
/// too, so a drop that comes later files nothing.
static MOUNTED: LazyLock<Mutex<HashMap<VolumeId, (SystemMount, Marks)>>> = LazyLock::new(Mutex::default);

/// The shares that left by themselves and may be opened again. Whatever makes one the person's
/// again takes it out.
static DROPPED: LazyLock<Mutex<HashMap<VolumeId, DroppedShare>>> = LazyLock::new(Mutex::default);

/// One attempt per share, however many files of however many operations wait for it. Called off
/// when the last of them stops waiting.
static ATTEMPTS: LazyLock<DialFlights<ShareReopening>> = LazyLock::new(DialFlights::new);
static NEXT_WAITER: AtomicU64 = AtomicU64::new(0);

/// One sign-in at a time per server and port: the shares of one server drop together, and only
/// the first of them may find out that the password isn't good any more.
type Turn = Arc<tokio::sync::Mutex<()>>;
static SIGN_INS: LazyLock<Mutex<HashMap<(String, u16), Turn>>> = LazyLock::new(Mutex::default);

/// A direct session to `volume_id` is about to serve the system mount at `root`: keeps how the OS
/// mounted it. Reads the mount table only, ❌ never the mount.
pub(crate) fn note_mount(volume_id: &VolumeId, root: &str) {
    if !os_mount::TELLS_WHO_UNMOUNTED || is_in_app_root(root) {
        return;
    }
    if let Some(info) = cmdr_volumes::discovery::smb_mount_info_at(root) {
        file_mount(volume_id, root, info);
    }
}

fn file_mount(volume_id: &VolumeId, root: &str, info: SmbMountInfo) {
    let mount = SystemMount {
        path: root.to_string(),
        info,
    };
    let marks = Marks {
        server: crate::smb_server_guid::live_share(volume_id).map(|live| live.server_guid),
        top: None,
    };
    MOUNTED.lock_ignore_poison().insert(volume_id.clone(), (mount, marks));
}

/// Has the session that serves `volume_id` list the share's top folder once, for telling the share
/// from another one after a drop. Nothing to do for a share `note_mount` didn't keep.
pub(crate) async fn learn_top_folder(volumes: &VolumeManager, volume_id: VolumeId) {
    if !MOUNTED.lock_ignore_poison().contains_key(&volume_id) {
        return;
    }
    let Some(volume) = volumes.get(&volume_id) else {
        return;
    };
    let Some(share) = volume.as_any().downcast_ref::<SmbVolume>() else {
        return;
    };
    let look = TopFolder::of(share).await;
    if let Some((_, marks)) = MOUNTED.lock_ignore_poison().get_mut(&volume_id)
        // ❗ A look the drop cut off, before or after the listing, never replaces a whole one:
        // the share could never prove to be itself again. The next mount starts with none.
        && (marks.top.is_none() || look.as_ref().is_some_and(TopFolder::is_whole))
    {
        marks.top = look;
    }
}

/// The last mount of `volume_id`, at `path`, went away. `asked` is whether somebody asked for it.
///
/// ❗ Before `on_unmount`, which leaves every session reading as lost. A connection that was
/// up all along says the server was fine, so what took the mount was no drop, and nobody can say
/// what it was (a raw `umount` reaches no one). One that only just came back says nothing of the kind
/// ([`DROPS_LATE_WITHIN`]).
pub fn note_left(volume_id: &VolumeId, volume: &dyn Volume, path: &str, asked: bool) {
    if asked {
        // Whatever served it: a dropped share opened by hand may have no direct session.
        let_go_of(volume_id.as_str());
    }
    let Some(share) = volume.as_any().downcast_ref::<SmbVolume>() else {
        // The system mount alone: nobody can say whether its connection was lost.
        forget_drop(volume_id);
        return;
    };
    // Off the socket, ❌ not the volume's state: macOS can drop the mount within milliseconds of
    // the server hanging up, before any call has failed and moved the state.
    let lost = share.lost_sign_in(DROPS_LATE_WITHIN);
    log::info!(
        target: "volume",
        "{volume_id} unmounted (asked for: {asked}, connection lost or only just back: {})",
        lost.is_some(),
    );
    let known = MOUNTED
        .lock_ignore_poison()
        .get(volume_id)
        .filter(|(mount, _)| mount.path == path)
        .cloned();
    let mut dropped = DROPPED.lock_ignore_poison();
    match known.zip(lost) {
        Some(((mount, marks), account)) => {
            let share = DroppedShare { mount, marks, account };
            dropped.insert(volume_id.clone(), share)
        }
        None => dropped.remove(volume_id),
    };
}

/// The person disconnected `servers`, or had Cmdr forget them or their passwords: their shares stay
/// away, the ones that are still there included.
pub fn let_go(servers: &[SmbServer]) {
    let hosts = crate::fresh_discovered_hosts();
    let theirs = |mount: &SystemMount| mount_is_from(&mount.info, servers, &hosts);
    MOUNTED.lock_ignore_poison().retain(|_, (mount, _)| !theirs(mount));
    DROPPED.lock_ignore_poison().retain(|_, share| !theirs(&share.mount));
}

/// [`let_go`] for one share, by its volume id or its mount path.
pub fn let_go_of(share: &str) {
    MOUNTED
        .lock_ignore_poison()
        .retain(|id, (mount, _)| id.as_str() != share && mount.path != share);
    DROPPED
        .lock_ignore_poison()
        .retain(|id, dropped| id.as_str() != share && dropped.mount.path != share);
}

/// The drop is the person's to undo. A mount somebody made meanwhile keeps its own entry.
fn forget_drop(volume_id: &VolumeId) {
    DROPPED.lock_ignore_poison().remove(volume_id);
}

/// A server that turned `account` down gets it for none of its dropped shares any more.
fn forget_drops_signed_in_as(account: &SmbConnectionParams) {
    DROPPED.lock_ignore_poison().retain(|_, share| {
        !(share.account.server == account.server
            && share.account.port == account.port
            && share.account.username == account.username)
    });
}

fn dropped(volume_id: &VolumeId) -> Option<DroppedShare> {
    DROPPED.lock_ignore_poison().get(volume_id).cloned()
}

/// Whether nothing made `mount` the person's again, and nothing it needs was switched off.
fn is_still_wanted(volume_id: &VolumeId, mount: &SystemMount, account: &SmbConnectionParams) -> bool {
    dropped(volume_id).is_some_and(|share| share.mount == *mount) && may_open(mount, account)
}

/// Opens the share `volume` served, if it's one Cmdr may open and its server is back, and answers
/// whether that's up to the person. Dropping the answer calls the attempt off once nobody else
/// waits on it.
pub async fn reopen(app: &FromApp, volume: &Arc<dyn Volume>) -> bool {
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
        .dial(app.host.runtime(), &place, &waiter, Share::Plain, move |call_off| {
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
    let Some(share) = dropped(&volume_id) else {
        return ShareReopening::UpToPerson;
    };
    if !may_open(&share.mount, &share.account) {
        return ShareReopening::UpToPerson;
    }
    // The browse is held to the end, so every step reads a Bonjour name off fresh evidence.
    let (_browse, answered) = tokio::select! {
        biased;
        () = call_off.cancelled() => return ShareReopening::StillOut,
        answered = async {
            let server = share.mount.info.server.as_str();
            let browse = match is_service_name(server) || is_single_label_name(server) {
                true => Some(discover_server(server, DISCOVERY_LIMIT).await),
                false => None,
            };
            (browse, ask_the_server(&volume_id, &share).await)
        } => answered,
    };
    match answered {
        ServerAnswer::NotThere => return ShareReopening::StillOut,
        // ❗ Asked again on the next tick: a NAS serves an empty folder until its disks are up.
        ServerAnswer::NotProvenTheSame => return ShareReopening::UpToPerson,
        ServerAnswer::TurnedDown | ServerAnswer::LetGo => return ShareReopening::UpToPerson,
        ServerAnswer::LetsIn => {}
    }
    // The server took a while: the person may have ejected or switched off meanwhile.
    if !is_still_wanted(&volume_id, &share.mount, &share.account) {
        return ShareReopening::UpToPerson;
    }
    // ❗ Looked at again on the next tick: the old mount's folder can outlast it for a moment.
    if !is_free_or_the_share(&share.mount).await {
        log::info!(target: "volume", "Something else is at {volume_id}'s mount path, so Cmdr doesn't mount it beside that");
        return ShareReopening::UpToPerson;
    }
    if call_off.is_cancelled() {
        return ShareReopening::StillOut;
    }
    let answer = mount_and_serve(MountOrder {
        volume_id: volume_id.clone(),
        mount: share.mount,
        account: share.account,
        call_off,
    })
    .await;
    if answer == ShareReopening::UpToPerson {
        // Whatever stopped it stands until the person does something about it.
        forget_drop(&volume_id);
    }
    answer
}

/// Whether everything the person set, and the mount itself, leaves room for opening `mount` as
/// `account`. No I/O beyond the mount table.
fn may_open(mount: &SystemMount, account: &SmbConnectionParams) -> bool {
    let info = &mount.info;
    let servers = [info.server.as_str(), account.server.as_str()];
    crate::is_network_enabled()
        // The wait is for the direct session, so without one there's nothing to open it for.
        && crate::smb_direct_off::switched_off(&servers, &info.share).is_none()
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
    /// Somebody else answers at that address, or the share has other things on it, or nobody can
    /// tell.
    NotProvenTheSame,
    /// It turned the account down. ❗ The last time it's asked, for any of its shares.
    TurnedDown,
    /// The person took the share back while it was being asked.
    LetGo,
    LetsIn,
}

/// Asks who answers first, and signs in only at the server the session was on.
///
/// ❗ At both addresses, when the mount and the session don't name the server the same way: the OS
/// mounts by its own name for it, and the names of one server can part after a restart.
async fn ask_the_server(volume_id: &VolumeId, share: &DroppedShare) -> ServerAnswer {
    let ServerAddress::Connectable(mounted_from) = resolve_server_address(&share.mount.info.server) else {
        return ServerAnswer::NotThere;
    };
    let mut asked = vec![share.account.clone()];
    if !mounted_from.eq_ignore_ascii_case(&share.account.server) {
        let Ok(server) = dialable_name(&mounted_from).await else {
            return ServerAnswer::NotThere;
        };
        if !server.eq_ignore_ascii_case(&share.account.server) {
            let mut by_mount = share.account.clone();
            by_mount.server = server;
            asked.push(by_mount);
        }
    }
    for account in &asked {
        match ask_at(volume_id, share, account).await {
            ServerAnswer::LetsIn => {}
            answer => return answer,
        }
    }
    ServerAnswer::LetsIn
}

async fn ask_at(volume_id: &VolumeId, share: &DroppedShare, account: &SmbConnectionParams) -> ServerAnswer {
    let Ok(guid) = cmdr_smb::connection::probe_server_guid(&account.server, account.port, PROBE_LIMIT).await else {
        return ServerAnswer::NotThere;
    };
    let Some(server) = ServerGuid::from_negotiated(guid).filter(|guid| share.marks.server.as_ref() == Some(guid))
    else {
        log::info!(target: "volume", "What answers at {volume_id}'s address isn't provably the same server, so Cmdr doesn't sign in");
        return ServerAnswer::NotProvenTheSame;
    };
    let turn = {
        let mut turns = SIGN_INS.lock_ignore_poison();
        Arc::clone(turns.entry((account.server.to_lowercase(), account.port)).or_default())
    };
    let _turn = turn.lock().await;
    // ❗ Under the turn: another share of this server may have been refused in it.
    if !is_still_wanted(volume_id, &share.mount, &share.account) {
        return ServerAnswer::LetGo;
    }
    let now = match cmdr_smb::try_open_share(account, SIGN_IN_LIMIT).await {
        Ok(rows) => TopFolder::of_rows(rows),
        Err(error) if turned_down(&error) => {
            log::info!(target: "volume", "The server turned down the sign-in {volume_id} had, so Cmdr doesn't try it again");
            forget_drop(volume_id);
            forget_drops_signed_in_as(&share.account);
            return ServerAnswer::TurnedDown;
        }
        Err(error) => {
            log::debug!(target: "volume", "{volume_id}'s server is back but not its share: {:?}", error.kind());
            return ServerAnswer::NotThere;
        }
    };
    if !is_the_same_share(server.origin(), share.marks.top.as_ref(), &now) {
        log::info!(target: "volume", "What {volume_id} has on it now isn't provably what it had, so Cmdr doesn't mount it");
        return ServerAnswer::NotProvenTheSame;
    }
    ServerAnswer::LetsIn
}

/// Whether the share has on it what it had. An operation carries on into it, and a move deletes
/// originals on its word. Where the folder proves nothing either way, a GUID the server minted
/// does; ❌ never one that's only its name.
pub(super) fn is_the_same_share(server: GuidOrigin, was: Option<&TopFolder>, now: &TopFolder) -> bool {
    match was.map_or(Likeness::Unproven, |was| was.compare(now)) {
        Likeness::Same => true,
        Likeness::Unproven => server == GuidOrigin::Minted,
        Likeness::Different => false,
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
    let is_guest = account.username.eq_ignore_ascii_case(GUEST);
    let username = (!is_guest).then(|| account.username.clone());
    let password = (!is_guest).then(|| account.password.clone());

    // Over once this stops waiting, for whichever reason: a mount that lands later isn't wanted.
    let waited_for = call_off.child_token();
    let _over = waited_for.clone().drop_guard();
    let keep = {
        let (volume_id, mount, account) = (volume_id.clone(), mount.clone(), account.clone());
        let waited_for = waited_for.clone();
        move |landed: &MountResult| {
            !waited_for.is_cancelled()
                && is_back(&volume_id, &mount, landed)
                && is_still_wanted(&volume_id, &mount, &account)
        }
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
    let marks = [
        LogPrivate::host(&mount.info.server),
        LogPrivate::volume(&mount.info.share),
    ];
    match landed {
        Ok(Landed::Kept(_)) => {}
        Ok(Landed::TakenBack) if call_off.is_cancelled() => return ShareReopening::StillOut,
        Ok(Landed::TakenBack) => {
            log::info!(target: "volume", "{volume_id} came back somewhere else, or nobody wants it any more, so Cmdr doesn't keep its mount");
            return ShareReopening::UpToPerson;
        }
        // The server went again under it.
        Err(
            away @ (MountError::HostUnreachable { .. } | MountError::Timeout { .. } | MountError::Cancelled { .. }),
        ) => {
            log::info!(target: "volume", "{volume_id} didn't mount again yet: detail={:?}", LogDetail(&format!("{away:?}")).marking(&marks));
            return ShareReopening::StillOut;
        }
        Err(refusal) => {
            log::info!(target: "volume", "{volume_id} didn't mount again: detail={:?}", LogDetail(&format!("{refusal:?}")).marking(&marks));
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
    crate::smb_upgrade::register_smb_volume(app, to_upgrade, FallbackNotice::StayQuiet).await;
    if !crate::smb_upgrade::is_already_direct(app.live.registry, &volume_id) {
        // ❗ Not the person's: the share is open. The next tick finds the mount and dials again.
        log::info!(target: "volume", "{volume_id} is mounted again, and its direct connection isn't back yet");
        return ShareReopening::StillOut;
    }
    log::info!(target: "volume", "Opened {} again for the operation waiting for it", LogPrivate::dir_path(&mount.path));
    ShareReopening::Opened
}

/// Whether `landed` is the share, server, and path `mount` was. ❗ Runs on the mount's own thread,
/// before anyone hears of it.
fn is_back(volume_id: &VolumeId, mount: &SystemMount, landed: &MountResult) -> bool {
    let same_share = cmdr_volumes::discovery::smb_mount_info_at(&landed.mount_path).is_some_and(|info| {
        info.subpath.is_none() && cmdr_fs::volume::smb_volume_id(&info.server, info.port, &info.share) == *volume_id
    });
    same_share && nfc(&landed.mount_path) == nfc(&mount.path)
}

/// Whether the mount path is free, or the share is back there already (somebody else opened it).
/// Anything else would send the OS to a `-1` beside it.
async fn is_free_or_the_share(mount: &SystemMount) -> bool {
    let mount = mount.clone();
    cmdr_fs::deadline::blocking_with_timeout(PROBE_LIMIT, false, move || {
        match cmdr_volumes::discovery::smb_mount_info_at(&mount.path) {
            Some(there) => there == mount.info,
            None => std::fs::symlink_metadata(cmdr_volumes::discovery::os_mount_path(&mount.path))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
        }
    })
    .await
}

#[cfg(test)]
#[path = "smb_share_back_test.rs"]
mod tests;
