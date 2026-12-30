//! The one door every MCP tool's path input passes, for both callers, before a handler
//! reads it: the dispatch (`registry.rs`'s `execute_tool`) runs [`typed_params`] right after
//! the schema gate, so no handler sees an agent's raw path text.
//!
//! - **Each `..` is the volume's answer**: the text goes through
//!   `AppHost::registry().resolve_typed(…, TypedBy::Agent)`, so `/x/link/../y` names the
//!   place `ls` names, a `..` above a root is `pathOffRoot`, and a volume that can't answer
//!   refuses. Every refusal is a typed tool error (`data.refusal`, [`Refusal::token`]),
//!   ❌ never a silent re-anchor and ❌ never classified by its message.
//! - **A write's place is checked where it really is** ([`Use::WriteTarget`],
//!   [`Use::WriteSource`]): a local path whose PHYSICAL place (links followed, by a
//!   `canonicalize` of its longest existing prefix, a dangling link followed by what it
//!   reads, compared only, ❌ never echoed) sits on
//!   another volume than its text says is `pathLeadsOffVolume`, carrying `resolved`. So a
//!   proposal's own rules (the named volume's root, writable, mount areas) judge the place
//!   the write would land on. A source's last name isn't followed: a trash or a move acts on
//!   the link itself. Reads follow links as the OS does; the content gate
//!   (`sensitive.rs`) realpaths on its own.
//! - **A name holding U+FFFD is checked against its folder** (one listing per such name, only
//!   then): an agent read a name holding an escape in its SHOWN form (every escape as U+FFFD),
//!   so when a sibling's shown name equals the input while its real name differs, the input
//!   can't say which file it means, and refuses typed (`ambiguousName`), even
//!   when a file with the literal name exists.
//! - **Which fields are paths** is [`fields`], per tool; `tests.rs` walks every schema so a
//!   new path-shaped property can't slip past it.
//!
//! Design: `crates/cmdr-fs/DETAILS.md` § "Typed `..`: the volume answers it"; the rules: `DETAILS.md`
//! § "An agent's path".

use crate::from_app::from_app;
use std::borrow::Cow;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppNameBuf, AppPath, AppPathBuf, NotAnAppPath, PathArithmetic, PathFlavor, is_scheme_url};
use cmdr_fs::typed_path::{TypedBy, TypedPathRefusal};
use cmdr_fs::volume::VolumeError;
use serde_json::Value;

use super::ToolError;
use super::refusal_tokens::{self, RefusalToken};
use cmdr_fs::typed_path_host::AppHost;

pub(crate) mod scoped;

/// How a tool uses the place a path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// Read, listed, or shown: links followed as the OS follows them.
    Read,
    /// A folder or archive a write lands IN (a destination, a rename's parent, a selector's
    /// root): its physical place must stay on the volume its text names.
    WriteTarget,
    /// A source a write acts ON (moved, trashed, renamed): its folder's physical place must
    /// stay on its volume; its own last name is the item, a link included.
    WriteSource,
}

/// What kind of value sits at a field.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Slot {
    /// One path string.
    Path(Use),
    /// A scope string: comma-separated paths, `!` marking an exclude. Parts that aren't
    /// absolute (a bare `node_modules`) are patterns and stay as typed.
    Scope,
    /// A path only when the sibling at `key` equals `equals` (`await`'s `value` under
    /// `condition: "path"`).
    PathWhen { key: &'static str, equals: &'static str },
}

/// A path field: a JSON pointer into the params, `*` standing for every array item.
#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub pointer: &'static str,
    slot: Slot,
}

#[cfg(test)]
impl Field {
    /// A path whose own last name is what a write acts on ([`Use::WriteSource`]).
    pub(crate) fn is_an_item(&self) -> bool {
        matches!(self.slot, Slot::Path(Use::WriteSource))
    }

    /// A scope string, not one path.
    pub(crate) fn is_scope(&self) -> bool {
        matches!(self.slot, Slot::Scope)
    }
}

