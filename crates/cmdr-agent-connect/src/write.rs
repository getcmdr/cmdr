//! Reading a config, deciding what it becomes ([`crate::edit`]), and putting that in its place:
//! the only module that touches the disk. `DETAILS.md` § "A write, step by step" has the why.

use std::fmt;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cmdr_fs::file_identity::{FileId, NodeStat};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{self, ClassOutcome, LandedMetadata, LocalCarried, StagedItem, StagedTimes};
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::{disk, durable, private_file, staging};

use crate::edit::{self, Plan};
use crate::{App, CmdrCommand, Problem, SeenEntry, platform};

/// What [`connect`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Connected {
    /// Cmdr's entry was there already. Nothing was written.
    Already,
    /// The entry is in the file now, and reading the file back confirmed it.
    Written(Written),
    /// Another `cmdr` entry is there, or one the person added to. Nothing was written: show it,
    /// and call again with it to replace it.
    OtherEntry(SeenEntry),
}

/// What [`disconnect`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Disconnected {
    /// There was no entry, or no file. Nothing was written.
    Already,
    /// The entry is gone, and reading the file back confirmed it.
    Written(Written),
    /// The `cmdr` entry isn't the one Cmdr writes. Nothing was written: show it, and call again
    /// with it to remove it.
    OtherEntry(SeenEntry),
}

/// A confirmed write.
#[derive(PartialEq, Eq)]
pub struct Written {
    /// The file that was written: the config, or what it links to.
    pub file: PathBuf,
    /// What became of the content from before.
    pub backup: Backup,
}

/// The copy of a config from before Cmdr first wrote it, `<name>.cmdr-backup` beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backup {
    /// Made by this write.
    Made,
    /// One was there already, and stays as it is.
    Kept,
    /// There was no file to back up.
    NothingBefore,
}

impl fmt::Debug for Written {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Written")
            .field("file", &LogPrivate::file_path(&self.file))
            .field("backup", &self.backup)
            .finish()
    }
}

/// Puts Cmdr's entry into `app`'s config at `file` ([`App::config_file`]), making the file if the
/// app has none yet. Blocks on the disk.
///
/// An entry called `cmdr` that says anything else is only replaced when `replace` is that very
/// entry, as an earlier call answered it.
pub fn connect(
    app: App,
    file: &Path,
    command: &CmdrCommand,
    replace: Option<&SeenEntry>,
) -> Result<Connected, Problem> {
    connect_with(app, file, command, replace, &mut |_| {})
}

/// Takes the `cmdr` entry out of `app`'s config at `file`. Blocks on the disk.
///
/// An entry that isn't what Cmdr writes for `command` is only removed when `remove` is that very
/// entry, as an earlier call answered it.
pub fn disconnect(
    app: App,
    file: &Path,
    command: &CmdrCommand,
    remove: Option<&SeenEntry>,
) -> Result<Disconnected, Problem> {
    disconnect_with(app, file, command, remove, &mut |_| {})
}

/// Where a write is, for a test to step in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// A temp holds its content, and not yet the old file's permissions.
    TempWritten,
    /// The new file and the backup are ready, and the last look at the old one comes next.
    BeforeLastLook,
    /// The new file is in place.
    Replaced,
}

type Hook<'a> = &'a mut dyn FnMut(Step);

/// Held for a whole call. Two at once (a double click) would clear each other's temps as a crash's
/// leftovers, and one's refusal could take back the backup the other counts on.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn connect_with(
    app: App,
    file: &Path,
    command: &CmdrCommand,
    replace: Option<&SeenEntry>,
    hook: Hook<'_>,
) -> Result<Connected, Problem> {
    let _turn = ONE_AT_A_TIME.lock_ignore_poison();
    let (format, entry) = (app.format(), app.entry(command));
    let target = Target::find(file)?;
    let Some((snapshot, open)) = target.read()? else {
        let bytes = edit::new_file(format, &entry)?;
        return target.create(&bytes, hook).map(Connected::Written);
    };
    Ok(match edit::connect(format, &snapshot.bytes, &entry, replace)? {
        Plan::Nothing => Connected::Already,
        Plan::Ask(seen) => Connected::OtherEntry(seen),
        Plan::Write(bytes) => Connected::Written(target.replace(&snapshot, open, &bytes, hook)?),
    })
}

fn disconnect_with(
    app: App,
    file: &Path,
    command: &CmdrCommand,
    remove: Option<&SeenEntry>,
    hook: Hook<'_>,
) -> Result<Disconnected, Problem> {
    let _turn = ONE_AT_A_TIME.lock_ignore_poison();
    let target = match Target::find(file) {
        Err(Problem::FolderMissing) => return Ok(Disconnected::Already),
        found => found?,
    };
    let Some((snapshot, open)) = target.read()? else {
        return Ok(Disconnected::Already);
    };
    Ok(
        match edit::disconnect(app.format(), &snapshot.bytes, &app.entry(command), remove)? {
            Plan::Nothing => Disconnected::Already,
            Plan::Ask(seen) => Disconnected::OtherEntry(seen),
            Plan::Write(bytes) => Disconnected::Written(target.replace(&snapshot, open, &bytes, hook)?),
        },
    )
}

