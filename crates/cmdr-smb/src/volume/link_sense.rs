//! Whether this share's server says which folders are links, and how it's asked.
//!
//! Nothing in the negotiation gives a server's age away, so it's read off two answers, each
//! measured against real Samba servers (2026-12-23, `DETAILS.md` § "Which servers name a link"):
//!
//! - A file system that says it holds reparse points (`FILE_SUPPORTS_REPARSE_POINTS`, MS-FSCC
//!   § 2.5.1) is Windows', which marks its links. Samba never sets the bit.
//! - Samba from 4.21 on refuses a `FSCTL_SET_REPARSE_POINT` for the handle's missing write
//!   access, and from 4.23 on a `FSCTL_DELETE_REPARSE_POINT` too; older ones answer about the
//!   request. ❗ Neither can change anything: the handle may only read attributes, and it's the
//!   share's own folder, which is no reparse point.
//!
//! From 4.22 on a stat names the link. 4.21's doesn't, and nothing tells those two apart, but the
//! name it resolves the path to is the target's, so [`SmbVolume::entry_kind_impl`] asks for both
//! at once on such a server: one more frame, no more waiting.
//!
//! ❗ 4.21 names a link and still acts on its target: a delete of one removes the target once
//! it's empty, a rename moves it. So a link told by its name alone is remembered, and
//! [`SmbVolume::refuse_acting_through`] keeps both off it.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::volume::{EntryKind, VolumeError};
use smb2::Tree;
use smb2::client::connection::{CompoundOp, Connection};
use smb2::msg::close::CloseRequest;
use smb2::msg::create::{CreateDisposition, CreateRequest, ImpersonationLevel, ShareAccess};
use smb2::msg::ioctl::{IoctlRequest, SMB2_0_IOCTL_IS_FSCTL};
use smb2::types::flags::FileAccessMask;
use smb2::types::status::NtStatus;
use smb2::types::{Command, CreditCharge, FileId, OplockLevel};

use super::SmbVolume;
use super::session::SessionLease;

/// `FILE_SUPPORTS_REPARSE_POINTS` in `FileSystemAttributes`.
const SUPPORTS_REPARSE_POINTS: u32 = 0x0000_0080;
/// `FSCTL_SET_REPARSE_POINT` (MS-FSCC § 2.3.81).
const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
/// `FSCTL_DELETE_REPARSE_POINT` (MS-FSCC § 2.3.5).
const FSCTL_DELETE_REPARSE_POINT: u32 = 0x0009_00AC;
/// `FILE_OPEN_REPARSE_POINT` (MS-SMB2 § 2.2.13).
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// Sharing read, write, and delete: nothing here may stand in anyone's way.
const SHARE_ALL: u32 = 0x7;

/// How the server behind a volume is asked whether a folder is a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum LinkSense {
    /// A stat names a link.
    Stat = 1,
    /// A stat may name one, and the name it resolves to always does.
    StatAndName = 2,
    /// It answers for the link's target, so nobody can tell.
    Blind = 3,
}

/// What the volume learned, kept for its life: a server doesn't change its Samba under a share
/// without dropping every session.
// DEFAULT-OK: nothing has been asked yet.
#[derive(Debug, Default)]
pub(super) struct LinkSenseCell {
    sense: AtomicU8,
    /// Share paths of links only their name gave away.
    told_by_name: Mutex<HashSet<String>>,
}

impl LinkSenseCell {
    pub(super) fn get(&self) -> Option<LinkSense> {
        match self.sense.load(Ordering::Relaxed) {
            1 => Some(LinkSense::Stat),
            2 => Some(LinkSense::StatAndName),
            3 => Some(LinkSense::Blind),
            _ => None,
        }
    }

    fn set(&self, sense: LinkSense) {
        self.sense.store(sense as u8, Ordering::Relaxed);
    }

    /// What `entry_kind` just learned about `smb_path`: a link the server would follow, or not.
    pub(super) fn note_told_by_name(&self, smb_path: &str, is_link: bool) {
        let mut told = self.told_by_name.lock_ignore_poison();
        if is_link {
            told.insert(smb_path.to_string());
        } else {
            told.remove(smb_path);
        }
    }

    fn was_told_by_name(&self, smb_path: &str) -> bool {
        self.told_by_name.lock_ignore_poison().contains(smb_path)
    }
}

