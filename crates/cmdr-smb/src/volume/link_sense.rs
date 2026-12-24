//! Whether this share's server says which folders are links, and how it's asked.
//!
//! Nothing in the negotiation gives a server's age away, so it's read off a few answers, each
//! measured against real Samba servers (2026-12-23, `DETAILS.md` § "Which servers name a link"):
//!
//! - A file system that says it holds reparse points (`FILE_SUPPORTS_REPARSE_POINTS`, MS-FSCC
//!   § 2.5.1) is Windows', which marks its links. Samba never sets the bit.
//! - Samba from 4.21 on refuses a `FSCTL_SET_REPARSE_POINT` for the handle's missing write
//!   access, and from 4.22 or 4.23 on a `FSCTL_DELETE_REPARSE_POINT` too; older ones answer about
//!   the request. ❗ Neither can change anything: the handle may only read attributes, and it's
//!   the share's own folder, which is no reparse point.
//!
//! Then a folder is asked up to three things, together, so nothing waits longer:
//!
//! 1. A stat, which names a link from 4.22 on.
//! 2. The name it resolves to, which is the target's on 4.20 and 4.21.
//! 3. ❗ **Where it sits**: the ids its own listing opens with, `.` and `..`. A link's `..` is the
//!    folder above its TARGET. The one answer that holds on a share with `wide links = yes`,
//!    where every Samba, 4.23 too, hides its links from the other two.
//!
//! ❗ 4.20 and 4.21 act on a link's target: a delete of one removes the target (a file too, or an
//! empty folder), a rename moves it. So there each path is asked about before either, and a link
//! its name gave away is never touched ([`SmbVolume::refuse_acting_through`]). A server that calls
//! a link by the link's own name acts on the link.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::volume::{EntryKind, FolderTwins, FoldersGo, VolumeError};
use futures_util::StreamExt as _;
use smb2::client::connection::{CompoundOp, Connection, Frame};
use smb2::msg::close::CloseRequest;
use smb2::msg::create::{CreateDisposition, CreateRequest, ImpersonationLevel, ShareAccess};
use smb2::msg::directory_info::parse_entries;
use smb2::msg::ioctl::{IoctlRequest, SMB2_0_IOCTL_IS_FSCTL};
use smb2::msg::query_directory::{
    FileInformationClass, QueryDirectoryFlags, QueryDirectoryRequest, QueryDirectoryResponse,
};
use smb2::pack::{ReadCursor, Unpack};
use smb2::types::flags::FileAccessMask;
use smb2::types::status::NtStatus;
use smb2::types::{Command, CreditCharge, FileId, OplockLevel};
use smb2::{ListOptions, Tree};

use super::SmbVolume;
use super::session::SessionLease;
use super::state::SessionGeneration;

/// `FILE_SUPPORTS_REPARSE_POINTS` in `FileSystemAttributes`.
const SUPPORTS_REPARSE_POINTS: u32 = 0x0000_0080;
/// `FSCTL_SET_REPARSE_POINT` (MS-FSCC § 2.3.81).
const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
/// `FSCTL_DELETE_REPARSE_POINT` (MS-FSCC § 2.3.5).
const FSCTL_DELETE_REPARSE_POINT: u32 = 0x0009_00AC;
/// `FILE_OPEN_REPARSE_POINT` (MS-SMB2 § 2.2.13).
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// `FILE_DIRECTORY_FILE` (MS-SMB2 § 2.2.13): a file answers "not a directory" and stays closed.
const DIRECTORY_FILE: u32 = 0x0000_0001;
/// Sharing read, write, and delete: nothing here may stand in anyone's way.
const SHARE_ALL: u32 = 0x7;
/// Room for `.` and `..` as `FileIdBothDirectoryInformation` (112 and 108 bytes), and nothing more.
const TWO_ROWS: u32 = 256;
/// How many picked items in one folder are asked what they are, at most, before it's listed: a
/// listing costs what the FOLDER holds, and twenty files picked out of twenty thousand are cheaper
/// to ask about.
const FEW: usize = 256;
/// How many of them are asked at once.
const AT_ONCE: usize = 16;
/// How many folders holding picked ones are asked about at once.
const FOLDERS_AT_ONCE: usize = 8;
/// How long a folder's id answers for its name. ❗ Not longer: a folder that was moved away and
/// replaced leaves its old id behind, and a link into it from the new one then has the right `..`.
const AN_ID_HOLDS: Duration = Duration::from_secs(5);
/// How many folders' ids are kept, for the ones inside them to be compared with.
const IDS_KEPT: usize = 1_024;

