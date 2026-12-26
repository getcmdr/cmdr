//! The path door for a call that works under a grant: every place its fields name, found by the one
//! walk and judged by the grant's scope, before a handler, a plan, or a person sees the call.
//!
//! - **The walk stops at the scope's edge.** It looks at a name only when that name is inside the
//!   scope, or on the way to something inside. The first one that's neither ends it, unlooked at,
//!   so a place outside gives one answer whether it exists or not. ❗ Every branch here keeps to that:
//!   a missing name, a link loop, a deadline, and a permission problem are answers about places
//!   INSIDE, and anything that stops at a place outside is `outsideGrant` and nothing more.
//! - **A path is judged where it is**: links followed (a write's source keeps its own last name), a
//!   `..` stepping up from the real folder, and the disk's own spelling of what exists, which can name
//!   a folder the typed one hid ([`respelled`]).
//! - **The place that was judged is the place that's used.** A handler gets it in the field's own
//!   spot, and a crate handler reads it as walked (`WalkedPlaces`), so a link swapped in after the
//!   door doesn't send it elsewhere.
//! - **`volumeId` has to name the volume the place is on** ([`on_the_named_volume`]): the resolver moves
//!   a path from a volume's earlier root to its current one, which would be a place nobody judged.
//!
//! The walk is `cmdr_agent_tools::place::physical_place`, shared with `list_dir`'s live gate; the
//! scope's rules are `cmdr-grants`'. ❌ Neither gets a second copy here. Design: `DETAILS.md` § Scopes.

use crate::tools::from_app::from_app;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_agent_tools::place::{
    LocationInput, PlaceStop, VolumeFact, VolumeFacts, physical_place, request_steps, resolve,
};
use cmdr_agent_tools::{DiskAccess, Host, WalkedPlaces};
use cmdr_fs::app_path::{AppPath, AppPathBuf, NotAnAppPath, PathArithmetic, PathFlavor, PathKind, is_scheme_url};
use cmdr_fs::physical_walk::Step;
use cmdr_fs::typed_path::{TypedBy, TypedPathHost, TypedPathRefusal, resolve_typed_with};
use cmdr_fs::volume::VolumeError;
use cmdr_grants::{Containment, LentClass, NeverKind};
use serde_json::Value;

use super::{Field, Refusal, Slot, Use, concrete_pointers, fields, looks_absolute, refuse_an_ambiguous_name};
use crate::tools::sensitive::kind_token;
use crate::tools::{ToolError, refusal_tokens};
use cmdr_agent_tools::granted::{AgentScope, plain};
use cmdr_fs::typed_path_host::AppHost;

/// Where one path of a call leads, as far as the grant lets anyone look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    /// Inside the grant.
    Inside {
        /// The place, as the volume spells it.
        place: String,
        /// Whose ground it is, for a write that would carry data off it.
        lent: LentClass,
        /// The walk looked at it (a place on a server is its text).
        walked: bool,
    },
    /// Not inside. Nothing at or past the scope's edge was looked at.
    Outside {
        /// Where it leads BY NAME, links inside the grant followed: what a person can be asked about.
        /// `None` when only looking could tell (a `..` past the edge), or the call names a volume the
        /// place isn't on: then nobody is asked.
        leads_to: Option<String>,
    },
    /// Somewhere no grant ever covers.
    Never(NeverKind),
}

/// One path field of a call, judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Judged {
    /// The JSON pointer to it.
    pub(crate) pointer: String,
    pub(crate) using: Use,
    /// The path as the agent wrote it.
    pub(crate) text: String,
    pub(crate) found: Found,
}

/// A call that passed the door: its fields holding the judged places.
#[derive(Debug)]
pub(crate) struct Passed {
    pub(crate) params: Value,
    pub(crate) fields: Vec<Judged>,
}

impl Passed {
    /// The places the walk resolved, for a crate handler to read as they are.
    pub(crate) fn walked(&self) -> WalkedPlaces {
        WalkedPlaces::new(
            self.fields
                .iter()
                .filter_map(|field| match &field.found {
                    Found::Inside {
                        place, walked: true, ..
                    } => Some(place.clone()),
                    _ => None,
                })
                .collect(),
        )
    }
}

