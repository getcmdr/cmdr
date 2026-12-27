//! The one gate for every path that yields file contents or image-derived text, for both
//! callers: `inspect_file`, `image_facts`, `search_photos`, and `multi_rename`'s media
//! fields. It blocks CONTENTS only: filenames in these folders may still reach a provider.
//!
//! - [`classify`] is pure: path components against the rules. It's the whole check
//!   for a path with no realpath (a phone, a routed path, a stored index path).
//! - [`path_gate`] adds Cmdr's real data dir and the path after following symlinks. It can
//!   block on a hung mount, so it only runs where a deadline can abandon it (`inspect`'s
//!   runner). [`path_gate_within`] brings its own deadline for callers without one.
//! - [`refuse_private_key_text`] catches a key copied somewhere no path rule can see.
//!
//! The rules are `sensitive/rules.rs`; where this OS moved its per-user dirs is
//! `sensitive/platform/`. Why each rule, and which call sites: `DETAILS.md` § The
//! sensitive-content gate.

use crate::from_app::from_app;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use cmdr_grants::NeverKind;
use cmdr_operations::host::Grounds;
use regex::Regex;
use serde::Serialize;

use cmdr_agent_tools::{ContentTool, ProtectedContent};

pub(crate) mod never;
mod physical;
mod platform;
mod rules;

#[allow(unused_imports, reason = "the grant book (G6a) builds the first scope outside tests")]
pub(crate) use never::AppNeverGrantable;
pub(crate) use never::kind_token;

use rules::{Dir, Moved};

/// What a refused row tells the model, so it relays a refusal instead of retrying or
/// guessing at a permission problem.
pub const PROTECTED_NOTE: &str = "Cmdr doesn't hand this file's contents to AI tools. Tell the user; asking again won't change it. The file's name is fine to mention.";

/// Why a file's contents stay home. A token on the wire, so the model can relay it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Protected {
    /// SSH, GPG, cloud, and tool credentials, the OS credential stores, and password managers.
    Credentials,
    /// A browser's profile: cookies, saved passwords, history.
    BrowserData,
    /// Mail, messages, and notes: Apple's Mail, Messages, and Notes, the mail clients each OS
    /// has (Thunderbird, Outlook, Windows Mail, Evolution, Geary, KMail, Claws Mail), the chat
    /// apps (Signal, WhatsApp, Telegram, Slack, Discord, Element, Teams), and macOS Contacts,
    /// Calendar, and Reminders.
    MessageStore,
    /// Cmdr's own data dir: tokens, databases, raw logs.
    CmdrData,
    /// The file's text holds a private key, wherever the file lives.
    PrivateKey,
}

impl Protected {
    /// The same reason in a grant's words. A private key is found by its text, wherever it lies, so by
    /// name alone it's a credential.
    fn never_kind(self) -> NeverKind {
        match self {
            Protected::Credentials | Protected::PrivateKey => NeverKind::Credentials,
            Protected::BrowserData => NeverKind::BrowserData,
            Protected::MessageStore => NeverKind::MessageStore,
            Protected::CmdrData => NeverKind::CmdrData,
        }
    }

    /// A method here rather than a `From` on the log's type: `module-cycles` reads an impl as the
    /// module defining the type it produces, which would weld `security_log` to this file.
    fn log_reason(self) -> ProtectedContent {
        match self {
            Protected::Credentials => ProtectedContent::Credentials,
            Protected::BrowserData => ProtectedContent::BrowserData,
            Protected::MessageStore => ProtectedContent::MessageStore,
            Protected::CmdrData => ProtectedContent::CmdrData,
            Protected::PrivateKey => ProtectedContent::PrivateKey,
        }
    }
}

/// The security log's line for one refusal: the tool and the reason, never the path.
pub fn note_refusal(tool: ContentTool, reason: Protected) {
    (from_app().logs.note_content_refusal)(tool, reason.log_reason());
}

/// Why [`path_gate`] or [`path_gate_within`] said no.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateStop {
    Protected(Protected),
    /// The resolve didn't answer in time (a hung mount). Fails closed: no read.
    TimedOut,
    /// Nothing proves where the path goes, so it fails closed (#1371): text that's no app path
    /// (relative, a `..` name, which only the OS resolves and the agent's path door resolves
    /// first), a local app path with no native spelling, or one whose every ancestor fails to
    /// resolve.
    Unresolved,
}