const fn read(pointer: &'static str) -> Field {
    Field {
        pointer,
        slot: Slot::Path(Use::Read),
    }
}

const fn target(pointer: &'static str) -> Field {
    Field {
        pointer,
        slot: Slot::Path(Use::WriteTarget),
    }
}

const fn source(pointer: &'static str) -> Field {
    Field {
        pointer,
        slot: Slot::Path(Use::WriteSource),
    }
}

const fn scope(pointer: &'static str) -> Field {
    Field {
        pointer,
        slot: Slot::Scope,
    }
}

/// The path fields of `tool`'s params. Empty for a tool that takes none.
pub(crate) fn fields(tool: &str) -> &'static [Field] {
    match tool {
        "nav_to_path" | "unlock" | "favorites" | "list_dir" | "about_item" | "folder_importance" | "dialog" => {
            const F: &[Field] = &[read("/path")];
            F
        }
        "compare_folders" | "propose_sync" => {
            const F: &[Field] = &[read("/left/path"), read("/right/path")];
            F
        }
        "find_copies" => {
            const F: &[Field] = &[read("/files/*/path"), read("/scope/*/path")];
            F
        }
        "important_folders" => {
            const F: &[Field] = &[read("/under")];
            F
        }
        "inspect_file" | "image_facts" => {
            const F: &[Field] = &[read("/paths/*")];
            F
        }
        "search" | "ai_search" | "open_search_dialog" => {
            const F: &[Field] = &[scope("/scope")];
            F
        }
        "await" => {
            const F: &[Field] = &[Field {
                pointer: "/value",
                slot: Slot::PathWhen {
                    key: "/condition",
                    equals: "path",
                },
            }];
            F
        }
        "propose_suggestions" => {
            const F: &[Field] = &[
                target("/groups/*/destination/path"),
                target("/groups/*/parent"),
                target("/groups/*/selector/root/path"),
                source("/groups/*/paths/*"),
                source("/groups/*/renames/*/path"),
            ];
            F
        }
        "propose_rename_plan" => {
            const F: &[Field] = &[source("/renames/*/sourcePath")];
            F
        }
        // The crate's own tools declare their path fields by request type, so one it types can't
        // be missed here.
        _ => crate_fields(tool),
    }
}

/// The path fields `cmdr-agent-tools` declares for `tool` (`cmdr_agent_tools::path_fields`), as
/// this door's [`Field`]s. Built once per tool: the crate's lists are tiny and fixed, so the
/// strings they hold live for the process.
fn crate_fields(tool: &str) -> &'static [Field] {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use cmdr_agent_tools::PathUse;

    static CACHE: OnceLock<Mutex<HashMap<String, &'static [Field]>>> = OnceLock::new();
    let declared = cmdr_agent_tools::path_fields(tool);
    if declared.is_empty() {
        return &[];
    }
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache.entry(tool.to_string()).or_insert_with(|| {
        let fields: Vec<Field> = declared
            .iter()
            .map(|field| Field {
                pointer: Box::leak(field.pointer.clone().into_boxed_str()),
                slot: Slot::Path(match field.usage {
                    PathUse::Read => Use::Read,
                    PathUse::WriteTarget => Use::WriteTarget,
                    PathUse::WriteSource => Use::WriteSource,
                }),
            })
            .collect();
        Box::leak(fields.into_boxed_slice())
    })
}

/// Why an agent's path names no place a tool acts on. Typed: a tool error carries
/// [`Self::token`] as `data.refusal`.
#[derive(Debug)]
pub enum Refusal {
    /// The resolver's own refusal (`OffRoot`, `Unanswered`, a relative path, …).
    Typed(TypedPathRefusal),
    /// A write's place leads through a link onto another volume.
    LeadsOffVolume { resolved: AppPathBuf },
    /// A name holding U+FFFD that a sibling SHOWS as while its real name differs: the agent
    /// read both rows as one spelling, so the text can't say which it means.
    AmbiguousName,
}

