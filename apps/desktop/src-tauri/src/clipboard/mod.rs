//! Clipboard file operations for copy/cut/paste workflows.
//!
//! macOS exposes three free functions backed by NSPasteboard (`pasteboard`)
//! in prod and by an in-process store (`mock`) under the `playwright-e2e`
//! Cargo feature. Both impls share the same `store` module so a runtime
//! `CMDR_CLIPBOARD_BACKEND=mock` env opt-out in the prod path delegates to
//! the same data the mock module reads. See `CLAUDE.md` for the rationale.

#[cfg(target_os = "macos")]
mod store;

/// Payload picking, markdown sniffing, and content mapping. Compiled for both
/// the prod and E2E backends (both feed it an already-read `ClipboardData`).
#[cfg(target_os = "macos")]
mod payload;

#[cfg(all(target_os = "macos", not(feature = "playwright-e2e")))]
mod pasteboard;

#[cfg(all(target_os = "macos", feature = "playwright-e2e"))]
mod mock;

// How each OS reaches its clipboard: the pasteboard reads and writes the commands go through.
pub(crate) mod platform;
mod state;

// Which files of a pending cut Cmdr itself moved or deleted since.
mod left_places;
// Whether the clipboard's text is only the paths beside copied files.
pub(crate) mod own_files;

// Files on a server or a phone, in a clipboard format of Cmdr's own.
pub(crate) mod remote;

// A paste-as-move of files the clipboard marks cut, followed to the move's end.
pub(crate) mod cut_paste;

pub use state::{MoveDoubt, clear_cut_state, get_cut_state, set_cut_state};
pub(crate) use state::{
    ReadAgain, changes, cut_waits, doubt_about_entry, entry_is_asked_about, entry_is_known, entry_is_unsure,
    first_try_of_entry, hand_entry_on, held_cut, left_the_entry, note_first_try_of_cut, note_first_try_of_entry,
    set_entry, use_up_entry,
};

#[cfg(test)]
pub(crate) use state::{
    end_handed_over, end_shrunk, entry_rewritten, forget_as_a_restart_does, keep_ended_cut, leave_cut,
};

/// Whether files go on the clipboard to be copied or moved on paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClipboardIntent {
    /// Ctrl+C / ⌘C: a paste copies them.
    Copy,
    /// Ctrl+X / ⌘X: a paste moves them. Windows marks the clipboard so (`Preferred DropEffect`);
    /// macOS keeps the mark in Cmdr (`state.rs`), since Finder's pasteboard has none.
    Cut,
}

/// Which write to the clipboard something came from or went in with, where the OS counts them: a count
/// that moved on means somebody wrote since, the same files included. `None` where it can't tell: files
/// on Windows, whose own cut mark says it, and Linux.
pub(crate) type WriteCount = Option<isize>;

/// An entry of files on a server or a phone (`remote.rs`), as the clipboard held it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HeldEntry {
    pub(crate) bytes: Vec<u8>,
    pub(crate) write_count: WriteCount,
}

/// The files on the clipboard, as native paths, and whether the CLIPBOARD marks them cut (an
/// Explorer Ctrl+X). Only Windows has such a mark; macOS and Linux always answer `false`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ClipboardFiles {
    pub(crate) paths: Vec<std::path::PathBuf>,
    pub(crate) marked_cut: bool,
    pub(crate) write_count: WriteCount,
}

/// What a paste-as-move left of a cut of local files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CutLeft {
    /// The move took every file.
    UsedUp,
    /// It stopped early or left some out: the ones still in their place, in the cut's order. Can be
    /// empty.
    Files(Vec<std::path::PathBuf>),
}

/// Called once what a move left of a cut is on the clipboard, and `state.rs` knows it as the waiting cut.
/// ❗ Never when the clipboard had moved on.
pub(crate) type RestIsOn = Box<dyn FnOnce() + Send>;

/// Why files couldn't go on, or come off, the clipboard. The frontend words each from the
/// catalog; `detail` is for the log only.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ClipboardFilesError {
    /// Nothing to put on it: no rows, or a row with no path on this computer (a phone's, a
    /// server's), which refuses the whole set.
    NothingToCopy,
    /// A path whose plain form names a different file or none (Windows: past 259 characters, a
    /// name ending in a dot or space, a device name like `CON`). Other apps read `CF_HDROP` as
    /// plain paths, so the whole set stays off the clipboard.
    NoPlainPath {
        /// The path, for the toast to name.
        path: String,
    },
    /// A path another app put on the clipboard that names no file for certain (Windows: `C:\x\a.`
    /// is `C:\x\a` to Win32, `C:\x\CON` a device, `C:foo` a drive's current folder), so the paste
    /// takes none of the set rather than the wrong file or a silent subset.
    UnreadablePath {
        /// The path as the clipboard held it, for the toast to name.
        path: String,
    },
    /// The files' server or phone isn't connected, or Cmdr doesn't know it: a paste of an entry
    /// (`remote.rs`), or a copy out of search results whose phone was unplugged.
    SourceNotConnected {
        /// What the switcher calls it, or `None` for one Cmdr doesn't know.
        name: Option<String>,
    },
    /// Cmdr's own format holds something this build can't read, or names a place its files don't
    /// come from: another version, another Cmdr's entry, or one some other app made up.
    UnreadableEntry,
    /// More files on a server or a phone than one entry holds (`remote::MAX_ENTRY_BYTES`).
    TooMany,
    /// Another app held the clipboard open through every retry, or didn't answer in time.
    #[allow(
        dead_code,
        reason = "macOS' pasteboard never answers so: Windows' is a lock another app holds, and Linux' is another app's to answer"
    )]
    Busy,
    /// Files on the clipboard aren't supported on this OS yet.
    #[allow(
        dead_code,
        reason = "made by Linux's arm only, the one OS with no file clipboard yet"
    )]
    NotSupported,
    /// The OS refused for a reason it named.
    Unexpected {
        /// The OS's words, for the log.
        detail: String,
    },
}