/// What the door does with a write field the grant doesn't cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Writes {
    /// Refuse it, as any other field.
    Refuse,
    /// Hand it on judged: the dispatch asks `admit` what becomes of the write.
    Judge,
}

/// The door itself: a scope, and the host's facts it's asked with.
pub(crate) struct ScopedDoor<'a> {
    scope: &'a AgentScope,
    access: Arc<dyn DiskAccess>,
    volumes: VolumeFacts,
    host: AppHost,
}

impl<'a> ScopedDoor<'a> {
    /// The door for one call. A host with no Full Disk Access facts or no volumes can't vouch for a
    /// place, so it has no door and the call refuses.
    pub(crate) async fn open(scope: &'a AgentScope, host: &Host) -> Result<Self, ToolError> {
        let unavailable = || ToolError::internal("Cmdr can't tell right now where a path leads, so nothing ran.");
        Ok(Self {
            scope,
            access: Arc::clone(host.disk_access().ok_or_else(unavailable)?),
            volumes: host.volume_facts().await.ok_or_else(unavailable)?,
            host: (from_app().volumes.typed_paths)(),
        })
    }

    /// `params` with every path field of `tool` judged and replaced by the place it leads to, or the
    /// first refusal as a typed tool error.
    ///
    /// # Errors
    ///
    /// `outsideGrant` or `protected` for a field the grant doesn't cover (a write's only under
    /// [`Writes::Refuse`]), and [`Refusal`]'s own.
    pub(crate) async fn pass(&self, tool: &str, params: &Value, writes: Writes) -> Result<Passed, ToolError> {
        let mut out = params.clone();
        let mut judged = Vec::new();
        for Field { pointer, slot } in fields(tool) {
            if let Slot::PathWhen { key, equals } = slot
                && params.pointer(key).and_then(Value::as_str) != Some(*equals)
            {
                continue;
            }
            for pointer in concrete_pointers(params, pointer) {
                let Some(text) = params.pointer(&pointer).and_then(Value::as_str) else {
                    continue;
                };
                if text.is_empty() {
                    match slot {
                        // No scope at all: the search looks everywhere the grant does.
                        Slot::Scope => continue,
                        // No place to judge, and a volume named beside it could still get an answer of its own.
                        Slot::Path(_) | Slot::PathWhen { .. } => {
                            return Err(Refusal::Typed(TypedPathRefusal::Empty).into_error(&pointer, text));
                        }
                    }
                }
                let using = match slot {
                    Slot::Path(using) => *using,
                    Slot::PathWhen { .. } => Use::Read,
                    Slot::Scope => {
                        let scoped = self.search_scope(text, &pointer).await?;
                        put(&mut out, &pointer, scoped);
                        continue;
                    }
                };
                let found = self
                    .find(text, using, volume_named_beside(params, &pointer))
                    .await
                    .map_err(|refusal| refusal.into_error(&pointer, text))?;
                if (writes == Writes::Refuse || using == Use::Read)
                    && let Some(refused) = refusal_of(&found, &pointer, text)
                {
                    return Err(refused);
                }
                if let Found::Inside { place, .. } = &found {
                    put(&mut out, &pointer, place.clone());
                }
                judged.push(Judged {
                    pointer,
                    using,
                    text: text.to_string(),
                    found,
                });
            }
        }
        Ok(Passed {
            params: out,
            fields: judged,
        })
    }

    /// Whether the folder or entry at `path` is inside the grant, for a place the agent didn't name: a
    /// pane's. `None` when nothing can tell.
    pub(crate) async fn holds(&self, path: &str) -> Option<bool> {
        match self.find(path, Use::Read, None).await {
            Ok(found) => Some(matches!(found, Found::Inside { .. })),
            Err(_) => None,
        }
    }