/// How the server behind a volume is asked whether a folder is a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LinkSense {
    /// Windows: a stat names every link.
    Windows,
    /// Samba 4.22 and later: a stat names a link, unless the share has `wide links`.
    Stat,
    /// Samba 4.21 (and a 4.22 that can't be told from it): a stat may name one, and the name it
    /// resolves to always does, but for `wide links`.
    StatAndName,
    /// Samba 4.18 to 4.20: the name gives a link away on 4.20, and nothing says which it is. A
    /// link's place does on all three.
    PerhapsName,
    /// An older Samba: only a link's place gives it away.
    Place,
    /// A server nobody measured, or one that keeps its ids to itself.
    Nothing,
}

impl LinkSense {
    /// Whether every link this server serves can be told from a folder, but for one to a folder
    /// beside it ([`SmbVolume::undecided_folder_impl`]).
    fn tells(self) -> bool {
        matches!(self, Self::Windows | Self::Stat | Self::StatAndName | Self::PerhapsName)
    }

    /// Whether a link that a server of `other`'s kind names can go unnamed here.
    fn names_fewer_than(self, other: Self) -> bool {
        let named = |sense| match sense {
            Self::Windows | Self::Stat => 3,
            Self::StatAndName => 2,
            Self::PerhapsName => 1,
            Self::Place | Self::Nothing => 0,
        };
        named(self) < named(other)
    }

    fn asks_the_name(self) -> bool {
        matches!(self, Self::StatAndName | Self::PerhapsName)
    }

    fn asks_the_place(self) -> bool {
        !matches!(self, Self::Windows | Self::Nothing)
    }

    /// Whether a delete or a rename of a link may land on its target.
    fn may_act_through(self) -> bool {
        self.asks_the_name()
    }
}

/// A future on the heap, for what a deep caller holds ([`SmbVolume::refuse_acting_through`]).
type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What the volume learned about its server, for the session it learned it on: a server can come
/// back as another Samba, and then the old answer would call its links folders.
// DEFAULT-OK: nothing has been asked yet.
#[derive(Debug, Default)]
pub(super) struct LinkSenseCell(Mutex<Learned>);

#[derive(Debug, Default)]
struct Learned {
    sense: Option<(SessionGeneration, LinkSense)>,
    /// Somebody was told that this server tells its links apart, and may still be working on it.
    relied_on: Option<LinkSense>,
    /// Share paths of links the server would act through.
    told_apart: HashSet<String>,
    /// The ids of folders asked about lately, by share path.
    ids: HashMap<String, (u64, Instant)>,
}

impl LinkSenseCell {
    fn get(&self, session: SessionGeneration) -> Option<LinkSense> {
        let learned = self.0.lock_ignore_poison();
        learned.sense.filter(|(on, _)| *on == session).map(|(_, sense)| sense)
    }

    fn learned(&self, session: SessionGeneration, sense: LinkSense) {
        let mut learned = self.0.lock_ignore_poison();
        learned.sense = Some((session, sense));
        learned.ids.clear();
    }

    /// What `tells_links_apart` answers, remembered for [`Self::broke_its_word`].
    fn answer(&self, sense: LinkSense) -> bool {
        self.0.lock_ignore_poison().relied_on = sense.tells().then_some(sense);
        sense.tells()
    }

    /// Whether an operation may run on the word of a server that named more links than the one
    /// that's there now.
    fn broke_its_word(&self, sense: LinkSense) -> bool {
        let relied_on = self.0.lock_ignore_poison().relied_on;
        relied_on.is_some_and(|told| sense.names_fewer_than(told))
    }

    /// What `entry_kind` just learned about `smb_path`: a link the server would act through, or not.
    fn note(&self, smb_path: &str, is_link: bool) {
        let mut learned = self.0.lock_ignore_poison();
        if is_link {
            learned.told_apart.insert(smb_path.to_string());
        } else {
            learned.told_apart.remove(smb_path);
        }
    }

    fn was_told_apart(&self, smb_path: &str) -> bool {
        self.0.lock_ignore_poison().told_apart.contains(smb_path)
    }