/// The kind of clipboard content pasted as a file. Drives the paste toast's
/// noun (text / image / PDF); the filename's extension carries the finer detail
/// (`.md` / `.txt` / `.png` / `.jpg` / `.pdf`). Ungated so the Linux command
/// stub can name it in its signature.
#[cfg_attr(
    not(target_os = "macos"),
    allow(
        dead_code,
        reason = "constructed only by the macOS paste path; Linux keeps the type for the stub command's wire signature"
    )
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PastedKind {
    Text,
    Image,
    Pdf,
}

/// Result of pasting clipboard content as a file: the created file's name and
/// its content kind. At the command boundary, `Option<PastedClipboardFile>`'s
/// `None` is the typed "nothing pasteable" no-op (not an error).
#[derive(Clone, Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PastedClipboardFile {
    pub name: String,
    pub kind: PastedKind,
}

/// What `paste_clipboard_as_file` answers within its reply deadline. A refusal
/// inside the deadline is the command's `Err(MutationError)`. Same contract as
/// `MutationReply` (`crates/cmdr-operations/src/mutation_reply.rs`), with the created
/// file riding along.
#[cfg_attr(
    not(target_os = "macos"),
    allow(
        dead_code,
        reason = "Linux keeps the reply type for its unsupported clipboard command's wire signature"
    )
)]
#[derive(Clone, Debug, serde::Serialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PasteClipboardReply {
    /// It ended in time: the file it created, or `None` for nothing pasteable.
    Done {
        /// The created file.
        file: Option<PastedClipboardFile>,
    },
    /// The write is still running; a [`ClipboardPasteSettled`] with this id follows.
    StillRunning {
        /// Names this one paste on the settle event.
        pending_id: String,
    },
}

/// `clipboard-paste-settled`: how a paste that answered `StillRunning` ended.
/// Broadcast; the waiting caller picks its own by `pending_id`.
#[derive(Clone, Debug, serde::Serialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardPasteSettled {
    /// The id the `StillRunning` reply carried.
    pub pending_id: String,
    /// How it ended.
    pub outcome: ClipboardPasteOutcome,
}

/// How a paste that outlived its deadline ended.
#[cfg_attr(
    not(target_os = "macos"),
    allow(
        dead_code,
        reason = "the clipboard settle event is shared across platforms but emitted only on macOS"
    )
)]
#[derive(Clone, Debug, serde::Serialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ClipboardPasteOutcome {
    /// It landed as `file`.
    Landed {
        /// The created file.
        file: Option<PastedClipboardFile>,
    },
    /// It didn't, for this reason: the same refusal an in-time reply carries.
    Refused {
        /// Why.
        error: cmdr_operations::MutationError,
    },
}

#[cfg(target_os = "macos")]
pub use payload::{ClipboardPayload, payload_to_content, pick_clipboard_payload};
/// The raw flavors `pick_clipboard_payload` reads; a drop of bare image bytes builds
/// one too (`drop_in/macos.rs`).
#[cfg(target_os = "macos")]
pub(crate) use store::ClipboardData;

// Paste clipboard content as a file: the payload goes through the engine's numbered-create instant op.
#[cfg(target_os = "macos")]
mod paste_file;
#[cfg(target_os = "macos")]
pub(crate) use paste_file::write_payload_replying;

#[cfg(all(target_os = "macos", not(feature = "playwright-e2e")))]
pub use pasteboard::{
    clear_clipboard, clipboard_write_count, read_file_urls_from_clipboard, read_pasteboard_data,
    read_remote_entry_from_clipboard, read_text_from_clipboard, write_file_urls_to_clipboard,
    write_remote_entry_to_clipboard,
};

#[cfg(all(target_os = "macos", feature = "playwright-e2e"))]
pub use mock::{
    clear_clipboard, clipboard_write_count, read_file_urls_from_clipboard, read_pasteboard_data,
    read_remote_entry_from_clipboard, read_text_from_clipboard, write_file_urls_to_clipboard,
    write_remote_entry_to_clipboard, write_text_to_clipboard,
};