/// Any component starting with this is a Cmdr data dir: every instance, so a dev build can't
/// read the prod `mcp.token`. A custom `CMDR_DATA_DIR` is [`path_gate`]'s job.
const CMDR_COMPONENT_PREFIX: &str = "com.veszelovszki.cmdr";

/// One component the way every OS's filesystem could mean it: `cmdr_fs::name_fold::fold_name` (NFC, case
/// folding including `ſ`, `ß`, and `ς`, and without the code points HFS+ ignores: `.g\u{200C}it` opens `.git`
/// there, CVE-2014-9390), then the spellings Win32 opens as the same name. `AppData.` and `AppData ` open
/// `AppData`, and `id_rsa::$DATA` or `id_rsa:x` reads a stream of `id_rsa`. Folding them on every OS only
/// over-refuses, and a Windows share reached from a Mac needs it. The per-entry landing check is by name,
/// unresolved, so only the fold can see through a spelling.
///
/// ONE folding for every protected-name comparison: the grant scopes (`cmdr-grants`) fold through the same function.
fn fold(component: &str) -> String {
    let folded = cmdr_fs::name_fold::fold_name(component).into_owned();
    let name = folded.split(':').next().unwrap_or_default();
    let name = name.trim_end_matches(['.', ' ']);
    match name.is_empty() {
        true => folded,
        false => name.to_string(),
    }
}

/// A path's components, folded, with `.` gone and `..` applied. Splits on `\` as well as `/`:
/// an archive entry or an SMB path can carry either.
fn folded_components(path: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for component in path.split(['/', '\\']) {
        match component {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(fold(other)),
        }
    }
    parts
}

fn folded_dirs(dirs: &[(Dir, PathBuf)]) -> Vec<Moved> {
    dirs.iter()
        .map(|(dir, path)| (*dir, folded_components(&path.to_string_lossy())))
        .collect()
}

/// The per-user dirs this process's environment moved, read once: the environment doesn't
/// change under a running app.
static MOVED_DIRS: LazyLock<Vec<(Dir, PathBuf)>> = LazyLock::new(platform::moved_dirs);
static MOVED: LazyLock<Vec<Moved>> = LazyLock::new(|| folded_dirs(&MOVED_DIRS));

/// Which rule protects `path`, if any. Pure: no filesystem, so it can't see a symlink.
pub fn classify(path: &str) -> Option<Protected> {
    classify_on(path, &MOVED)
}

/// [`classify`] for a host that keeps its per-user dirs at `moved`.
fn classify_on(path: &str, moved: &[Moved]) -> Option<Protected> {
    let parts = folded_components(path);
    if parts.iter().any(|part| part.starts_with(CMDR_COMPONENT_PREFIX)) {
        return Some(Protected::CmdrData);
    }
    rules::protecting(&parts, moved)
}

/// Whether `path` is `dir` or sits under it, comparing folded components.
fn is_under(path: &str, dir: &str) -> bool {
    let dir = folded_components(dir);
    !dir.is_empty() && folded_components(path).starts_with(&dir)
}

/// Whether `dir` is a disk's root, which protects every place, other disks and phones too: what tools no launch
/// connected hand in (`from_app.rs`). ❌ Not a case for [`is_under`]: a root has no component to compare.
fn is_whole_disk(dir: &Path) -> bool {
    dir.has_root() && dir.parent().is_none()
}

/// `path` with symlinks followed: the longest prefix that exists, resolved, plus the rest.
/// A prefix is what makes `~/link.zip/inner` and `~/link-to-ssh/gone.txt` resolve at all.
/// Blocking. `path` is native and holds no `..` (a typed app path's `to_native`, or a host
/// dir), so each name it peels is a real name.
fn resolve_existing(path: &Path) -> Option<PathBuf> {
    resolve_existing_parts(path).map(|(full, _)| full)
}

/// [`resolve_existing`], and the existing part it resolved (the node a place's identity names).
fn resolve_existing_parts(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut rest = Vec::new();
    for ancestor in path.ancestors() {
        if let Ok(real) = std::fs::canonicalize(ancestor) {
            let full = rest.iter().rev().fold(real.clone(), |joined, part| joined.join(part));
            return Some((full, real));
        }
        rest.push(ancestor.file_name()?.to_os_string());
    }
    None
}