    fn keep_id(&self, smb_path: &str, id: u64) {
        let ids = &mut self.0.lock_ignore_poison().ids;
        if ids.len() >= IDS_KEPT {
            ids.clear();
        }
        ids.insert(smb_path.to_string(), (id, Instant::now()));
    }

    fn id_of(&self, smb_path: &str) -> Option<u64> {
        let kept = self.0.lock_ignore_poison().ids.get(smb_path).copied();
        kept.filter(|(_, at)| at.elapsed() < AN_ID_HOLDS).map(|(id, _)| id)
    }

    /// Cmdr moved something itself, so names may stand for other folders now.
    pub(super) fn forget_ids(&self) {
        self.0.lock_ignore_poison().ids.clear();
    }
}

/// What a closer look at one path found, beside its stat.
pub(super) struct CloserLook {
    named: Option<String>,
    /// ❗ Read for a folder alone: a file held open elsewhere refuses this question, and that says
    /// nothing about it.
    dots: Result<Option<DotIds>, smb2::Error>,
}

/// The two rows a folder's listing opens with, by file id; 0 for one the server keeps to itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DotIds {
    own: u64,
    above: u64,
}

impl SmbVolume {
    /// `Volume::tells_links_apart`: a few round trips the first time on a session, none after.
    pub(super) async fn tells_links_apart_impl(&self) -> Result<bool, VolumeError> {
        let mut lease = self.clone_session().await?;
        let sense = self.link_sense_on(&mut lease).await?;
        Ok(self.inner.link_sense.answer(sense))
    }

    /// How the server behind `lease` is asked, learned now if this session hasn't been.
    pub(super) async fn link_sense_on(&self, lease: &mut SessionLease) -> Result<LinkSense, VolumeError> {
        if let Some(sense) = self.link_sense_known(lease) {
            return Ok(sense);
        }
        let asked = ask(&lease.tree, &mut lease.conn).await;
        let sense = self.handle_smb_result("tells_links_apart", "", lease.generation, asked)?;
        log::debug!(target: "smb", "links on this share are told apart by {sense:?}");
        self.inner.link_sense.learned(lease.generation, sense);
        Ok(sense)
    }

    pub(super) fn link_sense_known(&self, lease: &SessionLease) -> Option<LinkSense> {
        self.inner.link_sense.get(lease.generation)
    }

    /// Everything but the stat that `sense` calls for, side by side.
    pub(super) async fn look_closer(
        &self,
        tree: &Tree,
        conn: &Connection,
        smb_path: &str,
        sense: LinkSense,
    ) -> Result<CloserLook, smb2::Error> {
        let mut names = conn.clone();
        let (named, dots) = tokio::join!(
            async {
                match sense.asks_the_name() {
                    true => tree.resolve(&mut names, smb_path).await.map(|found| Some(found.path)),
                    false => Ok(None),
                }
            },
            async {
                match sense.asks_the_place() {
                    true => dot_ids(tree, conn, smb_path).await,
                    false => Ok(None),
                }
            }
        );
        Ok(CloserLook { named: named?, dots })
    }

    /// What `smb_path` is, where the stat called it `kind`: `Symlink` once its name or its place
    /// says it leads elsewhere.
    ///
    /// # Errors
    ///
    /// The server couldn't be asked, or it told links apart when the operation started and doesn't
    /// anymore: ❌ never read as "a folder".
    pub(super) async fn kind_by_a_closer_look(
        &self,
        lease: &SessionLease,
        smb_path: &str,
        kind: EntryKind,
        sense: LinkSense,
        look: CloserLook,
    ) -> Result<EntryKind, VolumeError> {
        let cell = &self.inner.link_sense;
        let parent = split(smb_path).0;
        if let Some(named) = &look.named {
            let elsewhere = match name_says(smb_path, named) {
                NameSays::Itself => false,
                NameSays::Another => true,
                // Below a link every name reads so, and it's still the folder's own.
                NameSays::ItsNameIn(folder) => !self.is_one_folder(lease, parent, folder).await?,
            };
            if elsewhere {
                // The server went on to the target, and would with a delete or a rename.
                cell.note(smb_path, true);
                return Ok(EntryKind::Symlink);
            }
        }
        cell.note(smb_path, false);
        if kind == EntryKind::Directory {
            let said = self.handle_smb_result("entry_kind", smb_path, lease.generation, look.dots)?;
            let dots = said.filter(|dots| dots.own != 0);
            if let Some(dots) = dots {
                cell.keep_id(smb_path, dots.own);
                if !self.sits_in(lease, dots, parent).await? {
                    // A server that calls the link by its own name acts on the link, too.
                    return Ok(EntryKind::Symlink);
                }
            }
            let keeps_its_id = said.is_some() && dots.is_none();
            if cell.broke_its_word(sense) || (keeps_its_id && sense.tells()) {
                return Err(VolumeError::IoError {
                    message: "the server can't tell its links from its folders anymore".into(),
                    raw_os_error: None,
                });
            }
        }
        Ok(kind)
    }