    /// The place `text` leads to, for a path that sits at no tool's field: a view's query names it by `field`.
    ///
    /// # Errors
    ///
    /// What [`Self::pass`] answers for a field.
    pub(crate) async fn place(&self, field: &str, text: &str) -> Result<String, ToolError> {
        let found = self
            .find(text, Use::Read, None)
            .await
            .map_err(|refusal| refusal.into_error(field, text))?;
        match refusal_of(&found, field, text) {
            Some(refused) => Err(refused),
            None => match found {
                Found::Inside { place, .. } => Ok(place),
                Found::Outside { .. } | Found::Never(_) => Err(outside_grant(field, text)),
            },
        }
    }

    /// What the scope says about an entry `name` in `folder`, a place already judged. By name: it
    /// looks at nothing. `None` for a name that isn't one plain name.
    pub(crate) fn entry(&self, folder: &str, name: &str) -> Option<Containment> {
        cmdr_fs::validation::validate_plain_leaf(name).ok()?;
        let folder = cmdr_fs::app_path::app_text::read_on_volume(folder).ok()?;
        let name = cmdr_fs::app_path::AppName::from_listed_text(name).ok()?;
        let entry = folder.join(&name).ok()?;
        Some(self.judge(&entry))
    }

    /// Whether the call at `pointer` acts on `place` itself: no volume it names beside it would have the
    /// resolver move the path to another root. From memory, for a place a person said yes to.
    pub(crate) fn stays_where_shown(&self, params: &Value, pointer: &str, place: &str) -> bool {
        volume_named_beside(params, pointer).is_none_or(|id| on_the_named_volume(&self.volumes, id, place))
    }

    /// The live volume a pane tool names, by id or by its one name, or `None` for no such volume.
    pub(crate) fn volume(&self, id: Option<&str>, name: Option<&str>) -> Option<&VolumeFact> {
        let live = || self.volumes.volumes.iter().filter(|volume| volume.live);
        let mut named = live().filter(|volume| match (id, name) {
            (Some(id), _) => volume.id == id,
            (None, Some(name)) => volume.name == name,
            (None, None) => false,
        });
        match (named.next(), named.next()) {
            (Some(volume), None) => Some(volume),
            _ => None,
        }
    }

    /// A search scope with every folder it includes judged and spelled where it is. What it leaves out
    /// (`!`) reveals nothing, so those parts stay as sent, unlooked at.
    async fn search_scope(&self, text: &str, pointer: &str) -> Result<String, ToolError> {
        use cmdr_search::query::{escape_scope_value, split_scope_segments};
        let mut parts = Vec::new();
        for segment in split_scope_segments(text, PathFlavor::HOST) {
            let part = segment.trim();
            if part.is_empty() {
                continue;
            }
            if part.starts_with('!') || !looks_absolute(part) {
                let (mark, body) = match part.strip_prefix('!') {
                    Some(body) => ("!", body.trim_start()),
                    None => ("", part),
                };
                parts.push(format!("{mark}{}", escape_scope_value(body, PathFlavor::HOST)));
                continue;
            }
            let found = self
                .find(part, Use::Read, None)
                .await
                .map_err(|refusal| refusal.into_error(pointer, part))?;
            if let Some(refused) = refusal_of(&found, pointer, part) {
                return Err(refused);
            }
            if let Found::Inside { place, .. } = &found {
                parts.push(escape_scope_value(place, PathFlavor::HOST));
            }
        }
        Ok(parts.join(", "))
    }

    /// Where `text` leads. `named` is the volume the call says it's on.
    async fn find(&self, text: &str, using: Use, named: Option<&str>) -> Result<Found, Refusal> {
        let found = self.walk(text, using).await?;
        let Found::Inside { place, .. } = &found else {
            return Ok(found);
        };
        if named.is_some_and(|id| !on_the_named_volume(&self.volumes, id, place)) {
            return Ok(Found::Outside { leads_to: None });
        }
        if shows_what_isnt_there(place) {
            return Ok(Found::Outside { leads_to: None });
        }
        if text.contains(char::REPLACEMENT_CHARACTER) {
            return self.unambiguous(found.clone(), place).await;
        }
        Ok(found)
    }

