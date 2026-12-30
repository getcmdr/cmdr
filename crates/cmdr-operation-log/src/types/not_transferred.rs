//! Why a copy or move left an item where it was, as the log keeps it.

token_enum! {
    /// Why a copy or move couldn't transfer an item and carried on past it. Coarser than the engine's
    /// typed error, which says it with a path and the OS's own words: this is what stays readable for
    /// years, and what an agent gets.
    pub enum NotTransferredReason {
        /// It had left its place by the time its turn came.
        SourceGone => "source_gone",
        /// Its drive couldn't read it.
        SourceDamaged => "source_damaged",
        /// No rights to read it, or to write it where it was to go.
        PermissionDenied => "permission_denied",
        /// It's Locked, or what it was to replace is.
        Locked => "locked",
        /// Another app has it open, or what it was to replace.
        InUse => "in_use",
        /// The destination takes no name of that length.
        NameTooLong => "name_too_long",
        /// The destination takes no name like that.
        NameRefused => "name_refused",
        /// Something that couldn't be replaced has its place.
        PlaceTaken => "place_taken",
        /// Nobody could tell whether what has its place is the item itself.
        CantTellIfSameFile => "cant_tell_if_same_file",
        /// It changed while it was being read.
        SourceChanged => "source_changed",
        /// A cloud keeps it in an archive tier, and it has to be brought back first.
        InColdStorage => "in_cold_storage",
        /// It's a link, and the system refuses to make one there.
        LinkRefused => "link_refused",
        /// It's a link that leads around in a circle.
        LinkLoop => "link_loop",
        /// It's damaged inside its archive, or the archive breaks off before it.
        DamagedInArchive => "damaged_in_archive",
        /// The folder it was headed for went, or isn't a folder now: a Retry found it so.
        FolderGone => "folder_gone",
        /// Anything else, a reason only a newer version knows included.
        Other => "other",
    }
}

impl NotTransferredReason {
    /// Whether trying the same again can end another way. ❌ Not for a name the destination refuses, a
    /// link that goes in circles, or bytes that are damaged in their archive.
    pub fn retry_may_help(self) -> bool {
        match self {
            Self::NameTooLong | Self::NameRefused | Self::LinkLoop | Self::DamagedInArchive => false,
            Self::SourceGone
            | Self::SourceDamaged
            | Self::PermissionDenied
            | Self::Locked
            | Self::InUse
            | Self::PlaceTaken
            | Self::CantTellIfSameFile
            | Self::SourceChanged
            | Self::InColdStorage
            | Self::LinkRefused
            | Self::FolderGone
            | Self::Other => true,
        }
    }
}

/// What a copy or move couldn't transfer, as the log keeps it: it did the rest.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LoggedNotTransferred {
    /// How many files these are, the ones `items` has no room for included. At least so many, where an
    /// item holds what nobody counted. 0 when it's only not sure of something.
    pub files: u64,
    /// The first ones, in the order they failed.
    pub items: Vec<LoggedNotTransferredItem>,
    /// What nobody can tell about: it may be at its place or not. In no count and no item row, so an undo
    /// never touches it and names it instead.
    pub not_sure: Vec<LoggedNotSureItem>,
}

/// One item that stayed where it was.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LoggedNotTransferredItem {
    /// Where it is, on the operation's source.
    pub path: String,
    /// Whether it's a folder, none of which was transferred.
    pub is_folder: bool,
    /// How many files it is.
    pub files: u64,
    /// It's a folder that holds what nobody counted, so `files` isn't what it holds.
    pub holds_uncounted: bool,
    /// Why it stayed.
    pub reason: NotTransferredReason,
    /// What it was to replace still stands at the destination.
    pub original_stands: bool,
}

/// One item that may or may not have been transferred.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LoggedNotSureItem {
    /// Where it was on the source.
    pub path: String,
    /// Whether it's a folder.
    pub is_folder: bool,
    /// Where at the destination it may be.
    pub place: String,
}