    /// Whether two share paths are one folder, by id. Ids the server won't give answer no.
    async fn is_one_folder(&self, lease: &SessionLease, one: &str, other: &str) -> Result<bool, VolumeError> {
        let (first, second) = tokio::join!(
            dot_ids(&lease.tree, &lease.conn, one),
            dot_ids(&lease.tree, &lease.conn, other)
        );
        let first = self.handle_smb_result("entry_kind", one, lease.generation, first)?;
        let second = self.handle_smb_result("entry_kind", other, lease.generation, second)?;
        Ok(first
            .zip(second)
            .is_some_and(|(first, second)| first.own != 0 && first.own == second.own))
    }

    /// Whether the folder with `dots` sits in the folder at `parent`, by id.
    async fn sits_in(&self, lease: &SessionLease, dots: DotIds, parent: &str) -> Result<bool, VolumeError> {
        if self.inner.link_sense.id_of(parent) == Some(dots.above) {
            return Ok(true);
        }
        // Never asked about, or another folder stands there by now.
        let above = dot_ids(&lease.tree, &lease.conn, parent).await;
        let above = self.handle_smb_result("entry_kind", parent, lease.generation, above)?;
        Ok(match above.filter(|above| above.own != 0) {
            Some(above) => {
                self.inner.link_sense.keep_id(parent, above.own);
                above.own == dots.above
            }
            // The folder above won't open for a listing, so there's nothing to compare with.
            None => true,
        })
    }

    /// Refuses a delete or rename of a link this server would run on the link's target. Free where
    /// no such link was met, on a server that acts on links as links.
    ///
    /// ❗ Boxed here, ❌ never in the caller: every rename and delete holds it, and inline it took a
    /// staged write's landing, resumed after a dropped connection, past a runtime worker's stack
    /// (2 MB, a debug build, 5 of 25 runs of `smb_outage_test.rs`' Overwrite).
    pub(super) fn refuse_acting_through<'a>(&'a self, smb_path: &'a str) -> Boxed<'a, Result<(), VolumeError>> {
        Box::pin(self.refuse_acting_through_now(smb_path))
    }

    async fn refuse_acting_through_now(&self, smb_path: &str) -> Result<(), VolumeError> {
        let mut lease = self.clone_session().await?;
        let may_act_through = self.link_sense_on(&mut lease).await?.may_act_through();
        drop(lease);
        if !may_act_through && !self.inner.link_sense.was_told_apart(smb_path) {
            return Ok(());
        }
        match self.entry_kind_at(smb_path).await {
            // The delete or rename itself answers for what's gone.
            Err(VolumeError::NotFound(_)) => Ok(()),
            Err(error) => Err(error),
            Ok(EntryKind::Symlink) if self.inner.link_sense.was_told_apart(smb_path) => {
                Err(VolumeError::LinkActsOnTarget(smb_path.to_string()))
            }
            Ok(_) => Ok(()),
        }
    }

