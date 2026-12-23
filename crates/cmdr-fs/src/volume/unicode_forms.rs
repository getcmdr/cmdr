//! What a volume can say about two names that differ only in Unicode form.

/// What two names that differ only in Unicode form (`café` composed and decomposed,
/// [`differ_only_in_form`](crate::name_fold::differ_only_in_form)) are in one directory:
/// [`Volume::unicode_forms`](super::Volume::unicode_forms).
///
/// The listing engine reads it when a change names a row another way than the row is spelled.
/// Merging two real files into one row hides one of them; showing one file as two rows gets the
/// only copy deleted as a "duplicate". ❗ So a volume claims [`Self::OneName`] or
/// [`Self::TwoNames`] only for what was tried on it, and anything else is [`Self::CantTell`],
/// which costs a re-read of the folder and is never wrong. The evidence per filesystem:
/// `crates/cmdr-fs/DETAILS.md` § "Two Unicode forms of one name".
///
/// Not [`matches_names_in_any_unicode_form`](super::Volume::matches_names_in_any_unicode_form),
/// which a write guard reads for a whole volume to skip a listing: this is per directory, since the
/// local root volume lists folders on other filesystems (an SMB mount under `/Volumes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnicodeForms {
    /// One name: the directory can't hold both, for every pair `differ_only_in_form` finds.
    OneName,
    /// A lookup finds an entry by either form for MOST pairs, yet the directory can hold two
    /// entries: written by another machine (an SMB server and an exFAT stick store bytes), or a
    /// pair the driver doesn't fold (`ậ` with its marks swapped, `Ω` the ohm sign). Two spellings
    /// that reach the same node (`FileEntry::node_id`) are one file; nothing else is proven.
    FoundByEither,
    /// Two names, always: the volume matches a name's exact bytes.
    TwoNames,
    /// Nobody knows: a server's filesystem decides, or it was never tried.
    CantTell,
}