    async fn walk(&self, text: &str, using: Use) -> Result<Found, Refusal> {
        let not_a_path = |why| Refusal::Typed(TypedPathRefusal::NotAPath(why));
        if PathFlavor::HOST == PathFlavor::Windows && super::posix_shaped(text) {
            // A volume-relative path (a share's, a phone's) with no volume to hold it.
            return Ok(Found::Outside { leads_to: None });
        }
        let dotted = cmdr_fs::app_path::app_text::has_dot_dot_name(text);
        let expanded = cmdr_fs::tilde::expand_tilde(text);
        let spelled = if dotted {
            if is_scheme_url(&expanded) {
                // Only the server could say what a `..` there means, and asking it is looking.
                return Err(not_a_path(NotAnAppPath::DotName));
            }
            match PathFlavor::HOST {
                PathFlavor::Windows => expanded.replace('\\', "/"),
                PathFlavor::Posix => expanded,
            }
        } else {
            let typed = resolve_typed_with(text, None, TypedBy::Agent, &Spelling)
                .await
                .map_err(Refusal::Typed)?;
            if typed.path.kind() == PathKind::Scheme {
                return Ok(self.on_a_server(&typed.path));
            }
            typed.path.wire().into_owned()
        };
        let Some(mut request) = request_steps(&spelled) else {
            return Err(match cmdr_fs::app_path::app_text::parse(&spelled) {
                Err(NotAnAppPath::Relative | NotAnAppPath::Empty) => Refusal::Typed(TypedPathRefusal::NoBase),
                Err(why) => not_a_path(why),
                Ok(_) => Refusal::Typed(TypedPathRefusal::NotAName),
            });
        };
        // A write acts on its source itself: the last name is the item, a link included.
        let own_name = match (using, request.steps.back()) {
            (Use::WriteSource, Some(Step::Name(_))) => request.steps.pop_back(),
            _ => None,
        };
        let request = self.scope.starting_from_the_real_home(request);
        let (scope, access) = (self.scope.clone(), Arc::clone(&self.access));
        // Inside the grant and on the way there only, so a mount that never answers is the caller's own
        // ground, and running out of time says nothing about anywhere else.
        self.host
            .within(async move {
                let walk = tokio::task::spawn_blocking(move || walk_to(&scope, access.as_ref(), request, own_name));
                match walk.await {
                    Ok(found) => found,
                    Err(err) => Err(VolumeError::IoError {
                        message: format!("the link walk stopped: {err}").into(),
                        raw_os_error: None,
                    }),
                }
            })
            .await
            .map_err(|err| Refusal::Typed(TypedPathRefusal::Unanswered(err)))
    }

    /// A place on a server, a phone, or a bucket: its links are the server's, so it's its text.
    fn on_a_server(&self, path: &AppPath) -> Found {
        let text = path.wire().into_owned();
        match self.scope.judge_on_volume(path) {
            Containment::Inside(lent) => Found::Inside {
                place: text,
                lent,
                walked: false,
            },
            Containment::Outside => Found::Outside { leads_to: Some(text) },
            Containment::Never(kind) => Found::Never(kind),
        }
    }

    /// [`refuse_an_ambiguous_name`] over the folders inside the grant. It lists a folder, so a name
    /// whose folder is outside can't be checked, and isn't.
    async fn unambiguous(&self, found: Found, place: &str) -> Result<Found, Refusal> {
        let Ok(path) = cmdr_fs::app_path::app_text::read_on_volume(place) else {
            return Ok(Found::Outside { leads_to: None });
        };
        let mut at: &AppPath = &path;
        while let (Some(name), Some(folder)) = (at.file_name(), at.parent()) {
            if name.wire().contains(char::REPLACEMENT_CHARACTER) && !self.contains_folder(folder) {
                return Ok(Found::Outside { leads_to: None });
            }
            at = folder;
        }
        refuse_an_ambiguous_name(&path, &self.host).await?;
        Ok(found)
    }

    fn contains_folder(&self, folder: &AppPath) -> bool {
        matches!(self.judge(folder), Containment::Inside(_))
    }