    /// Refuses to write or remove a named stream (an xattr) of a link: Samba 4.20 and later drop the
    /// stream's name behind one, so the value would replace the CONTENT of the file it leads to, and a
    /// removal would delete that file, or an empty folder. ❗ Newer ones too, which act on a link
    /// itself in every other call. Where the server hides its links (`wide links`) or is older, the
    /// stream is the target's, and nothing is lost.
    ///
    /// # Errors
    ///
    /// [`VolumeError::LinkActsOnTarget`], and whatever the server answered instead of what the item is.
    pub(super) async fn refuse_a_stream_behind(&self, smb_path: &str) -> Result<(), VolumeError> {
        let mut lease = self.clone_session().await?;
        let sense = self.link_sense_on(&mut lease).await?;
        if matches!(sense, LinkSense::Windows | LinkSense::Place | LinkSense::Nothing) {
            return Ok(());
        }
        match self.entry_kind_at(smb_path).await {
            Ok(EntryKind::Symlink) => {}
            // The write itself answers for what's gone.
            Ok(_) | Err(VolumeError::NotFound(_)) => return Ok(()),
            Err(error) => return Err(error),
        }
        // Told by its place alone, the server resolved it before the stream.
        let named = self.inner.link_sense.was_told_apart(smb_path) || {
            let stat = lease.tree.stat(&mut lease.conn, smb_path).await;
            self.handle_smb_result("entry_kind", smb_path, lease.generation, stat)?
                .is_link()
        };
        match named {
            true => Err(VolumeError::LinkActsOnTarget(smb_path.to_string())),
            false => Ok(()),
        }
    }

    /// `Volume::undecided_folder`: a link to a folder beside it has the right `..`, so on a share
    /// that hides its links it's only given away by the id it shares with that folder. One listing
    /// per folder the picked ones sit in.
    pub(super) async fn undecided_folder_impl(
        &self,
        picked: &[AppPathBuf],
        go: FoldersGo,
    ) -> Result<Option<FolderTwins>, VolumeError> {
        let mut lease = self.clone_session().await?;
        let sense = self.link_sense_on(&mut lease).await?;
        if !(sense.tells() && sense.asks_the_place()) {
            return Ok(None);
        }
        let mut by_folder: HashMap<String, Vec<(usize, String)>> = HashMap::new();
        for (index, path) in picked.iter().enumerate() {
            let smb_path = self.to_smb_path(path)?;
            if !smb_path.is_empty() && !self.inner.link_paths.covers(&smb_path) {
                let folder = split(&smb_path).0.to_string();
                by_folder.entry(folder).or_default().push((index, smb_path));
            }
        }
        // Side by side: a synchronize asks about every folder it deletes from.
        let lease = &lease;
        let asked = by_folder
            .into_iter()
            .map(|(folder, picks)| async move { self.twins_in(lease, &folder, picks, go).await });
        let mut answers = futures_util::stream::iter(asked).buffer_unordered(FOLDERS_AT_ONCE);
        let mut undecided: Option<FolderTwins> = None;
        while let Some(found) = answers.next().await {
            let Some(found) = found? else { continue };
            if undecided.as_ref().is_none_or(|first| found.picked < first.picked) {
                undecided = Some(found);
            }
        }
        Ok(undecided)
    }

    /// The first of `picks`, which sit in `folder`, that's the same folder as another one in there.
    async fn twins_in(
        &self,
        lease: &SessionLease,
        folder: &str,
        mut picks: Vec<(usize, String)>,
        go: FoldersGo,
    ) -> Result<Option<FolderTwins>, VolumeError> {
        // A few items say cheaper what they are than a listing of a big folder.
        if picks.len() <= FEW {
            let mut kinds = Vec::with_capacity(picks.len());
            for some in picks.chunks(AT_ONCE) {
                let asked = some.iter().map(|(_, path)| self.entry_kind_at(path));
                kinds.extend(futures_util::future::join_all(asked).await);
            }
            let mut kinds = kinds.into_iter();
            // One that won't say stays in: the listing settles it.
            picks.retain(|_| !matches!(kinds.next(), Some(Ok(EntryKind::File | EntryKind::Symlink))));
        }
        if picks.is_empty() {
            return Ok(None);
        }
        let mut conn = lease.conn.clone();
        let rows = lease
            .tree
            .list_directory_with(&mut conn, folder, ListOptions::new().index_numbers(true))
            .await;
        let rows = self.handle_smb_result("undecided_folder", folder, lease.generation, rows)?;
        let mut named: HashMap<u64, Vec<String>> = HashMap::new();
        for row in rows
            .into_iter()
            .filter(|row| row.is_directory && !matches!(&*row.name, "." | ".."))
        {
            if let Some(id) = row.index_number {
                named.entry(id).or_default().push(row.name);
            }
        }
        let mut undecided: Option<FolderTwins> = None;
        // Each folder listed under two names, which a server that hides nothing has settled.
        for twins in named.into_values().filter(|names| names.len() > 1) {
            let pick_of = |name: &String| {
                picks
                    .iter()
                    .find(|(_, path)| fold_name(name) == fold_name(split(path).1))
                    .map(|(index, _)| *index)
            };
            let Some((picked, its_name)) = twins.iter().filter_map(|name| Some((pick_of(name)?, name))).min() else {
                continue;
            };
            let beside = twins.iter().find(|name| match go {
                FoldersGo::Whole => pick_of(name).is_none(),
                FoldersGo::InPart => *name != its_name,
            });
            let Some(beside) = beside else { continue };
            let mut folders = 0;
            for name in &twins {
                let twin = match folder {
                    "" => name.clone(),
                    folder => format!("{folder}/{name}"),
                };
                folders += usize::from(self.entry_kind_at(&twin).await? == EntryKind::Directory);
            }
            if folders > 1 && undecided.as_ref().is_none_or(|found| picked < found.picked) {
                let beside = beside.clone();
                undecided = Some(FolderTwins { picked, beside });
            }
        }
        Ok(undecided)
    }
}