impl Refusal {
    /// The token an agent branches on.
    pub fn token(&self) -> RefusalToken {
        match self {
            Self::Typed(TypedPathRefusal::Empty) => refusal_tokens::PATH_EMPTY,
            Self::Typed(TypedPathRefusal::NoBase) => refusal_tokens::PATH_RELATIVE,
            Self::Typed(TypedPathRefusal::NotAPath(_) | TypedPathRefusal::NotAName) => refusal_tokens::PATH_NOT_A_PATH,
            Self::Typed(TypedPathRefusal::OffRoot) => refusal_tokens::PATH_OFF_ROOT,
            Self::Typed(TypedPathRefusal::Unanswered(_)) => refusal_tokens::PATH_UNANSWERED,
            Self::LeadsOffVolume { .. } => refusal_tokens::PATH_LEADS_OFF_VOLUME,
            Self::AmbiguousName => refusal_tokens::AMBIGUOUS_NAME,
        }
    }

    /// The tool error for the text at `field`.
    fn into_error(self, field: &str, text: &str) -> ToolError {
        let token = self.token();
        let error = match self {
            Self::Typed(TypedPathRefusal::NoBase) => ToolError::refused(
                token,
                format!("At {field}, '{text}' is a relative path. Send an absolute path, or one starting with ~."),
            ),
            Self::Typed(TypedPathRefusal::OffRoot) => ToolError::refused(
                token,
                format!(
                    "At {field}, '{text}' climbs above its volume's root with '..'. Send a path on the volume, as cmdr://state or a listing shows it."
                ),
            ),
            Self::Typed(TypedPathRefusal::Unanswered(err)) => ToolError::refused(
                token,
                format!(
                    "Couldn't tell where '..' in '{text}' (at {field}) leads: the volume didn't answer ({err}). Retry, or send the folder's own path."
                ),
            )
            .with_internal_code(),
            Self::Typed(why) => ToolError::refused(token, format!("At {field}, '{text}' names no place: {why}.")),
            Self::LeadsOffVolume { resolved } => ToolError::refused(
                token,
                format!(
                    "At {field}, '{text}' leads through a link onto another volume, to {resolved}. Propose that place itself, so the user sees where the change lands.",
                    resolved = resolved.wire(),
                ),
            )
            .fact("resolved", &*resolved.wire()),
            Self::AmbiguousName => ToolError::refused(
                token,
                format!(
                    "At {field}, '{text}' matches a name Cmdr shows with a placeholder character (U+FFFD) for bytes that aren't text, so it can't tell which file you mean. Ask the user to act on it in Cmdr."
                ),
            ),
        };
        error.fact("field", field).fact("path", text)
    }
}

/// `params` with every path field of `tool` resolved, or the first refusal as a typed tool
/// error naming the field. Borrowed unchanged when nothing moved.
///
/// # Errors
///
/// [`Refusal`], as a tool error.
pub async fn typed_params<'p>(tool: &str, params: &'p Value) -> Result<Cow<'p, Value>, ToolError> {
    let fields = fields(tool);
    if fields.is_empty() {
        return Ok(Cow::Borrowed(params));
    }
    typed_params_over(fields, params, &(from_app().volumes.typed_paths)()).await
}