    /// What the scope says about a place by its text, on this computer or on a server.
    fn judge(&self, path: &AppPath) -> Containment {
        match cmdr_fs::app_path::app_text::native(&path.wire()) {
            Some(native) => self.scope.judge(&native).containment,
            None => self.scope.judge_on_volume(path),
        }
    }
}

/// Why the walk may not look at the next place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    Outside,
    Never(NeverKind),
    /// A volume Cmdr reaches through its own connection: from here on the path is text.
    Connection,
}

/// Walks `request` to the place it physically is, looking only inside the scope and on the way there.
/// `own_name` is the item itself, below the walked folder. Blocking.
fn walk_to(
    scope: &AgentScope,
    access: &dyn DiskAccess,
    request: cmdr_agent_tools::place::RequestSteps,
    own_name: Option<Step>,
) -> Result<Found, VolumeError> {
    let mut check = |place: &Path| {
        let place = respelled(place);
        let judged = scope.judge(&place);
        match judged.containment {
            Containment::Never(kind) => Err(Edge::Never(kind)),
            Containment::Inside(_) if !judged.walkable => Err(Edge::Connection),
            Containment::Inside(_) => Ok(()),
            Containment::Outside if scope.leads_inside(&place) => match judged.walkable {
                true => Ok(()),
                false => Err(Edge::Connection),
            },
            Containment::Outside => Err(Edge::Outside),
        }
    };
    let inside = |place: &Path| matches!(scope.judge(place).containment, Containment::Inside(_));
    // What's left to add by name: nothing looks at it.
    let below = |place: PathBuf, rest: Vec<Step>| {
        rest.into_iter()
            .chain(own_name.clone())
            .try_fold(place, |at, step| match step {
                Step::Name(name) => Some(at.join(name)),
                Step::Up => None,
            })
    };
    let (place, walked) = match physical_place(request, access, &mut check) {
        // The disk's own spelling, judged again: what it was typed as may have hidden it.
        Ok(real) => {
            let folder = on_disk(&real)?;
            match &own_name {
                Some(Step::Name(name)) if could_be_a_short_name(PathFlavor::HOST, name) => {
                    (item_by_its_own_name(&folder.join(name)), true)
                }
                _ => (below(folder, Vec::new()), true),
            }
        }
        Err(PlaceStop::Refused { why, place, rest }) => {
            let rest = Vec::from(rest);
            match why {
                Edge::Never(kind) => return Ok(Found::Never(kind)),
                Edge::Outside => return Ok(outside(below(place, rest))),
                Edge::Connection => (below(place, rest), false),
            }
        }
        // Only a place on the way is looked at without being inside, and the agent hears nothing of
        // whether it's there.
        Err(PlaceStop::Io { place, .. }) if !inside(&place) => return Ok(Found::Outside { leads_to: None }),
        Err(PlaceStop::Io { error, place, rest }) => match error.kind() {
            // Not there (or below a file: inside an archive). The rest is new names under what is.
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory if !rest.contains(&Step::Up) => {
                let (Some(folder), Some(name)) = (place.parent(), place.file_name()) else {
                    return Ok(Found::Outside { leads_to: None });
                };
                (below(on_disk(folder)?.join(name), Vec::from(rest)), true)
            }
            _ => return Err(unanswered(&error)),
        },
        Err(PlaceStop::NeedsDiskAccess) => {
            return Err(VolumeError::IoError {
                message: "Cmdr is waiting for the person to answer its Full Disk Access question".into(),
                raw_os_error: None,
            });
        }
        Err(PlaceStop::TooManyLinks) => {
            return Err(VolumeError::IoError {
                message: "too many links in a row".into(),
                raw_os_error: None,
            });
        }
    };
    let Some(place) = place else {
        return Ok(Found::Outside { leads_to: None });
    };
    if walked && inside(&place) && reads_a_part_behind_a_link(&place) {
        return Ok(Found::Outside { leads_to: None });
    }
    Ok(match scope.judge(&place).containment {
        Containment::Never(kind) => Found::Never(kind),
        Containment::Outside => outside(Some(place)),
        Containment::Inside(lent) => match cmdr_fs::app_path::app_text::of_native(&place) {
            Some(place) => Found::Inside { place, lent, walked },
            // A name nothing else could spell: no handler could be handed it.
            None => return Err(unanswered(&std::io::Error::from(std::io::ErrorKind::InvalidData))),
        },
    })
}