/// An open that can change nothing, of `name` as the tree spells it.
fn open(name: String, access: u32, create_options: u32) -> CreateRequest {
    CreateRequest {
        requested_oplock_level: OplockLevel::None,
        impersonation_level: ImpersonationLevel::Impersonation,
        desired_access: FileAccessMask::new(access | FileAccessMask::SYNCHRONIZE),
        file_attributes: 0,
        share_access: ShareAccess(SHARE_ALL),
        create_disposition: CreateDisposition::FileOpen,
        create_options,
        name,
        create_contexts: vec![],
    }
}

const CLOSE: CloseRequest = CloseRequest {
    flags: 0,
    file_id: FileId::SENTINEL,
};

async fn ask(tree: &Tree, conn: &mut Connection) -> Result<LinkSense, smb2::Error> {
    if tree.fs_attributes(conn).await?.flags & SUPPORTS_REPARSE_POINTS != 0 {
        return Ok(LinkSense::Windows);
    }
    let open = open(
        wire_name(tree, ""),
        FileAccessMask::FILE_READ_ATTRIBUTES,
        OPEN_REPARSE_POINT,
    );
    let empty = |ctl_code| IoctlRequest {
        ctl_code,
        file_id: FileId::SENTINEL,
        max_input_response: 0,
        max_output_response: 0,
        flags: SMB2_0_IOCTL_IS_FSCTL,
        input_data: vec![],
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
            op(Command::Close, &CLOSE),
        ])
        .await?;
    let mut statuses = Vec::with_capacity(3);
    for frame in frames.into_iter().take(3) {
        statuses.push(frame?.header.status);
    }
    let sense = sense_of(&statuses);
    // Without ids a link's place says nothing, and no other answer holds on every share.
    let keeps_ids = dot_ids(tree, conn, "").await?.is_some_and(|dots| dots.own != 0);
    Ok(if keeps_ids { sense } else { LinkSense::Nothing })
}

/// What a Samba's answers to the open and the two empty requests say about it.
fn sense_of(statuses: &[NtStatus]) -> LinkSense {
    match statuses {
        // The share's own folder has to open, or the answers behind it say nothing.
        [NtStatus::SUCCESS, NtStatus::ACCESS_DENIED, NtStatus::ACCESS_DENIED] => LinkSense::Stat,
        [NtStatus::SUCCESS, NtStatus::ACCESS_DENIED, _] => LinkSense::StatAndName,
        [NtStatus::SUCCESS, BUFFER_SIZE | REPARSE_DATA, _] => LinkSense::PerhapsName,
        [NtStatus::SUCCESS, NOT_A_REPARSE_POINT, _] => LinkSense::Place,
        _ => LinkSense::Nothing,
    }
}

/// `STATUS_INVALID_BUFFER_SIZE`.
const BUFFER_SIZE: NtStatus = NtStatus(0xC000_0206);
/// `STATUS_IO_REPARSE_DATA_INVALID`.
const REPARSE_DATA: NtStatus = NtStatus(0xC000_0278);
/// `STATUS_NOT_A_REPARSE_POINT`.
const NOT_A_REPARSE_POINT: NtStatus = NtStatus(0xC000_0275);

