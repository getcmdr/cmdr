//! A compress whose archive Cmdr couldn't open afterwards: the question it asks before it packs,
//! the answer, and what its completion says (`unopenable_archive.rs`, `archive_edit/DETAILS.md`
//! § "An archive Cmdr couldn't open").

use serde::{Deserialize, Serialize};

use super::{ArchiveReadLimit, WriteOperationType};

/// A compress found that Cmdr couldn't open its archive afterwards, though another
/// app may, and asks whether to make it all the same. It asks before it packs
/// anything. (A file whose tags appeared since that check can bring the same
/// question later, partway through.)
///
/// The compress parks until `answer_unopenable_archive` says
/// [`UnopenableArchiveAnswer`], or a cancel ends it. An agent's compress never
/// asks: it stops with `ArchiveTooBigToOpen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteUnopenableArchiveEvent {
    pub operation_id: String,
    pub operation_type: WriteOperationType,
    /// The archive the compress would make.
    pub archive_path: String,
    /// Which of the reader's limits the archive runs into, and that limit, in
    /// items or bytes.
    pub limit: ArchiveReadLimit,
    pub max: u64,
    /// The same items would make a zip that Cmdr can open, so
    /// [`UnopenableArchiveAnswer::MakeZip`] is on offer.
    pub can_make_zip: bool,
    /// The compress was asked to move its originals into the archive. They stay
    /// where they are if the archive is made anyway, since Cmdr can't read it back
    /// in full to check it.
    pub originals_stay: bool,
}

/// The person's answer to a [`WriteUnopenableArchiveEvent`]. A no is the ordinary
/// cancel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum UnopenableArchiveAnswer {
    /// Make the archive as asked, for another app to open.
    MakeAnyway,
    /// Make a zip of the same items instead, beside where the 7z would have gone,
    /// under a free name. Only when the question offered it.
    MakeZip,
}

/// What the backend did with a [`UnopenableArchiveAnswer`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum UnopenableArchiveAnswerOutcome {
    /// The compress was waiting on this question and carries on with the answer.
    Answered,
    /// The operation is live but isn't asking this: somebody answered first, a
    /// cancel took the question away, or it never offered a zip.
    NotAsking,
    /// Nothing is registered under this operation id.
    UnknownOperation,
}

/// How a compress that asked about its archive went on, for its completion to say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AskedAboutArchive {
    /// It made the archive as asked. Cmdr can't open it, and a compress that
    /// was to move its originals left them where they are.
    MadeAnyway,
    /// It made this zip instead, which Cmdr can open.
    MadeZip {
        /// The zip's full path.
        path: String,
    },
}