async fn typed_params_over<'p>(
    fields: &[Field],
    params: &'p Value,
    host: &AppHost,
) -> Result<Cow<'p, Value>, ToolError> {
    let mut out = Cow::Borrowed(params);
    for field in fields {
        if let Slot::PathWhen { key, equals } = field.slot
            && params.pointer(key).and_then(Value::as_str) != Some(equals)
        {
            continue;
        }
        for pointer in concrete_pointers(params, field.pointer) {
            let Some(text) = params.pointer(&pointer).and_then(Value::as_str) else {
                continue;
            };
            // An empty value is the handler's to refuse in its own words ("Missing 'path'").
            if text.is_empty() {
                continue;
            }
            let typed = match field.slot {
                Slot::Path(using) => agent_path(text, using, host)
                    .await
                    .map_err(|refusal| refusal.into_error(&pointer, text))?,
                Slot::PathWhen { .. } => agent_path(text, Use::Read, host)
                    .await
                    .map_err(|refusal| refusal.into_error(&pointer, text))?,
                Slot::Scope => typed_scope(text, host, &pointer).await?,
            };
            if typed != text
                && let Some(slot) = out.to_mut().pointer_mut(&pointer)
            {
                *slot = Value::String(typed);
            }
        }
    }
    Ok(out)
}

/// Every pointer `pattern` names in `params`, each `*` expanded over the array there.
pub(crate) fn concrete_pointers(params: &Value, pattern: &str) -> Vec<String> {
    let mut found = vec![String::new()];
    for segment in pattern.split('/').skip(1) {
        let mut next = Vec::new();
        for prefix in found {
            if segment == "*" {
                let len = params.pointer(&prefix).and_then(Value::as_array).map_or(0, Vec::len);
                next.extend((0..len).map(|i| format!("{prefix}/{i}")));
            } else {
                next.push(format!("{prefix}/{segment}"));
            }
        }
        found = next;
    }
    found
}

/// A scope string with each absolute part resolved; patterns and the `!` marks stay. Split and
/// re-spelled by the search parser's own rules (`cmdr_search::query`: quotes, and `\` as this platform reads it), so
/// a `..` can't hide in a quoted or escaped part, and a resolved name holding a `,` reads back
/// as one part.
async fn typed_scope(text: &str, host: &AppHost, pointer: &str) -> Result<String, ToolError> {
    use cmdr_search::query::{escape_scope_value, parse_scope, split_scope_segments};
    let mut parts = Vec::new();
    for segment in split_scope_segments(text, PathFlavor::HOST) {
        let trimmed = segment.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (mark, body) = match trimmed.strip_prefix('!') {
            Some(body) => ("!", body.trim_start()),
            None => ("", trimmed),
        };
        let typed = if looks_absolute(body) {
            agent_path(body, Use::Read, host)
                .await
                .map_err(|refusal| refusal.into_error(pointer, body))?
        } else {
            body.to_string()
        };
        parts.push(format!("{mark}{}", escape_scope_value(&typed, PathFlavor::HOST)));
    }
    let typed = parts.join(", ");
    // Unchanged in meaning: hand the agent's own spelling on.
    let (before, after) = (
        parse_scope(text, None, PathFlavor::HOST),
        parse_scope(&typed, None, PathFlavor::HOST),
    );
    if before.include_paths == after.include_paths && before.exclude_patterns == after.exclude_patterns {
        return Ok(text.to_string());
    }
    Ok(typed)
}