/// The file a config path leads to.
struct Target<'a> {
    /// The path as the caller gave it.
    config: &'a Path,
    /// The same, or what it links to.
    file: PathBuf,
}

/// What a file was when it was read.
#[derive(PartialEq, Eq)]
struct Snapshot {
    bytes: Vec<u8>,
    /// `None` on a filesystem without file ids, where the rest has to tell.
    id: Option<FileId>,
    permissions: disk::Permissions,
}

impl<'a> Target<'a> {
    fn find(config: &'a Path) -> Result<Self, Problem> {
        let file = match disk::symlink_metadata(config) {
            Ok(meta) if meta.is_symlink() => {
                disk::canonicalize(config).map_err(|err| match OsErrorClass::of_io(&err) {
                    Some(OsErrorClass::NotFound) => Problem::DanglingLink,
                    Some(OsErrorClass::LinkLoop) => Problem::LinkLoop,
                    _ => Problem::of_read(&err),
                })?
            }
            Ok(_) => config.to_path_buf(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if !config.parent().is_some_and(disk::is_dir) {
                    return Err(Problem::FolderMissing);
                }
                config.to_path_buf()
            }
            Err(err) => return Err(Problem::of_read(&err)),
        };
        Ok(Self { config, file })
    }

    /// The file's content and identity, read off one handle, or `None` when there's no file.
    fn read(&self) -> Result<Option<(Snapshot, File)>, Problem> {
        // Asked before the open: opening a pipe waits for somebody to write to it.
        match disk::metadata(&self.file) {
            Ok(meta) if !meta.is_file() => return Err(Problem::NotAFile),
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(Problem::of_read(&err)),
        }
        let read = || -> io::Result<(Snapshot, File)> {
            let mut file = disk::open(&self.file)?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            let snapshot = Snapshot {
                bytes,
                id: FileId::of_open(&file),
                permissions: file.metadata()?.permissions(),
            };
            Ok((snapshot, file))
        };
        read().map(Some).map_err(|err| Problem::of_read(&err))
    }

    /// A new file, where there was none.
    fn create(&self, bytes: &[u8], hook: Hook<'_>) -> Result<Written, Problem> {
        // ❌ No sweep here: with no config, a leftover may be the only copy of it (`platform::replace`
        // on Windows, cut short). The next write that finds a config clears it.
        let temp = Temp::write(&self.file, bytes, None, hook)?;
        hook(Step::BeforeLastLook);
        temp.publish(&self.file).map_err(|err| match err.kind() {
            io::ErrorKind::AlreadyExists => Problem::ChangedMeanwhile,
            _ => Problem::of_write(&err),
        })?;
        self.confirm(bytes, Backup::NothingBefore, hook)
    }

    /// `bytes` in place of what `old` read.
    fn replace(&self, old: &Snapshot, open: File, bytes: &[u8], hook: Hook<'_>) -> Result<Written, Problem> {
        self.check_replaceable()?;
        let like = Like {
            path: &self.file,
            meta: open.metadata().map_err(|err| Problem::of_read(&err))?,
            file: open,
        };
        private_file::sweep_crashed_temps(&self.file);
        let temp = Temp::write(&self.file, bytes, Some(&like), hook)?;
        let backup = MadeBackup::beside(&self.file, &old.bytes, &like, hook)?;
        // Windows replaces a file more readily when this process doesn't hold it open.
        drop(like);
        hook(Step::BeforeLastLook);
        let undo = |problem| {
            backup.take_back(&self.file);
            problem
        };
        if !self.is_still(old) {
            return Err(undo(Problem::ChangedMeanwhile));
        }
        temp.replace(&self.file).map_err(|err| {
            undo(if disk::exists(&self.file) {
                Problem::of_write(&err)
            } else {
                // Only Windows can stop between the two files. The backup stays then.
                Problem::NotConfirmed
            })
        })?;
        self.confirm(bytes, backup.outcome(), hook)
    }

    /// Refuses a file a replacement would do wrong by: a rename asks nobody whether the file it
    /// takes the place of is read-only, or known by a second name.
    fn check_replaceable(&self) -> Result<(), Problem> {
        let stat = NodeStat::stat(&self.file).map_err(|err| Problem::of_read(&err))?;
        if stat.metadata().permissions().readonly() {
            return Err(Problem::NotWritable);
        }
        // Opens for writing and writes nothing: the system's own word on locks and access lists.
        disk::open_with(OpenOptions::new().write(true), &self.file).map_err(|err| Problem::of_write(&err))?;
        match stat.link_count() {
            Some(count) if count > 1 => Err(Problem::HardLinked),
            _ => Ok(()),
        }
    }