fn outside(place: Option<PathBuf>) -> Found {
    Found::Outside {
        leads_to: place.and_then(|place| cmdr_fs::app_path::app_text::of_native(&place)),
    }
}

fn unanswered(error: &std::io::Error) -> VolumeError {
    VolumeError::IoError {
        message: error.to_string().into(),
        raw_os_error: error.raw_os_error(),
    }
}

/// `place`, which exists and was judged, as the disk spells it: its real case, its long name.
fn on_disk(place: &Path) -> Result<PathBuf, VolumeError> {
    let real = cmdr_fs::disk::canonicalize(place).map_err(|error| unanswered(&error))?;
    plain(&real).ok_or_else(|| unanswered(&std::io::Error::from(std::io::ErrorKind::InvalidData)))
}

/// Whether `name` can be the short one Windows keeps beside a long name (`DOCUME~1`).
fn could_be_a_short_name(flavor: PathFlavor, name: &std::ffi::OsStr) -> bool {
    flavor == PathFlavor::Windows && name.to_string_lossy().contains('~')
}

/// The item a write acts on, by the name its folder lists: sent as a short name, it could be a folder the
/// grant leaves out. `None` for a link, since following it is the one way to its own long name.
fn item_by_its_own_name(item: &Path) -> Option<PathBuf> {
    match cmdr_fs::disk::symlink_metadata(item) {
        Ok(meta) if meta.file_type().is_symlink() => None,
        Ok(_) => on_disk(item).ok(),
        // Nothing has that name, so it stands for nothing else.
        Err(_) => Some(item.to_path_buf()),
    }
}

/// `place` with its folder as the disk spells it, when the folder's name could stand for another: a
/// Windows short name (`DOCUME~1`), or a letter some disk folds in a way the rules don't. The walk has
/// just looked at that folder, and is about to look at a name below it, so this is the moment a hidden
/// spelling of a folder outside has to come to light. A plain ASCII name stands for itself alone, as far
/// as the rules' own folding goes.
fn respelled(place: &Path) -> std::borrow::Cow<'_, Path> {
    let could_alias =
        |name: &std::ffi::OsStr| !name.to_string_lossy().is_ascii() || could_be_a_short_name(PathFlavor::HOST, name);
    if let (Some(folder), Some(name)) = (place.parent(), place.file_name())
        && folder.file_name().is_some_and(could_alias)
        && let Ok(folder) = on_disk(folder)
    {
        return folder.join(name).into();
    }
    place.into()
}

/// Whether `place` is a view Cmdr makes of something kept elsewhere: a repository's branches and history
/// under `.git`, or a backup's snapshots. Where that something is, nothing at the place says: git takes
/// the nearest repository above, or the one a `.git` file names, and a backup holds folders from anywhere,
/// opened with a password only Cmdr has. By name alone, so a real folder of that name reads as outside too.
fn shows_what_isnt_there(place: &str) -> bool {
    cmdr_fs::app_path::app_text::read_on_volume(place)
        .is_ok_and(|path| cmdr_git::portal_route(&path).is_some() || cmdr_fs::restic_view::runs_through_view(&path))
}

