//! A server's Disconnect: every mount handed in goes through the same teardown an eject runs, all
//! shares at once, and the answer names the ones that stayed. `volume_lifecycle/DETAILS.md` § "Eject".

use super::super::super::holders::HolderScan;
use super::super::super::unmount_tool::UnmountVerb;
use super::super::super::{
    EjectError, EjectOutcome, KeptShare, ServerDisconnect, eject_one_volume, in_flight, is_busy, is_still_mounted,
};
use crate::network::os_mount::smb_mounts_from_host;
use crate::network::server_identity::SmbServer;
use cmdr_fs::volume::VolumeId;

/// GVFS's shares through `gio`, CIFS mounts through `umount`, which only root may run: one that
/// refuses is named as kept. No deadline over them all, since each share's teardown has its own.
pub(crate) async fn unmount_host_shares(targets: Vec<SmbServer>) -> ServerDisconnect {
    let mounts = tokio::task::spawn_blocking(move || smb_mounts_from_host(&targets)).await;
    unmount_shares(mounts.unwrap_or_default()).await
}

/// Unmounts each of `mount_paths`, and says which went and which stayed.
///
/// Per share it's an eject: refused while Cmdr is copying to or from it, shown as ejecting, and
/// joined by a click on the same share. Mounts of ONE share go one after the other, since they're
/// one volume and a volume has one eject at a time.
async fn unmount_shares(mount_paths: Vec<String>) -> ServerDisconnect {
    let mut shares: Vec<(VolumeId, Vec<String>)> = Vec::new();
    for path in mount_paths {
        let volume_id = crate::volumes::volume_id_for_mount(&path);
        match shares.iter_mut().find(|(id, _)| *id == volume_id) {
            Some((_, paths)) => paths.push(path),
            None => shares.push((volume_id, vec![path])),
        }
    }
    let settled = futures_util::future::join_all(shares.into_iter().map(|(volume_id, paths)| async move {
        let answer = unmount_all_mounts_of(volume_id.as_str(), paths.clone()).await;
        settle(paths, answer).await
    }))
    .await;
    let mut all = ServerDisconnect::default();
    for share in settled {
        all.unmounted.extend(share.unmounted);
        all.kept.extend(share.kept);
    }
    all
}

/// Takes down every mount of one share as one eject flight, answering the first refusal after
/// trying them all.
async fn unmount_all_mounts_of(volume_id: &str, paths: Vec<String>) -> Result<EjectOutcome, EjectError> {
    let owned = volume_id.to_string();
    in_flight::join_or_start(volume_id, move || async move {
        if is_busy(&owned) {
            return Err(EjectError::Busy);
        }
        let mut answer = Ok(EjectOutcome::Unmounted);
        for path in &paths {
            let unmounted = eject_one_volume(&owned, path, UnmountVerb::Unmount).await;
            if let (Ok(_), Err(error)) = (&answer, unmounted) {
                answer = Err(error);
            }
        }
        answer
    })
    .await
}

/// Sorts one share's mounts by whether they're still there. ❗ Asked of the OS after a refusal, or
/// after a success that was another flight's: that one took a single mount of the share.
async fn settle(paths: Vec<String>, answer: Result<EjectOutcome, EjectError>) -> ServerDisconnect {
    let looked = paths.clone();
    let gone = tokio::task::spawn_blocking(move || looked.iter().map(|path| !is_still_mounted(path)).collect())
        .await
        .unwrap_or_else(|_| vec![false; paths.len()]);
    split(paths, gone, answer)
}

/// [`settle`] with the look already taken: `gone` answers for `paths` one by one.
fn split(paths: Vec<String>, gone: Vec<bool>, answer: Result<EjectOutcome, EjectError>) -> ServerDisconnect {
    let mut settled = ServerDisconnect::default();
    for (path, is_gone) in paths.into_iter().zip(gone) {
        if is_gone {
            settled.unmounted.push(path);
        } else if settled.kept.is_empty() {
            let error = answer.clone().err().unwrap_or(EjectError::UnmountRefused {
                holders: HolderScan::not_scanned(),
                detail: "another mount of the share is still there".to_string(),
            });
            settled.kept.push(KeptShare {
                name: share_name(&path),
                error,
            });
        }
    }
    settled
}

fn share_name(mount_path: &str) -> String {
    crate::volumes::smb_mount_info_at(mount_path)
        .map(|info| info.share)
        .unwrap_or_else(|| mount_path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Vec<String> {
        ["/mnt/test-share", "/mnt/test-share-2"].map(str::to_string).to_vec()
    }

    /// ❗ A disconnect that got nowhere used to answer an empty list, which the Servers list
    /// worded as "No mounted shares".
    #[test]
    fn a_share_that_stayed_is_named_with_its_reason() {
        let settled = split(paths(), vec![false, false], Err(EjectError::Busy));
        assert!(settled.unmounted.is_empty());
        assert_eq!(settled.kept.len(), 1, "two mounts of one share are one share");
        assert!(matches!(settled.kept[0].error, EjectError::Busy));
    }

    #[test]
    fn a_share_that_went_after_all_is_unmounted_whatever_the_tool_said() {
        let settled = split(paths(), vec![true, true], Err(EjectError::TimedOut));
        assert_eq!(settled.unmounted, paths());
        assert!(settled.kept.is_empty());
    }

    /// It joined the eject of one mount, which took that one and answered "done".
    #[test]
    fn a_mount_nobody_took_down_is_never_called_unmounted() {
        let settled = split(paths(), vec![true, false], Ok(EjectOutcome::Unmounted));
        assert_eq!(settled.unmounted, ["/mnt/test-share"]);
        assert_eq!(settled.kept.len(), 1);
    }
}
