//! Why a config wasn't written.

use cmdr_fs::os_error::OsErrorClass;

/// Why nothing was written. In every case but [`NotConfirmed`](Self::NotConfirmed) the config is
/// as it was. Holds no path and nothing out of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    /// The app's own folder isn't there: the app isn't installed, or was never opened.
    #[error("the app's folder is missing")]
    FolderMissing,
    /// The config is a link to something that isn't there.
    #[error("the config is a link to nothing")]
    DanglingLink,
    /// The config's links lead round in a loop.
    #[error("the config's links lead round in a loop")]
    LinkLoop,
    /// A folder, a pipe, or a device sits at the config's name.
    #[error("the config is not a regular file")]
    NotAFile,
    /// The file has a second name (a hard link), which a replacement would leave behind with the
    /// old content.
    #[error("the config has more than one name")]
    HardLinked,
    /// The config can't be read by this account.
    #[error("the config can't be read")]
    NotReadable,
    /// The config or its folder is read-only, or locked.
    #[error("the config can't be written")]
    NotWritable,
    /// Another program holds the file open right now (Windows). The same call may go through a
    /// moment later.
    #[error("another program holds the config open")]
    InUse,

    /// The file isn't UTF-8.
    #[error("the config is not UTF-8")]
    NotUtf8,
    /// The file isn't valid in the app's format.
    #[error("the config does not parse")]
    NotParsed,
    /// The file has comments or trailing commas, and this app is only known to read plain JSON.
    #[error("the config is not plain JSON")]
    NotPlainJson,
    /// The file parses, but its top level, or its list of servers, isn't a table of names.
    #[error("the config's servers are not a table")]
    NotATable,
    /// The list of servers, or `cmdr` in it, is there twice, and apps don't agree on which counts.
    #[error("the config names the same key twice")]
    DuplicateKey,
    /// The entry is spelled in a way this crate can't edit without touching something else.
    #[error("the config's shape can't be edited safely")]
    CantEditShape,

    /// The file belongs to another user or group, and this account can't hand the new one to them.
    #[error("the config's owner can't be kept")]
    OwnerNotKept,
    /// The file's permissions or access list can't be put on the new one.
    #[error("the config's permissions can't be kept")]
    PermissionsNotKept,
    /// Something that isn't a file sits at the backup's name.
    #[error("the backup's name is taken")]
    BackupBlocked,
    /// Somebody changed, replaced, or made the file since it was read. Safe to try again.
    #[error("the config changed meanwhile")]
    ChangedMeanwhile,
    /// ❗ What's at the config's name now isn't what was written, or nothing is: another program
    /// wrote right after, the disk isn't keeping what it's given, or Windows stopped halfway through
    /// the replacement. The backup, if one was made, stays.
    #[error("the written config could not be confirmed")]
    NotConfirmed,
    /// The disk refused for another reason, by class where the system names one.
    #[error("the disk refused: {0:?}")]
    Disk(Option<OsErrorClass>),
}

impl Problem {
    /// What a refused write, create, or rename means.
    pub(crate) fn of_write(err: &std::io::Error) -> Self {
        match OsErrorClass::of_io(err) {
            Some(class) if class.is_in_use() => Self::InUse,
            Some(OsErrorClass::AccessDenied | OsErrorClass::NotPermitted | OsErrorClass::ReadOnlyFilesystem) => {
                Self::NotWritable
            }
            class => Self::Disk(class),
        }
    }

    /// What a refused read means.
    pub(crate) fn of_read(err: &std::io::Error) -> Self {
        match Self::of_write(err) {
            Self::NotWritable => Self::NotReadable,
            other => other,
        }
    }
}