/// Whether `place` is in (or is) a RAR archive with a link beside it that could be one of its later parts:
/// reading the archive opens those by name, so it would open, or miss, whatever the link leads to. Every
/// link whose name differs only in its digits, or is the archive's with another ending, counts. Blocking.
fn reads_a_part_behind_a_link(place: &Path) -> bool {
    use cmdr_fs::archive_format::{ArchiveFormat, format_for_name};
    let without_digits = |name: &str| name.replace(|c: char| c.is_ascii_digit(), "").to_lowercase();
    // The first file on the way down is the archive; what's below it is inside.
    let archive = place.ancestors().find(|at| {
        at.file_name()
            .is_some_and(|name| format_for_name(&name.to_string_lossy()) == Some(ArchiveFormat::Rar))
            && cmdr_fs::disk::metadata(at).is_ok_and(|meta| meta.is_file())
    });
    let Some((folder, name)) =
        archive.and_then(|at| Some((at.parent()?, at.file_name()?.to_string_lossy().into_owned())))
    else {
        return false;
    };
    let stem = name
        .rsplit_once('.')
        .map_or(name.as_str(), |(stem, _)| stem)
        .to_lowercase();
    let may_be_a_part = |other: &str| {
        without_digits(other) == without_digits(&name)
            || other
                .to_lowercase()
                .strip_prefix(&stem)
                .is_some_and(|rest| rest.starts_with('.'))
    };
    let Ok(entries) = cmdr_fs::dir_read::read_dir(folder) else {
        // The folder can't be read, so nothing says there's no such link.
        return true;
    };
    entries.flatten().any(|entry| {
        entry.file_type().is_ok_and(|kind| kind.is_symlink()) && may_be_a_part(&entry.file_name().to_string_lossy())
    })
}

/// Whether `id` names a live volume `place` is on, where it is: ❌ never one the resolver would move the
/// path onto. An unknown id, a volume that's away, and another volume all read the same.
fn on_the_named_volume(volumes: &VolumeFacts, id: &str, place: &str) -> bool {
    resolve(
        volumes,
        &LocationInput {
            volume_id: Some(id.to_string()),
            path: place.to_string(),
        },
    )
    .is_ok_and(|resolved| resolved.live && resolved.rebased_from.is_none())
}

/// The `volumeId` that goes with the path at `pointer`: the one in the nearest object around it. An
/// empty one counts as absent, as every handler reads it.
fn volume_named_beside<'p>(params: &'p Value, pointer: &str) -> Option<&'p str> {
    let mut around = pointer;
    while let Some((above, _)) = around.rsplit_once('/') {
        if let Some(id) = params.pointer(above).and_then(|object| object.get("volumeId")) {
            return id.as_str().filter(|id| !id.is_empty());
        }
        around = above;
    }
    None
}

fn put(params: &mut Value, pointer: &str, text: String) {
    if let Some(slot) = params.pointer_mut(pointer) {
        *slot = Value::String(text);
    }
}

/// The refusal for a place the grant doesn't cover, `None` for one it does.
fn refusal_of(found: &Found, field: &str, text: &str) -> Option<ToolError> {
    match found {
        Found::Inside { .. } => None,
        Found::Outside { .. } => Some(outside_grant(field, text)),
        Found::Never(kind) => Some(protected(*kind, field, text)),
    }
}

/// ❗ One sentence for every place outside, there or not: it says only what the agent sent.
pub(crate) fn outside_grant(field: &str, text: &str) -> ToolError {
    ToolError::refused(
        refusal_tokens::OUTSIDE_GRANT,
        format!("At {field}, '{text}' is outside the places you've been given, so Cmdr didn't look there."),
    )
    .fact("field", field)
    .fact("path", text)
}

pub(crate) fn protected(kind: NeverKind, field: &str, text: &str) -> ToolError {
    ToolError::refused(
        refusal_tokens::PROTECTED,
        format!("At {field}, '{text}' is one of the places Cmdr never hands to AI tools, such as credentials."),
    )
    .fact("kind", kind_token(kind))
    .fact("field", field)
    .fact("path", text)
}

/// A typed path read by its spelling alone: no volume answers a `..`, because asking one is looking.
struct Spelling;

impl TypedPathHost for Spelling {
    fn flavor(&self) -> PathFlavor {
        PathFlavor::HOST
    }

    fn expand_tilde(&self, text: &str) -> String {
        cmdr_fs::tilde::expand_tilde(text)
    }

    async fn parent_for_dot_dot(&self, path: &AppPath) -> Result<AppPathBuf, VolumeError> {
        Err(VolumeError::NotConnected(path.wire().into_owned()))
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "scoped_real_image.rs"]
mod real_image;
#[cfg(all(test, unix))] // the cells place real folders and links
#[path = "scoped_tests.rs"]
mod tests;