    /// Whether the config still leads to the same, unchanged file.
    fn is_still(&self, old: &Snapshot) -> bool {
        let same_file = Target::find(self.config).is_ok_and(|now| now.file == self.file);
        same_file && matches!(self.read(), Ok(Some((now, _))) if now == *old)
    }

    fn confirm(&self, bytes: &[u8], backup: Backup, hook: Hook<'_>) -> Result<Written, Problem> {
        sync_folder_of(&self.file);
        hook(Step::Replaced);
        match self.read() {
            Ok(Some((now, _))) if now.bytes == bytes => Ok(Written {
                file: self.file.clone(),
                backup,
            }),
            _ => Err(Problem::NotConfirmed),
        }
    }
}

/// The file a new one takes its owner, permissions, and the rest from.
struct Like<'a> {
    path: &'a Path,
    meta: Metadata,
    file: File,
}

/// A finished file under a temporary name beside its final one, removed unless it's put in place.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        // Gone already once it was put in place.
        let _ = disk::remove_file(&self.0);
    }
}

impl Temp {
    /// Writes `bytes` beside `path`: open to this user alone until everything is in it, then as
    /// `like` is, and on the disk before this returns.
    fn write(path: &Path, bytes: &[u8], like: Option<&Like<'_>>, hook: Hook<'_>) -> Result<Self, Problem> {
        let name = staging::temp_sibling_path(path);
        let mut file = private_file::create_new(&name).map_err(|err| Problem::of_write(&err))?;
        let temp = Self(name);
        file.write_all(bytes).map_err(|err| Problem::of_write(&err))?;
        hook(Step::TempWritten);
        if let Some(like) = like {
            temp.wear(&file, like)?;
        }
        durable::sync_file_data(&file).map_err(|err| Problem::of_write(&err))?;
        Ok(temp)
    }

    /// The owner first, which a mode can depend on, and the access list before the mode: on Linux
    /// a mode set without it would let the group in for a moment.
    fn wear(&self, file: &File, like: &Like<'_>) -> Result<(), Problem> {
        platform::keep_owner(file, &like.meta).map_err(|_| Problem::OwnerNotKept)?;
        let carried = LocalCarried::read(&like.file, &like.meta);
        let landed = LandedMetadata::of_source_acl(like.path).with_flags(carried.carried().flags);
        let acl = metadata::apply_landed(&self.0, &landed).acl;
        let mode = metadata::apply_staged_local(StagedItem::File(file), &carried, StagedTimes::default()).mode;
        if [acl, mode].contains(&ClassOutcome::Refused) {
            return Err(Problem::PermissionsNotKept);
        }
        Ok(())
    }

    /// Gives it its name, unless something has it.
    fn publish(self, path: &Path) -> io::Result<()> {
        cmdr_local::rename_local_exclusive(&self.0, path)
    }

    fn replace(self, path: &Path) -> io::Result<()> {
        platform::replace(&self.0, path)
    }
}

/// The backup beside a config, and whether this write made it.
struct MadeBackup(Option<PathBuf>);

impl MadeBackup {
    /// Makes the one backup, whole or not at all: it's written under a temporary name and only
    /// then gets its own, so a crash can't leave half of one that counts from then on.
    fn beside(file: &Path, bytes: &[u8], like: &Like<'_>, hook: Hook<'_>) -> Result<Self, Problem> {
        let path = file.with_added_extension("cmdr-backup");
        let kept = || match disk::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => Ok(true),
            Ok(_) => Err(Problem::BackupBlocked),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(Problem::of_read(&err)),
        };
        if kept()? {
            return Ok(Self(None));
        }
        private_file::sweep_crashed_temps(&path);
        match Temp::write(&path, bytes, Some(like), hook)?.publish(&path) {
            Ok(()) => {
                sync_folder_of(&path);
                Ok(Self(Some(path)))
            }
            // Another write of the same config got there first.
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && kept()? => Ok(Self(None)),
            Err(err) => Err(Problem::of_write(&err)),
        }
    }

    fn outcome(&self) -> Backup {
        if self.0.is_some() { Backup::Made } else { Backup::Kept }
    }

    /// Removes a backup of this write, since nothing was written after all: kept, it would be the
    /// one backup for good, and of a content that isn't what the next write replaces. While the
    /// config itself is missing it stays, as it may be all there is.
    fn take_back(&self, file: &Path) {
        if let Some(path) = &self.0
            && disk::exists(file)
        {
            let _ = disk::remove_file(path); // Best effort: what matters is the refusal.
        }
    }
}

/// Makes the rename itself last through a power cut. Best effort, as everywhere in Cmdr: some
/// filesystems don't sync a folder, and the files are synced already.
fn sync_folder_of(path: &Path) {
    if let Some(folder) = path.parent() {
        let _ = durable::open_dir_to_sync(folder).and_then(|folder| durable::sync_dir_to_drive(&folder));
    }
}

#[cfg(test)]
#[path = "write_tests.rs"]
mod tests;