/// Whether contents of `path` (app text) may be read. Checks the rules and Cmdr's data dir on
/// the path as given and again after following symlinks; ❗ every branch that can't tell where
/// a local path goes refuses ([`GateStop::Unresolved`]). Blocking: run it under a deadline.
pub(crate) fn path_gate(path: &str) -> Result<(), GateStop> {
    gate_against(path, (from_app().data_dir_place)().as_deref())
}

/// [`path_gate`] on the path as given, following no link: the rules plus Cmdr's real data dir.
/// Pure, for a caller that may not touch the volume (a DB-only read on a turn Cmdr started).
pub fn names_gate(path: &str) -> Result<(), Protected> {
    check_rules(path, (from_app().data_dir_place)().as_deref(), &MOVED)
}

/// The same rules for a home that isn't this machine's: no data folder of Cmdr's, and none of this machine's moved
/// per-user dirs.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn rules_gate(path: &str) -> Result<(), Protected> {
    check_rules(path, None, &[])
}

fn gate_against(path: &str, data_dir: Option<&Path>) -> Result<(), GateStop> {
    gate_on(path, data_dir, &MOVED_DIRS)
}

/// How far the realpath check reaches a path.
enum Reach {
    /// A phone, a server, or a routed scheme: it has no realpath, so its components are the
    /// whole check.
    ComponentsOnly,
    /// A place on this computer's disks, as its native path.
    Native(PathBuf),
    /// Nothing proves where it goes: refused.
    Unresolved,
}

/// `path`'s [`Reach`]: app text read through `app_text::parse` and crossed down at
/// `to_native`, ❌ never through a `std::path` value of the text, which would hand a live
/// escape to `canonicalize` as literal text and miss the file.
fn reach(path: &str) -> Reach {
    if crate::is_virtual_path(path) {
        return Reach::ComponentsOnly;
    }
    match cmdr_fs::app_path::app_text::native(path) {
        Some(native) => Reach::Native(native),
        None => Reach::Unresolved,
    }
}

/// The gate for a host whose data dir and moved per-user dirs are these.
fn gate_on(path: &str, data_dir: Option<&Path>, moved: &[(Dir, PathBuf)]) -> Result<(), GateStop> {
    check_rules(path, data_dir, &folded_dirs(moved)).map_err(GateStop::Protected)?;
    match reach(path) {
        Reach::ComponentsOnly => Ok(()),
        Reach::Native(native) => {
            let real = resolve_existing(&native).ok_or(GateStop::Unresolved)?;
            check_resolved(&real, data_dir, moved).map_err(GateStop::Protected)
        }
        Reach::Unresolved => Err(GateStop::Unresolved),
    }
}

/// [`path_gate`] with the links already followed by the caller, as far as it may follow
/// them (the card's own resolve never enters a share: `about/place.rs`). The rules run on
/// `path` as given and again on `real`. Blocking only for the host's own dirs' realpath.
pub fn resolved_gate(path: &str, real: &Path) -> Result<(), Protected> {
    let data_dir = (from_app().data_dir_place)();
    check_rules(path, data_dir.as_deref(), &MOVED)?;
    check_resolved(real, data_dir.as_deref(), &MOVED_DIRS)
}

/// The rules on a resolved path, against the host's dirs resolved too.
fn check_resolved(real: &Path, data_dir: Option<&Path>, moved: &[(Dir, PathBuf)]) -> Result<(), Protected> {
    let real = real.to_string_lossy();
    check_rules(&real, data_dir, &folded_dirs(moved))?;
    // The host's dirs resolved too: `/tmp` and `/var` are links on a Mac, so a resolved path
    // never sits under the name a custom `CMDR_DATA_DIR` or `XDG_CONFIG_HOME` gives its dir.
    let real_data_dir = data_dir.and_then(resolve_existing);
    let real_moved: Vec<(Dir, PathBuf)> = moved
        .iter()
        .filter_map(|(dir, path)| Some((*dir, resolve_existing(path)?)))
        .collect();
    check_rules(&real, real_data_dir.as_deref(), &folded_dirs(&real_moved))
}