/// `smb_path` as an open on `tree` names it: a DFS share wants its own name in front (MS-SMB2
/// § 3.2.4.3).
fn wire_name(tree: &Tree, smb_path: &str) -> String {
    let path = smb2::encode_path(smb_path).replace('/', "\\");
    if !tree.is_dfs {
        return path;
    }
    let host = match tree.server.rsplit_once(':') {
        // `[::1]:445` and `nas:445`, ❌ never an address's own last group.
        Some((host, port)) if port.parse::<u16>().is_ok() && (!host.contains(':') || host.ends_with(']')) => host,
        _ => &tree.server,
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match path.is_empty() {
        true => format!("{host}\\{}", tree.share_name),
        false => format!("{host}\\{}\\{path}", tree.share_name),
    }
}

/// The ids of `.` and `..` in the folder at `smb_path`, off one frame. `None` for what isn't a
/// folder, and for one that can't be listed: nothing walks into that either.
async fn dot_ids(tree: &Tree, conn: &Connection, smb_path: &str) -> Result<Option<DotIds>, smb2::Error> {
    let open = open(
        wire_name(tree, smb_path),
        FileAccessMask::FILE_READ_DATA | FileAccessMask::FILE_READ_ATTRIBUTES,
        DIRECTORY_FILE,
    );
    // ❗ `*`, whose first two rows they are: from 4.20 on `..` as a pattern finds nothing.
    let list = QueryDirectoryRequest {
        file_information_class: FileInformationClass::FileIdBothDirectoryInformation,
        flags: QueryDirectoryFlags(QueryDirectoryFlags::RESTART_SCANS),
        file_index: 0,
        file_id: FileId::SENTINEL,
        output_buffer_length: TWO_ROWS,
        file_name: "*".to_string(),
    };
    let op = |command, body| CompoundOp {
        command,
        body,
        tree_id: Some(tree.tree_id),
        credit_charge: CreditCharge(1),
    };
    let frames = conn
        .execute_compound(&[
            op(Command::Create, &open),
            op(Command::QueryDirectory, &list),
            op(Command::Close, &CLOSE),
        ])
        .await?;
    let mut frames = frames.into_iter();
    let (Some(opened), Some(rows)) = (frames.next(), frames.next()) else {
        return Ok(None);
    };
    let (opened, rows): (Frame, Frame) = (opened?, rows?);
    for (frame, command) in [(&opened, Command::Create), (&rows, Command::QueryDirectory)] {
        match frame.header.status {
            NtStatus::SUCCESS => {}
            NtStatus::ACCESS_DENIED | NtStatus::NOT_A_DIRECTORY => return Ok(None),
            status => return Err(smb2::Error::Protocol { status, command }),
        }
    }
    let rows = QueryDirectoryResponse::unpack(&mut ReadCursor::new(&rows.body))?.output_buffer;
    let rows = parse_entries(FileInformationClass::FileIdBothDirectoryInformation, &rows)?;
    let id_of = |name: &str| {
        rows.iter()
            .find(|row| row.file_name == name)
            .and_then(|row| row.file_id)
    };
    Ok(id_of(".").zip(id_of("..")).map(|(own, above)| DotIds { own, above }))
}

/// What the name a server gives for a path says about it.
#[derive(Debug, PartialEq, Eq)]
enum NameSays<'n> {
    /// It's what was asked for.
    Itself,
    /// It's another item: a link was followed.
    Another,
    /// An item of its name, in this folder. The path leads through a link further up, or it is a
    /// link to a namesake.
    ItsNameIn(&'n str),
}

/// Reads `named`, the server's name for `asked`: any spelling of one name is that name.
fn name_says<'n>(asked: &str, named: &'n str) -> NameSays<'n> {
    if fold_name(asked) == fold_name(named) {
        return NameSays::Itself;
    }
    let ((_, name), (folder, its_name)) = (split(asked), split(named));
    if fold_name(name) == fold_name(its_name) {
        NameSays::ItsNameIn(folder)
    } else {
        NameSays::Another
    }
}

/// A share path's folder and its last name; the folder is `""` at the top.
fn split(smb_path: &str) -> (&str, &str) {
    smb_path.rsplit_once('/').unwrap_or(("", smb_path))
}

#[cfg(test)]
#[path = "link_servers_integration_test.rs"]
mod servers_integration_test;
#[cfg(test)]
#[path = "link_sense_test.rs"]
mod tests;