/// Whether a scope part is a path rather than a pattern: `/…`, `~` or `~/…`, a scheme, or a
/// drive or a `\…`. A `~name` is a pattern, as the search reads a bare name. `~\…` counts on
/// Windows alone: elsewhere the search parser has already read every `\` as an escape.
pub(crate) fn looks_absolute(text: &str) -> bool {
    text.starts_with('/')
        || text == "~"
        || text.starts_with("~/")
        || (PathFlavor::HOST == PathFlavor::Windows && text.starts_with(r"~\"))
        || text.starts_with('\\')
        || is_scheme_url(text)
        || (text.len() >= 2 && text.as_bytes()[1] == b':' && text.as_bytes()[0].is_ascii_alphabetic())
}

/// One path a VIEW reads (a `cmdr://` resource's query value, `key` naming it), through the
/// same door as a tool's [`Use::Read`] field: the resolved text, or the typed tool error.
///
/// # Errors
///
/// [`Refusal`], as a tool error naming `key`.
pub(crate) async fn read_path(key: &str, text: &str, host: &AppHost) -> Result<String, ToolError> {
    agent_path(text, Use::Read, host)
        .await
        .map_err(|refusal| refusal.into_error(key, text))
}

/// One volume-relative store path a VIEW reads (`cmdr://importance`'s `under` on a named
/// share's store, `key` naming it): POSIX text, lexical, since no live volume may be there to
/// ask. A `..` has no volume to answer it, so it refuses, as does a `~` or a relative path.
///
/// # Errors
///
/// [`Refusal`], as a tool error naming `key`.
pub(crate) fn store_path(key: &str, text: &str) -> Result<String, ToolError> {
    let parsed = if cmdr_fs::app_path::app_text::has_dot_dot_name(text) {
        Err(NotAnAppPath::DotName)
    } else {
        AppPathBuf::parse(text, PathFlavor::Posix)
    };
    parsed
        .map(|path| path.wire().into_owned())
        .map_err(|why| Refusal::Typed(TypedPathRefusal::NotAPath(why)).into_error(key, text))
}

/// One agent path, resolved: the app path's text the tool takes.
///
/// # Errors
///
/// [`Refusal`].
pub(crate) async fn agent_path(text: &str, using: Use, host: &AppHost) -> Result<String, Refusal> {
    let has_dot_dot = cmdr_fs::app_path::app_text::has_dot_dot_name(text);
    let path = if PathFlavor::HOST == PathFlavor::Windows && posix_shaped(text) {
        // A POSIX `/x` on Windows is a volume-relative path (a share, a phone), never this
        // host's: read with POSIX rules, and with no volume to ask, a `..` there is refused.
        if has_dot_dot {
            return Err(Refusal::Typed(TypedPathRefusal::NotAPath(NotAnAppPath::DotName)));
        }
        AppPathBuf::parse(text, PathFlavor::Posix).map_err(|why| Refusal::Typed(TypedPathRefusal::NotAPath(why)))?
    } else {
        let typed = host
            .resolve_typed(text, None, TypedBy::Agent)
            .await
            .map_err(Refusal::Typed)?;
        if using != Use::Read
            && let Some(resolved) = off_volume(&typed.path, using == Use::WriteTarget, host, ()).await?
        {
            return Err(Refusal::LeadsOffVolume { resolved });
        }
        typed.path
    };
    if text.contains(char::REPLACEMENT_CHARACTER) {
        refuse_an_ambiguous_name(&path, host).await?;
    }
    Ok(path.wire().into_owned())
}

/// [`Refusal::AmbiguousName`] when a name of `path` holding U+FFFD has a sibling whose SHOWN
/// name (every escape as U+FFFD) equals it while its real name differs, even when a file with
/// the literal name exists too: the agent saw both rows as one spelling. One listing per name
/// holding U+FFFD, and only for those, so a plain path costs nothing. A folder that isn't
/// there holds no sibling; a volume that can't answer refuses `pathUnanswered`, ❌ never a
/// guess that the name was meant literally.
pub(crate) async fn refuse_an_ambiguous_name(path: &AppPath, host: &AppHost) -> Result<(), Refusal> {
    let mut place = path;
    while let (Some(name), Some(folder)) = (place.file_name(), place.parent()) {
        if name.wire().contains(char::REPLACEMENT_CHARACTER) {
            let name = name.to_owned();
            let volume = host
                .volume(folder)
                .map_err(|err| Refusal::Typed(TypedPathRefusal::Unanswered(err)))?;
            let listed = folder.to_owned();
            let siblings = host
                .within(async move { volume.list_directory_with_cancel(&listed, None, None).await })
                .await;
            let siblings = match siblings {
                Ok(siblings) => siblings,
                Err(VolumeError::NotFound(_)) => Vec::new(),
                Err(err) => return Err(Refusal::Typed(TypedPathRefusal::Unanswered(err))),
            };
            let shown = name.shown();
            if siblings
                .iter()
                .any(|sibling| sibling.name.shown() == shown && *sibling.name != *name)
            {
                return Err(Refusal::AmbiguousName);
            }
        }
        place = folder;
    }
    Ok(())
}

/// Where a write INTO `path` really lands when a link leads it onto another volume than its
/// text names, else `None`: the [`Use::WriteTarget`] check a proposal passed at creation,
/// re-run each time its review renders, since a link can appear under a destination while the
/// group waits. Disclosure only: ❌ never a refusal at execution, where an approved group runs
/// as if the person had started it (`crates/cmdr-agent/src/suggestion_answers/CLAUDE.md`). A walk that can't finish
/// (a hung mount past the host's deadline) is [`Landing::Unchecked`], ❌ never "lands as named":
/// silence there would read as the drive the card names.
///
/// `held` lives exactly as long as the blocking walk, which runs on past the deadline: a caller
/// bounding its walks hands in its slot here, so the slot frees when the thread does.
pub async fn write_lands_off_volume(path: &AppPath, host: &AppHost, held: impl Send + 'static) -> Landing {
    match off_volume(path, true, host, held).await {
        Ok(None) => Landing::AsNamed,
        Ok(Some(physical)) => Landing::OffVolume(physical),
        Err(_) => Landing::Unchecked,
    }
}

/// Where a write into a destination lands ([`write_lands_off_volume`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Landing {
    /// On the volume its text names (or no local place to walk: a server's links are its own).
    AsNamed,
    /// A link leads it onto another volume: this place.
    OffVolume(AppPathBuf),
    /// The walk didn't finish, so where it lands is unknown.
    Unchecked,
}

/// `/x` but not `//server` or a scheme.
fn posix_shaped(text: &str) -> bool {
    text.starts_with('/') && !text.starts_with("//")
}

/// The physical place of `path` when it sits on another volume than its text does, else
/// `None`. Only a local path has a physical place to read here: a scheme path's links are
/// its server's, and SFTP's `..` already refuses a target off its root.
///
/// Same volume when the registry's roots holding both places match by text, or when the
/// physical place sits under the text volume's OWN physical root with no other registered
/// root nested between: a root registered behind a link (`/tmp/x` is `/private/tmp/x` on
/// macOS; a `subst` drive or a mapped share, which `canonicalize` spells `\\?\UNC\…`, on
/// Windows) then still holds its own folders, and a link onto a volume mounted inside it
/// still refuses. Fails closed: a walk that can't finish (its task gone, the deadline
/// passed) is `Unanswered`. `held` is dropped when the blocking walk ends, however late.
async fn off_volume(
    path: &AppPath,
    follow_last: bool,
    host: &AppHost,
    held: impl Send + 'static,
) -> Result<Option<AppPathBuf>, Refusal> {
    let Ok(native) = path.to_native() else {
        return Ok(None);
    };
    let text_root = host.root_holding(path);
    let root_native = text_root.as_deref().and_then(|root| root.to_native().ok());
    let unanswered = |err: VolumeError| Refusal::Typed(TypedPathRefusal::Unanswered(err));
    let (physical, physical_root) = host
        .within(async move {
            let walk = tokio::task::spawn_blocking(move || {
                let _held = held;
                let root = root_native.and_then(|root| std::fs::canonicalize(root).ok());
                (physical_native(&native, follow_last), root)
            });
            walk.await.map_err(|err| VolumeError::IoError {
                message: format!("the link walk stopped: {err}").into(),
                raw_os_error: None,
            })
        })
        .await
        .map_err(unanswered)?;
    let physical = physical.map_err(|LinkLoop| {
        unanswered(VolumeError::IoError {
            message: format!("more than {MAX_LINK_HOPS} links in a row").into(), // allowed-pluralize-noun: a constant past one
            raw_os_error: None,
        })
    })?;
    let Some(physical) = physical.and_then(|p| physical_app_path(&p)) else {
        return Ok(None);
    };
    let held_by = host.root_holding(&physical);
    if held_by == text_root {
        return Ok(None);
    }
    if let Some(physical_root) = physical_root.and_then(|p| physical_app_path(&p))
        && physical.is_on_volume(&physical_root)
        && !held_by.is_some_and(|held| held != physical_root && held.is_on_volume(&physical_root))
    {
        return Ok(None);
    }
    Ok(Some(physical))
}

/// How many dangling links one walk follows before it gives up: the OS's own bound
/// (`MAXSYMLINKS` on macOS and Linux).
const MAX_LINK_HOPS: usize = 32;

/// `native` with every link in its longest existing prefix followed (`canonicalize`), the
/// missing rest joined on as named; `follow_last: false` keeps the last name as the item
/// itself. `Ok(None)` when nothing of it exists.
///
/// A dangling link (`canonicalize` fails on it, while `read_link` reads it) is followed by
/// what it reads, relative to its own folder, so a create through it (a folder made below
/// it, an `O_CREAT` on the link itself) is judged where it lands. More than
/// [`MAX_LINK_HOPS`] of them in a row (a loop) is [`LinkLoop`]: the caller fails closed.
fn physical_native(native: &Path, follow_last: bool) -> Result<Option<PathBuf>, LinkLoop> {
    let (start, last) = if follow_last {
        (native, None)
    } else {
        let Some(parent) = native.parent() else { return Ok(None) };
        (parent, native.file_name())
    };
    let mut probe = start.to_path_buf();
    let mut missing = Vec::new();
    let mut hops = 0;
    let mut physical = loop {
        match std::fs::canonicalize(&probe) {
            Ok(found) => break found,
            Err(_) => {
                if let Ok(target) = std::fs::read_link(&probe) {
                    hops += 1;
                    if hops > MAX_LINK_HOPS {
                        return Err(LinkLoop);
                    }
                    // An absolute target replaces the folder; a relative one reads from it.
                    probe = match probe.parent() {
                        Some(folder) => folder.join(target),
                        None => target,
                    };
                    continue;
                }
                let (Some(name), Some(parent)) = (probe.file_name(), probe.parent()) else {
                    return Ok(None);
                };
                missing.push(name.to_owned());
                probe = parent.to_path_buf();
            }
        }
    };
    for name in missing.into_iter().rev().chain(last.map(ToOwned::to_owned)) {
        physical.push(name);
    }
    Ok(Some(physical))
}

/// More than [`MAX_LINK_HOPS`] dangling links in a row: a loop, or as good as one.
#[derive(Debug)]
struct LinkLoop;

/// A physical native path as an app path, for the comparison only: a name that isn't Unicode
/// (a share's or an ext4 disk's raw bytes) crosses with its escape, so a link onto another
/// volume's non-Unicode folder can't pass as "no comparison". A path `from_native` refuses (a
/// verbatim root, a name no app path holds) stands in by its nearest ancestor that crosses:
/// every registered root is an app path, so the volume holding that ancestor holds the place.
fn physical_app_path(physical: &Path) -> Option<AppPathBuf> {
    let mut place = physical;
    loop {
        if let Some(found) = unicode_app_path(place) {
            return Some(found);
        }
        place = place.parent()?;
    }
}

fn unicode_app_path(physical: &Path) -> Option<AppPathBuf> {
    let mut names = Vec::new();
    let mut base = physical;
    // A verbatim root (`\\?\C:\`) parses whole; its names join one by one.
    while AppPathBuf::from_native(base).is_err() {
        names.push(AppNameBuf::from_native_os(base.file_name()?).ok()?);
        base = base.parent()?;
    }
    let mut out = AppPathBuf::from_native(base).ok()?;
    for name in names.iter().rev() {
        out = out.join(name.as_app_name()).ok()?;
    }
    Some(out)
}

#[cfg(test)]
#[path = "agent_path_tests.rs"]
mod tests;