/// What makes the place `path` names (app text) one no grant ever covers, or `None`: THE one definition of
/// "never grantable", by name alone, so the answer can't depend on what's there. Everything the read
/// rules protect, Cmdr's data dir, and other apps' containers.
///
/// Two callers, one list: a grant's scope reads it whole ([`never::AppNeverGrantable`]), and every content and write
/// gate reads it through [`check_rules`].
fn never_grantable(path: &str, data_dir: Option<&Path>, moved: &[Moved]) -> Option<NeverKind> {
    if let Some(reason) = classify_on(path, moved) {
        return Some(reason.never_kind());
    }
    if data_dir.is_some_and(|dir| is_whole_disk(dir) || is_under(path, &dir.to_string_lossy())) {
        return Some(NeverKind::CmdrData);
    }
    rules::app_container(&folded_components(path)).then_some(NeverKind::AppContainer)
}

/// The gates' reading of [`never_grantable`]: every kind refuses but an app's container, which only
/// a grant leaves out. A person confirms what Ask Cmdr does there, and a grant has nobody to ask.
fn check_rules(path: &str, data_dir: Option<&Path>, moved: &[Moved]) -> Result<(), Protected> {
    match never_grantable(path, data_dir, moved) {
        None | Some(NeverKind::AppContainer) => Ok(()),
        Some(NeverKind::Credentials) => Err(Protected::Credentials),
        Some(NeverKind::BrowserData) => Err(Protected::BrowserData),
        Some(NeverKind::MessageStore) => Err(Protected::MessageStore),
        Some(NeverKind::CmdrData) => Err(Protected::CmdrData),
    }
}

/// [`path_gate`] for a caller with no deadline of its own: the rules run here, the resolve on a
/// thread that's abandoned at `budget` if a hung mount holds it.
pub(crate) fn path_gate_within(path: &str, budget: Duration) -> Result<(), GateStop> {
    if let Some(reason) = classify(path) {
        return Err(GateStop::Protected(reason));
    }
    let (send, answer) = channel();
    let owned = path.to_string();
    let spawned = std::thread::Builder::new()
        .name("sensitive-path-gate".into())
        .spawn(move || {
            // The receiver is gone when the deadline passed first; nobody needs the answer then.
            let _ = send.send(path_gate(&owned));
        });
    if spawned.is_err() {
        return Err(GateStop::TimedOut);
    }
    match answer.recv_timeout(budget) {
        Ok(result) => result,

        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => Err(GateStop::TimedOut),
    }
}

/// Why [`write_target_gate`] refuses a place for a NEW entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteStop {
    /// A place the read rules protect (credentials, a browser profile, a message store, Cmdr's own
    /// data): an entry there can block a key, or jam Cmdr.
    Protected(Protected),
    /// A place a program starts from by itself, or a repository's hooks: an entry there is code
    /// that runs later, outside Cmdr.
    Autostart,
    /// Nothing proves where the place is (a hung mount, no native spelling): fails closed.
    Unchecked,
}

/// Whether a NEW entry may be made at `path` (app text: the parent joined with the entry's name).
/// The read rules ([`Protected`]: credentials and Cmdr's data, links followed) plus the autostart
/// places ([`rules::autostart`]). Blocking, because it follows links: [`write_target_gate_within`]
/// brings a deadline.
pub(crate) fn write_target_gate(path: &str) -> Result<(), WriteStop> {
    write_gate_on(path, (from_app().data_dir_place)().as_deref(), &MOVED_DIRS)
}

fn write_gate_on(path: &str, data_dir: Option<&Path>, moved: &[(Dir, PathBuf)]) -> Result<(), WriteStop> {
    let folded = folded_dirs(moved);
    check_rules(path, data_dir, &folded).map_err(WriteStop::Protected)?;
    check_autostart(path, &folded)?;
    match reach(path) {
        Reach::ComponentsOnly => Ok(()),
        Reach::Native(native) => {
            let real = resolve_existing(&native).ok_or(WriteStop::Unchecked)?;
            check_resolved(&real, data_dir, moved).map_err(WriteStop::Protected)?;
            let real = real.to_string_lossy();
            let real_moved: Vec<(Dir, PathBuf)> = moved
                .iter()
                .filter_map(|(dir, path)| Some((*dir, resolve_existing(path)?)))
                .collect();
            check_autostart(&real, &[folded.clone(), folded_dirs(&real_moved)].concat())
        }
        Reach::Unresolved => Err(WriteStop::Unchecked),
    }
}

