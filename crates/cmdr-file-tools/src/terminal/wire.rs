//! What the "Open terminal here" commands answer with (`mod.rs`).
//!
//! Types and nothing else, on every OS though only macOS and Windows have the feature: the app
//! exports `bindings.ts` from any of them (`apps/desktop/src-tauri/src/ipc_stand_ins_test.rs`).

/// What `open_terminal_here` did, so the frontend acts on a variant rather than
/// reading a sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum OpenTerminalOutcome {
    /// The chosen terminal was launched at the folder.
    Opened,
    /// The chosen app isn't installed anymore, so the OS's fallback terminal opened
    /// instead (Terminal on macOS, the first installed of the table's default order
    /// on Windows). The frontend says so and resets the setting.
    AppMissingOpenedTerminalInstead,
    /// The pane isn't on a path a shell can `cd` into (MTP, ADB, a share whose
    /// mount went away), so nothing was launched.
    NotALocalPath,
    /// Windows: the folder has no plain spelling a process's working directory takes
    /// as this same folder (past 259 characters, a name ending in a dot or space, a
    /// device name like `CON`), so nothing was launched.
    NoPlainPath,
    /// Windows: Command Prompt can't start in a network folder (`\\server\share`): it says
    /// "UNC paths are not supported" and starts in the Windows folder instead. So nothing was
    /// launched; PowerShell and Windows Terminal take the folder.
    CommandPromptCantOpenNetworkFolder,
}

/// Why `open_terminal_here` couldn't answer at all. Distinct from
/// [`OpenTerminalOutcome`], which reports things that DID happen.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type, thiserror::Error)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
pub enum OpenTerminalError {
    /// The launch couldn't be started (`open` on macOS, `CreateProcessW` on
    /// Windows). Carries the OS error code where there is one, so nothing has to read
    /// the message.
    #[error("launch refused (errno {errno:?})")]
    LaunchRefused { errno: Option<i32> },
    /// The launch didn't finish inside the command's deadline.
    #[error("timed out")]
    TimedOut,
}

/// One installed terminal, as the settings dropdown needs it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
pub struct TerminalApp {
    /// Exactly what goes into the setting: a table id for a known terminal, an
    /// absolute path for a custom pick.
    pub id: String,
    pub display_name: String,
    /// The app's icon as a data URL. Absent when the app carries no readable icon.
    pub icon: Option<String>,
    /// Whether the app is running right now. The first-use picker prefers a
    /// running terminal when exactly one is. Always `false` on Windows, where the
    /// signal means nothing (`platform/windows.rs` says why).
    pub is_running: bool,
}

/// The terminal apps installed on this machine, plus which one is chosen.
// DEFAULT-OK: an empty list with nothing chosen is what the command's deadline has
// to answer with, and it's honest: "the query didn't finish" carries no claim about
// which terminals exist. The `TimedOut` flag beside it says which case it was.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TerminalAppList {
    /// Installed apps in table order, plus the custom pick last when there is one.
    pub apps: Vec<TerminalApp>,
    /// The id of the currently chosen app, present in `apps`. Absent when the
    /// chosen app has been uninstalled, which is the frontend's cue to reset.
    pub chosen_id: Option<String>,
    /// The id of the app the setting's default (and every fallback) launches on this
    /// machine, present in `apps`: Terminal on macOS, the first installed of Windows
    /// Terminal, PowerShell 7, Windows PowerShell, and Command Prompt on Windows. The
    /// first-use picker and the row's fallback display read it, so neither names an
    /// OS's terminal itself.
    pub default_id: Option<String>,
}