impl SmbVolume {
    /// `Volume::tells_links_apart`: up to two round trips the first time, none after.
    pub(super) async fn tells_links_apart_impl(&self) -> Result<bool, VolumeError> {
        let sense = match self.inner.link_sense.get() {
            Some(sense) => sense,
            None => {
                let SessionLease {
                    tree,
                    mut conn,
                    generation,
                } = self.clone_session().await?;
                let asked = ask(&tree, &mut conn).await;
                let sense = self.handle_smb_result("tells_links_apart", "", generation, asked)?;
                log::debug!(target: "smb", "links on this share are told apart by {sense:?}");
                self.inner.link_sense.set(sense);
                sense
            }
        };
        Ok(sense != LinkSense::Blind)
    }

    /// Refuses a delete or rename of a link this server would run on the link's target. Free for
    /// every path nothing said that about; such a path is asked again, since a folder may stand
    /// there by now.
    pub(super) async fn refuse_acting_through(&self, smb_path: &str) -> Result<(), VolumeError> {
        if !self.inner.link_sense.was_told_by_name(smb_path)
            || self.entry_kind_at(smb_path).await? != EntryKind::Symlink
            || !self.inner.link_sense.was_told_by_name(smb_path)
        {
            return Ok(());
        }
        Err(VolumeError::PermissionDenied {
            path: smb_path.to_string(),
            raw_os_error: None,
        })
    }
}

async fn ask(tree: &Tree, conn: &mut Connection) -> Result<LinkSense, smb2::Error> {
    if tree.fs_attributes(conn).await?.flags & SUPPORTS_REPARSE_POINTS != 0 {
        return Ok(LinkSense::Stat);
    }
    let open = CreateRequest {
        requested_oplock_level: OplockLevel::None,
        impersonation_level: ImpersonationLevel::Impersonation,
        desired_access: FileAccessMask::new(FileAccessMask::FILE_READ_ATTRIBUTES | FileAccessMask::SYNCHRONIZE),
        file_attributes: 0,
        share_access: ShareAccess(SHARE_ALL),
        create_disposition: CreateDisposition::FileOpen,
        create_options: OPEN_REPARSE_POINT,
        name: String::new(),
        create_contexts: vec![],
    };
    let empty = |ctl_code| IoctlRequest {
        ctl_code,
        file_id: FileId::SENTINEL,
        max_input_response: 0,
        max_output_response: 0,
        flags: SMB2_0_IOCTL_IS_FSCTL,
        input_data: vec![],
    };
    let close = CloseRequest {
        flags: 0,
        file_id: FileId::SENTINEL,
    };
    let op = |command, body| CompoundOp {
        command,
        body,
        tree_id: Some(tree.tree_id),
        credit_charge: CreditCharge(1),
    };
    let (set_nothing, delete_nothing) = (empty(FSCTL_SET_REPARSE_POINT), empty(FSCTL_DELETE_REPARSE_POINT));
    let frames = conn
        .execute_compound(&[
            op(Command::Create, &open),
            op(Command::Ioctl, &set_nothing),
            op(Command::Ioctl, &delete_nothing),
            op(Command::Close, &close),
        ])
        .await?;
    let mut statuses = Vec::with_capacity(3);
    for frame in frames.into_iter().take(3) {
        statuses.push(frame?.header.status);
    }
    Ok(sense_of(&statuses))
}

/// What a Samba's answers to the open and the two empty requests say about it.
fn sense_of(statuses: &[NtStatus]) -> LinkSense {
    match statuses {
        // The share's own folder has to open, or the answers behind it say nothing.
        [NtStatus::SUCCESS, NtStatus::ACCESS_DENIED, NtStatus::ACCESS_DENIED] => LinkSense::Stat,
        [NtStatus::SUCCESS, NtStatus::ACCESS_DENIED, _] => LinkSense::StatAndName,
        _ => LinkSense::Blind,
    }
}

/// Whether `resolved`, the name the server gave for `asked`, is the folder at that very name.
/// `parent` is what it gave for the folder above, asked only when the two differ: a share path
/// can lead through a link further up, which moves every name below it alike.
pub(super) fn is_the_folder_itself(asked: &str, resolved: &str, parent: Option<&str>) -> bool {
    if fold_name(asked) == fold_name(resolved) {
        return true;
    }
    let Some(parent) = parent else { return false };
    let name = asked.rsplit('/').next().unwrap_or(asked);
    let at_its_name = if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    };
    fold_name(&at_its_name) == fold_name(resolved)
}

#[cfg(test)]
#[path = "link_sense_test.rs"]
mod tests;