fn check_autostart(path: &str, moved: &[Moved]) -> Result<(), WriteStop> {
    match rules::autostart(&folded_components(path), moved) {
        true => Err(WriteStop::Autostart),
        false => Ok(()),
    }
}

/// [`write_target_gate`] for a caller with no deadline of its own: the resolve runs on a thread
/// that's abandoned at `budget` if a hung mount holds it, which fails closed.
pub(crate) fn write_target_gate_within(path: &str, budget: Duration) -> Result<(), WriteStop> {
    let (send, answer) = channel();
    let owned = path.to_string();
    let spawned = std::thread::Builder::new()
        .name("sensitive-write-gate".into())
        .spawn(move || {
            let _ = send.send(write_target_gate(&owned));
        });
    if spawned.is_err() {
        return Err(WriteStop::Unchecked);
    }
    match answer.recv_timeout(budget) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => Err(WriteStop::Unchecked),
    }
}

/// Whether the item at `path` (app text) may be copied, moved, trashed, compressed, or renamed.
/// The read gate's rules on the path as given and after following every link, the item's own last
/// name included: a link into credentials is a way to them, and a copy of a key is a read by
/// another name. An autostart place isn't protected here: taking an entry OUT of one disables it,
/// and only a new entry there is code that runs later ([`write_target_gate`]).
pub(crate) fn write_source_gate_within(path: &str, budget: Duration) -> Result<(), WriteStop> {
    path_gate_within(path, budget).map_err(source_stop)
}

/// A read gate's stop as a source's: a hung resolve and a path nothing places both fail closed.
fn source_stop(stop: GateStop) -> WriteStop {
    match stop {
        GateStop::Protected(reason) => WriteStop::Protected(reason),
        GateStop::TimedOut | GateStop::Unresolved => WriteStop::Unchecked,
    }
}

#[cfg(all(test, unix))]
fn write_source_gate_on(path: &str, data_dir: Option<&Path>, moved: &[(Dir, PathBuf)]) -> Result<(), WriteStop> {
    gate_on(path, data_dir, moved).map_err(source_stop)
}

/// What protected ground sits UNDER a path: a move, a trash, or a rename of it takes that ground
/// along, and a folder landing at it merges into it. The rules are anchored (`Library/Application
/// Support/Google/Chrome`), so moving the anchor's parent strips the name that protected them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holds {
    /// Cmdr's real data dir: no agent moves, trashes, or renames it, whoever agrees.
    CmdrData,
    /// Credentials, a browser profile, or a message store.
    Protected(Protected),
    /// A place a program starts from by itself.
    Autostart,
}

/// Every kind of protected ground that could sit under `path` (app text), on the path as given
/// and after following every link: Cmdr's data first, then private data, then autostart. Blocking,
/// because it follows links: [`holds_within`] brings a deadline.
pub(crate) fn holds(path: &str) -> Result<Vec<Holds>, WriteStop> {
    holds_on(path, (from_app().data_dir_place)().as_deref(), &MOVED_DIRS)
}

/// `CmdrData` only where the REAL data dir sits under the path (`above_data`): a folder that only
/// matches the data dir's anchors (a Unity project's `Library` cache, an old Mac's `Library` copied
/// to the Desktop) holds no Cmdr data a refusal could truthfully name. Cmdr data that really sits
/// inside such a folder is still found by name, entry by entry (the leave-out and the rename walk).
fn holds_on(path: &str, data_dir: Option<&Path>, moved: &[(Dir, PathBuf)]) -> Result<Vec<Holds>, WriteStop> {
    let folded = folded_dirs(moved);
    let judge = |text: &str, data_dir: Option<&Path>| -> Vec<Holds> {
        let parts = folded_components(text);
        let data_parts = data_dir.map(|dir| folded_components(&dir.to_string_lossy()));
        let above_data = data_dir.is_some_and(is_whole_disk)
            || data_parts
                .as_ref()
                .is_some_and(|data| !parts.is_empty() && data.starts_with(&parts));
        let mut found = Vec::new();
        if above_data {
            found.push(Holds::CmdrData);
        }
        if let Some(reason) = rules::protected_under(&parts, &folded) {
            found.push(Holds::Protected(reason));
        }
        if rules::autostart_under(&parts, &folded) {
            found.push(Holds::Autostart);
        }
        found
    };
    let mut found = judge(path, data_dir);
    match reach(path) {
        Reach::ComponentsOnly => Ok(found),
        Reach::Native(native) => {
            let real = resolve_existing(&native).ok_or(WriteStop::Unchecked)?;
            let real_data = data_dir.and_then(resolve_existing);
            for held in judge(&real.to_string_lossy(), real_data.as_deref().or(data_dir)) {
                if !found.contains(&held) {
                    found.push(held);
                }
            }
            Ok(found)
        }
        Reach::Unresolved => Err(WriteStop::Unchecked),
    }
}

/// [`holds`] on a thread abandoned at `budget`, failing closed.
pub(crate) fn holds_within(path: &str, budget: Duration) -> Result<Vec<Holds>, WriteStop> {
    let (send, answer) = channel();
    let owned = path.to_string();
    let spawned = std::thread::Builder::new()
        .name("sensitive-holds".into())
        .spawn(move || {
            let _ = send.send(holds(&owned));
        });
    if spawned.is_err() {
        return Err(WriteStop::Unchecked);
    }
    match answer.recv_timeout(budget) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => Err(WriteStop::Unchecked),
    }
}

/// What protected ground the entry at `path` (the source volume's own spelling) is where it sits,
/// so an agent's transfer or compress leaves it out: the read rules and Cmdr's data dir by NAME,
/// on the path as given AND where its folder really is (`sensitive/physical.rs`: a link above an anchored
/// rule hides nothing). Quick (once per folder and file a walk meets), and a link is
/// judged as the link: the engine never follows one inside an agent's tree (one it can't land as a
/// link stays at the source). A folder is protected when what's UNDER it is (`.ssh`, a browser
/// profile), not when only its own name matches a file rule: a `.env` FOLDER is a Python venv,
/// walked as any other.
pub(crate) fn sits_in(path: &str, is_directory: bool) -> Grounds {
    let data_dir = (from_app().data_dir_place)();
    let by_name = sits_in_on(path, is_directory, data_dir.as_deref(), &MOVED);
    // A link above an anchored rule hides what sits under it on the spelling the walk was handed:
    // the entry is judged where its folder really is too (`physical.rs`).
    match physical::of_entry(path) {
        physical::Spelling::Same => by_name,
        physical::Spelling::Real(real) => by_name.with(sits_in_on(&real, is_directory, data_dir.as_deref(), &MOVED)),
        // No rule can read it there: it fails closed, as an entry the rules protect.
        physical::Spelling::NoAppText => by_name.with(PRIVATE),
        // Nobody could look, which the engine waits out or stops at (`Grounds::no_answer`).
        physical::Spelling::Unchecked(why) => by_name.with(why),
    }
}

const PRIVATE: Grounds = Grounds {
    private: true,
    ..Grounds::NONE
};

/// The path a folder is judged by: what sits under it.
fn judged_as(path: &str, is_directory: bool) -> std::borrow::Cow<'_, str> {
    match is_directory {
        true => format!("{}/x", path.trim_end_matches(['/', '\\'])).into(),
        false => path.into(),
    }
}

fn read_grounds(judged: &str, data_dir: Option<&Path>, moved: &[Moved]) -> Grounds {
    match check_rules(judged, data_dir, moved) {
        Ok(()) => Grounds::NONE,
        Err(Protected::CmdrData) => Grounds {
            cmdr_data: true,
            ..Grounds::NONE
        },
        Err(_) => PRIVATE,
    }
}

fn sits_in_on(path: &str, is_directory: bool, data_dir: Option<&Path>, moved: &[Moved]) -> Grounds {
    read_grounds(&judged_as(path, is_directory), data_dir, moved)
}

/// What ground an entry LANDING at `path` (the destination volume's own spelling) would be in, in
/// an agent's copy or move: [`write_target_gate`]'s rules, on the path as given AND where its folder
/// really is (`sensitive/physical.rs`: a destination that is a link into `~/.config` lands its
/// entries there, even in folders not created yet). The engines treat a link already at the
/// destination as a leaf and never merge into it. A folder is judged by what lands UNDER it, like [`sits_in`], so
/// `.git/hooks` is autostart ground while `.git` itself is walked.
pub(crate) fn lands_in(path: &str, is_directory: bool) -> Grounds {
    let data_dir = (from_app().data_dir_place)();
    let by_name = lands_in_on(path, is_directory, data_dir.as_deref(), &MOVED);
    // The same for where it lands: a destination folder that is a link into `~/.config` lands its
    // entries in the place the link leads to (`physical.rs`).
    match physical::of_entry(path) {
        physical::Spelling::Same => by_name,
        physical::Spelling::Real(real) => by_name.with(lands_in_on(&real, is_directory, data_dir.as_deref(), &MOVED)),
        physical::Spelling::NoAppText => by_name.with(PRIVATE),
        physical::Spelling::Unchecked(why) => by_name.with(why),
    }
}

fn lands_in_on(path: &str, is_directory: bool, data_dir: Option<&Path>, moved: &[Moved]) -> Grounds {
    let judged = judged_as(path, is_directory);
    let parts = folded_components(&judged);
    let (os, hooks) = (rules::os_autostart(&parts, moved), rules::repo_hooks(&parts, moved));
    Grounds {
        autostart: os || hooks,
        // Only a repository's hooks run inside what holds them alone; an OS place is read by path.
        repo_hooks: hooks && !os,
        ..read_grounds(&judged, data_dir, moved)
    }
}

/// Where a place physically is: what a write's destination is held to from its plan to its start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Physical {
    /// A place on this computer's disks: the path with every link followed (the longest part that
    /// exists, resolved, plus the rest), and the node that existing part is.
    Disk {
        real: PathBuf,
        node: Option<cmdr_fs::file_identity::FileId>,
    },
    /// A scheme path (a phone, a server): no realpath reaches it, so its text is the identity.
    Named,
}

/// [`Physical`] for `path` (app text). Blocking, because it follows links:
/// [`physical_place_within`] brings a deadline. Fails closed ([`WriteStop::Unchecked`]) for a path
/// nothing proves, as the gates do.
pub(crate) fn physical_place(path: &str) -> Result<Physical, WriteStop> {
    match reach(path) {
        Reach::ComponentsOnly => Ok(Physical::Named),
        Reach::Native(native) => {
            let (real, existing) = resolve_existing_parts(&native).ok_or(WriteStop::Unchecked)?;
            let node = cmdr_fs::file_identity::FileId::at(&existing, cmdr_fs::file_identity::Follow::Links);
            Ok(Physical::Disk { real, node })
        }
        Reach::Unresolved => Err(WriteStop::Unchecked),
    }
}

/// [`physical_place`] on a thread abandoned at `budget`, failing closed.
pub(crate) fn physical_place_within(path: &str, budget: Duration) -> Result<Physical, WriteStop> {
    let (send, answer) = channel();
    let owned = path.to_string();
    let spawned = std::thread::Builder::new()
        .name("sensitive-physical-place".into())
        .spawn(move || {
            let _ = send.send(physical_place(&owned));
        });
    if spawned.is_err() {
        return Err(WriteStop::Unchecked);
    }
    match answer.recv_timeout(budget) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => Err(WriteStop::Unchecked),
    }
}

/// A PEM or PGP private key's armor line, either end. Case-sensitive, as the armor is: prose
/// about "a private key" doesn't trip it. Also fed to the viewer's matcher by `inspect/find.rs`.
pub(crate) const PRIVATE_KEY_PATTERN: &str = r"(?:BEGIN|END)[A-Z0-9 ]*PRIVATE KEY";

static PRIVATE_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(PRIVATE_KEY_PATTERN).expect("the private-key pattern is a constant that compiles"));

/// Refuses text holding a private key's armor line. Run it where text windows, `find` lines,
/// PDF pages, and OCR text form, over MORE than what's handed on: see the callers.
pub fn refuse_private_key_text(text: &str) -> Result<(), Protected> {
    match PRIVATE_KEY.is_match(text) {
        true => Err(Protected::PrivateKey),
        false => Ok(()),
    }
}

#[cfg(test)]
mod locations_tests;
#[cfg(test)]
mod never_tests;
#[cfg(test)]
#[path = "sensitive_tests.rs"]
mod tests;
#[cfg(test)]
mod transfer_gate_tests;
#[cfg(test)]
mod write_target_tests;
