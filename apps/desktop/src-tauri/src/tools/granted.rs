//! What the dispatch does for a caller working under a grant, between `admit` and the handler: the
//! facts `admit` asks for, and the door every place in the call passes (`agent_path/scoped.rs`).
//!
//! - **[`judge_the_pane`]**: whether a pane tool would act, land, or write only inside the grant, judged by
//!   where the window is now (`granted/window.rs`), before it moves anything.
//! - **[`clear`]**: the call with every place judged. A create or a tag is judged first
//!   (`Verdict::PlanFirst`) and then runs, asks a person, or refuses, by `admit`'s own answer.
//!
//! ❌ Nothing here decides who may run what: it gathers facts and asks `admit` again. ❗ No plan, dry
//! run, or question looks at a place outside the grant before a person answers. Design: `DETAILS.md` §
//! Scopes.

use cmdr_agent_tools::write::{LightWrite, plan_light_write};
use cmdr_agent_tools::{Host, WalkedPlaces};
use cmdr_fs::app_path::PathArithmetic;
use cmdr_grants::Containment;
use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

use super::agent_path::scoped::{Found, Judged, Passed, ScopedDoor, Writes, outside_grant};
use super::ask::{
    AskFacts, AskPlan, LightWriteAction, PathWriteItem, PathWriteUndo, changed_while_asking, fact_text, gate,
};
use super::ask_plans::{NAMES_SHOWN, folder_of, is_dry_run, leaf_of};
use super::policy::{CallFacts, HeldPane, Refusal, Reversibility, ToolCtx, Verdict, WriteJudgement, admit};
use super::registry::{Access, Reach};
use super::resources::granted::GrantedViews;
use super::sensitive::kind_token;
use super::{ToolError, agent_path, hosted};
use crate::ui_state::pane_state::{PaneState, TabInfo};
use window::Panes;
pub(super) use window::pane_turn;

mod window;

/// A call whose places all passed, and what's left to do with it.
pub(super) struct Cleared {
    /// The params a handler reads: each place where it really is.
    pub(super) params: Value,
    /// The places the door walked, for the crate's handlers.
    pub(super) walked: WalkedPlaces,
    /// `Allow`, or `Ask` for a tool whose own plan asks.
    pub(super) verdict: Verdict,
    /// What a person agreed to, when this asked.
    pub(super) asked: Option<AskFacts>,
}

/// Judges every place in the call, and a write as a whole.
///
/// # Errors
///
/// A place the grant doesn't cover, a write `admit` refuses, or a person's no.
pub(super) async fn clear<R: Runtime>(
    app: &AppHandle<R>,
    ctx: &ToolCtx,
    name: &str,
    params: &Value,
    facts: &CallFacts,
    verdict: Verdict,
) -> Result<Cleared, ToolError> {
    let Some(scope) = ctx.scope() else {
        // `ToolCtx` can't pair a granted caller with no scope, and if it ever did, nothing could be
        // judged inside.
        return Err(Refusal::NeedsGrant.into_error(name));
    };
    let host = hosted::host(app);
    if verdict != Verdict::PlanFirst {
        let door = ScopedDoor::open(scope, &host).await?;
        let params = with_the_cursors_file(app, name, params).await?;
        let params = with_the_judged_volume(&door, name, params);
        let passed = door.pass(name, &params, Writes::Refuse).await?;
        return Ok(Cleared {
            walked: passed.walked(),
            params: passed.params,
            verdict,
            asked: None,
        });
    }
    let Some(write) = light_write(name, facts) else {
        // A transfer, a trash, or a rename under a grant runs from a judged intent or waits in the queue,
        // and neither exists yet (G9a). Refused before anything is looked at, so the answer is the same
        // whatever is there.
        return Err(Refusal::NeedsPerson.into_error(name));
    };
    let door = ScopedDoor::open(scope, &host).await?;
    let call = LightCall {
        door: &door,
        host: &host,
        name,
        params,
        write,
    };
    let judged = call.judge().await?;
    if is_dry_run(params) {
        // Starts nothing, so it needs nobody, and it may only look inside.
        judged.refuse_unless_inside(name)?;
        return Ok(judged.cleared(None));
    }
    let facts = CallFacts {
        write: Some(judged.judgement),
        ..*facts
    };
    match admit(ctx.caller(), &facts) {
        Verdict::Allow => Ok(judged.cleared(None)),
        Verdict::Ask => {
            let asked = gate(app, ctx.caller().initiator(), &ctx.cancel, || async {
                match call.judge().await {
                    Ok(now) => AskPlan::Ask(now.question(write)),
                    Err(refusal) => AskPlan::Refuse(refusal),
                }
            })
            .await?;
            if judged.judgement.outside {
                // A person chose this place, so now it's looked at as any caller's is.
                let shown = judged.as_shown(&door).ok_or_else(changed_while_asking)?;
                let params = agent_path::typed_params(name, &shown).await?.into_owned();
                return Ok(Cleared {
                    params,
                    walked: WalkedPlaces::default(),
                    verdict: Verdict::Allow,
                    asked,
                });
            }
            Ok(judged.cleared(asked))
        }
        Verdict::Refuse(refusal) => Err(refusal.into_error(name)),
        // Neither is an answer to a create or a tag with a judgement in hand.
        Verdict::Queue(_) | Verdict::PlanFirst => Err(Refusal::NeedsPerson.into_error(name)),
    }
}

/// The light write behind `name`, for a tool that writes where its path fields say.
pub(super) fn light_write(name: &str, facts: &CallFacts) -> Option<LightWrite> {
    if (facts.access, facts.reach) != (Access::LightWrite, Reach::Inputs) {
        return None;
    }
    match name {
        "create_folder" => Some(LightWrite::CreateFolder),
        "create_file" => Some(LightWrite::CreateFile),
        "tag_items" => Some(LightWrite::Tag),
        _ => None,
    }
}

/// One create or tag, for judging it as often as it takes.
struct LightCall<'a> {
    door: &'a ScopedDoor<'a>,
    host: &'a Host,
    name: &'a str,
    params: &'a Value,
    write: LightWrite,
}

/// A create or a tag, judged.
struct JudgedLight {
    passed: Passed,
    /// A create's new name, and what the scope says about the entry it makes.
    entry: Option<(String, Option<Containment>)>,
    judgement: WriteJudgement,
}

impl LightCall<'_> {
    async fn judge(&self) -> Result<JudgedLight, ToolError> {
        let passed = self.door.pass(self.name, self.params, Writes::Judge).await?;
        if let Some(unsayable) = passed
            .fields
            .iter()
            .find(|field| field.found == Found::Outside { leads_to: None })
        {
            // Only looking could say where it leads, so there's nothing honest to ask a person.
            return Err(outside_grant(&unsayable.pointer, &unsayable.text));
        }
        let entry = match self.write {
            LightWrite::Tag => None,
            LightWrite::CreateFolder | LightWrite::CreateFile => Some(self.new_entry(&passed.fields)?),
        };
        let mut judgement = WriteJudgement {
            never: None,
            outside: false,
            can_queue: false,
            // Read only when nothing is outside, and then the plan fills it in.
            reversibility: Reversibility::Unknown,
            leaves_lent_place: false,
            holds_protected: false,
            history_on: self
                .host
                .engine()
                .is_some_and(|engine| engine.operation_log().would_journal()),
            queue_only: false,
        };
        let entry_containment = entry.as_ref().and_then(|(_, containment)| containment.as_ref());
        for found in passed.fields.iter().map(|field| &field.found) {
            match found {
                Found::Inside { .. } => {}
                Found::Outside { .. } => judgement.outside = true,
                Found::Never(kind) => judgement.never = Some(kind_token(*kind)),
            }
        }
        match entry_containment {
            Some(Containment::Never(kind)) => judgement.never = Some(kind_token(*kind)),
            Some(Containment::Outside) => judgement.outside = true,
            Some(Containment::Inside(_)) | None => {}
        }
        // ❗ Only now, and only for a write wholly inside: a plan looks at the places it's about.
        if judgement.never.is_none() && !judgement.outside {
            judgement.reversibility = self.reversibility(&passed.params).await?;
        }
        Ok(JudgedLight {
            passed,
            entry,
            judgement,
        })
    }

    async fn reversibility(&self, params: &Value) -> Result<Reversibility, ToolError> {
        let planned = plan_light_write(self.host, self.write, params)
            .await
            .map_err(hosted::tool_error)?;
        Ok(match planned.map(|intent| intent.reversibility) {
            Some(cmdr_operations::Reversibility::FullyRollbackable) => Reversibility::FullyRollbackable,
            Some(cmdr_operations::Reversibility::Not(_)) => Reversibility::NotRollbackable,
            Some(cmdr_operations::Reversibility::Unknown(_)) | None => Reversibility::Unknown,
        })
    }

    /// The entry a create makes. Its name isn't a path field, and `Documents` in the home folder is a
    /// place of its own, so it's judged beside the folder. The containment is `None` when the folder
    /// isn't inside, which already decides.
    fn new_entry(&self, fields: &[Judged]) -> Result<(String, Option<Containment>), ToolError> {
        let name = self.params.get("name").and_then(Value::as_str).unwrap_or_default();
        if cmdr_fs::validation::validate_plain_leaf(name).is_err() {
            // Before the host's gate resolves it: `link/x` would send that look through a link.
            return Err(ToolError::invalid_params(
                "name takes one name, not a path, and not an empty one.",
            ));
        }
        let folder = fields.iter().find_map(|field| match &field.found {
            Found::Inside { place, .. } => Some(place.as_str()),
            Found::Outside { .. } | Found::Never(_) => None,
        });
        let containment = folder.map(|folder| self.door.entry(folder, name).unwrap_or(Containment::Outside));
        Ok((name.to_string(), containment))
    }
}

impl JudgedLight {
    fn cleared(self, asked: Option<AskFacts>) -> Cleared {
        Cleared {
            walked: self.passed.walked(),
            params: self.passed.params,
            verdict: Verdict::Allow,
            asked,
        }
    }

    fn refuse_unless_inside(&self, name: &str) -> Result<(), ToolError> {
        if let Some(kind) = self.judgement.never {
            return Err(Refusal::Protected(kind).into_error(name));
        }
        if let Some(field) = self
            .passed
            .fields
            .iter()
            .find(|field| matches!(field.found, Found::Outside { .. }))
        {
            return Err(outside_grant(&field.pointer, &field.text));
        }
        match &self.entry {
            Some((entry, Some(Containment::Outside))) => Err(outside_grant("/name", entry)),
            _ => Ok(()),
        }
    }

    /// The call as the person saw it: a place outside where its links lead, so a link swapped after the
    /// yes doesn't move it. `None` when the call names a volume that would move it instead.
    fn as_shown(&self, door: &ScopedDoor<'_>) -> Option<Value> {
        let mut params = self.passed.params.clone();
        for field in &self.passed.fields {
            if let Found::Outside { leads_to: Some(place) } = &field.found {
                if !door.stays_where_shown(&params, &field.pointer, place) {
                    return None;
                }
                *params.pointer_mut(&field.pointer)? = Value::String(place.clone());
            }
        }
        Some(params)
    }

    /// The question, from the call as given. ❗ Nothing in it was read at a place outside.
    fn question(&self, write: LightWrite) -> AskFacts {
        let fields = &self.passed.fields;
        let shown = |field: &Judged| match &self.entry {
            Some((name, _)) => PathWriteItem {
                name: fact_text(name),
                folder: fact_text(&field.text),
                new_name: None,
            },
            None => PathWriteItem {
                name: fact_text(leaf_of(&field.text)),
                folder: fact_text(folder_of(&field.text)),
                new_name: None,
            },
        };
        let place_of = |field: &Judged| match &field.found {
            Found::Inside { place, .. } | Found::Outside { leads_to: Some(place) } => place.clone(),
            Found::Outside { leads_to: None } | Found::Never(_) => field.text.clone(),
        };
        // What the person couldn't tell from the folder as written: links lead the first such one elsewhere.
        // A tag's own item is never followed, so its folder is what can hide.
        let leads_to = fields.iter().find_map(|field| {
            let (place, typed) = (place_of(field), cmdr_fs::tilde::expand_tilde(&field.text));
            let (place, typed) = match &self.entry {
                Some(_) => (place.as_str(), typed.trim_end_matches('/')),
                None => (folder_of(&place), folder_of(&typed)),
            };
            (place != typed).then(|| fact_text(place))
        });
        AskFacts::LightWrite {
            action: match write {
                LightWrite::CreateFolder => LightWriteAction::CreateFolder,
                LightWrite::CreateFile => LightWriteAction::CreateFile,
                LightWrite::Tag => LightWriteAction::Tag,
            },
            item_count: u32::try_from(fields.len()).unwrap_or(u32::MAX),
            items: fields.iter().take(NAMES_SHOWN).map(shown).collect(),
            leads_to,
            undo: (!self.judgement.outside).then_some(match self.judgement.reversibility {
                _ if !self.judgement.history_on => PathWriteUndo::No,
                Reversibility::FullyRollbackable => PathWriteUndo::Yes,
                Reversibility::NotRollbackable => PathWriteUndo::No,
                Reversibility::Unknown => PathWriteUndo::Unknown,
            }),
            places: fields
                .iter()
                .map(place_of)
                .chain(self.entry.iter().map(|(name, _)| name.clone()))
                .collect(),
        }
    }
}

/// `dialog open file-viewer` with no `path` shows the file under the cursor: named here, so the door
/// judges it like one the agent named. Any other call as it is.
async fn with_the_cursors_file<R: Runtime>(app: &AppHandle<R>, name: &str, params: &Value) -> Result<Value, ToolError> {
    let text = |key: &str| params.get(key).and_then(Value::as_str);
    let mut params_out = params.clone();
    if name == "dialog"
        && text("action") == Some("open")
        && text("type") == Some("file-viewer")
        && text("path").is_none_or(str::is_empty)
    {
        let unknown = || Refusal::PaneUnknown.into_error(name);
        let panes = Panes::now(app).await.ok_or_else(unknown)?;
        let (_, pane) = panes.target(None).ok_or_else(unknown)?;
        params_out["path"] = cursor_place(pane).ok_or_else(unknown)?.into();
    }
    Ok(params_out)
}

/// `select_volume` with the volume that was judged, by its id alone: the window looks a name up among its
/// favorites too, and an empty id beside a name is an unknown volume to the handler, whose answer lists
/// every one there is.
fn with_the_judged_volume(door: &ScopedDoor<'_>, name: &str, params: Value) -> Value {
    let text = |key: &str| params.get(key).and_then(Value::as_str).filter(|text| !text.is_empty());
    match door.volume(text("volumeId"), text("name")) {
        Some(volume) if name == "select_volume" => json!({ "pane": params["pane"], "volumeId": volume.id }),
        _ => params,
    }
}

/// Fills in what `admit` asks about a pane tool: whether everything it would act on, land in, or write to
/// is inside the grant, and what undo can do for one that writes with nobody asked. `None` for the first
/// when a fact is missing (no window, a cursor out of the loaded rows, a place that didn't answer), which
/// refuses too. One place outside decides, whatever else is unknown. Answers what the judgement was about,
/// for the handler to hold the window to.
///
/// # Errors
///
/// What a write in the pane would refuse anyway (a name that isn't one name).
pub(super) async fn judge_the_pane<R: Runtime>(
    app: &AppHandle<R>,
    ctx: &ToolCtx,
    name: &str,
    params: &Value,
    facts: &mut CallFacts,
) -> Result<Option<HeldPane>, ToolError> {
    let Some(scope) = ctx.scope() else { return Ok(None) };
    let host = hosted::host(app);
    let Ok(door) = ScopedDoor::open(scope, &host).await else {
        return Ok(None);
    };
    let Some(panes) = Panes::now(app).await else {
        return Ok(None);
    };
    let Some((places, held)) = pane_places(&panes, name, params) else {
        return Ok(None);
    };
    let mut known = Some(true);
    for place in places {
        let inside = match place {
            Touched::Place(path) => door.holds(&path).await,
            // A volume's folder is the last one used there, which only the window knows: so all of it has
            // to be inside. One nobody has reads like one the grant leaves out.
            Touched::Volume { id, name } => match door.volume(id.as_deref(), name.as_deref()) {
                Some(volume) => door.holds(&volume.root).await,
                None => Some(false),
            },
            Touched::Unknown => None,
        };
        match inside {
            Some(true) => {}
            Some(false) => {
                facts.pane_inside = Some(false);
                return Ok(None);
            }
            None => known = None,
        }
    }
    if known == Some(true)
        && let Some((tool, write, params)) = pane_write(name, params, &held)
    {
        // The same judgement the path tools get, over the folder and the entries the pane stands for.
        let judged = LightCall {
            door: &door,
            host: &host,
            name: tool,
            params: &params,
            write,
        }
        .judge()
        .await?
        .judgement;
        if judged.outside || judged.never.is_some() {
            known = Some(false);
        } else {
            facts.write = Some(judged);
        }
    }
    if known == Some(true) && names_rows_by_number(name, params) {
        let numbers_tell = async {
            let views = GrantedViews::open(app, ctx, scope).await?;
            let (_, pane) = panes
                .target(params.get("pane").and_then(Value::as_str))
                .ok_or_else(|| Refusal::PaneUnknown.into_error(name))?;
            Ok::<_, ToolError>(views.order_tells(pane, &views.folder_of(pane).await?))
        };
        if numbers_tell.await? {
            // What stands at a number is what the state leaves out there (`put_in_an_order_of_their_own`).
            return Err(ToolError::invalid_params(NO_ROW_NUMBERS));
        }
    }
    facts.pane_inside = known;
    Ok(Some(held))
}

/// Where a row's number would say how a place outside compares with the others.
const NO_ROW_NUMBERS: &str = "Where this pane's rows stand can tell about places you weren't given, so they have no numbers here. Name the file instead. Sorted by name, a pane without links has them.";

/// Whether the call picks rows by where they stand.
fn names_rows_by_number(name: &str, params: &Value) -> bool {
    match name {
        "scroll_to" => true,
        "move_cursor" => params.get("index").is_some(),
        "select" => params.get("start").is_some(),
        _ => false,
    }
}

/// The path tool's call a pane tool's own write amounts to: a create with a name, or a tag. `None` for a
/// tool that writes nothing by itself (a create with no name opens a dialog for a person).
fn pane_write(name: &str, params: &Value, held: &HeldPane) -> Option<(&'static str, LightWrite, Value)> {
    let create = || {
        let name = params.get("name").and_then(Value::as_str)?;
        Some(json!({ "parent": held.folder(), "name": name }))
    };
    match name {
        "mkdir" => Some(("create_folder", LightWrite::CreateFolder, create()?)),
        "mkfile" => Some(("create_file", LightWrite::CreateFile, create()?)),
        "tag" if !held.items().is_empty() => {
            let folder = held.folder().trim_end_matches('/');
            let paths: Vec<String> = held.items().iter().map(|item| format!("{folder}/{item}")).collect();
            // What the change is says nothing about where it lands or whether undo reverses it.
            Some((
                "tag_items",
                LightWrite::Tag,
                json!({ "paths": paths, "action": "clear" }),
            ))
        }
        _ => None,
    }
}

/// One place a pane tool touches.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Touched {
    Place(String),
    Volume {
        id: Option<String>,
        name: Option<String>,
    },
    /// Somewhere the window knows and Rust doesn't.
    Unknown,
}

/// Every place `name` would touch, read from what the window said: nothing is looked at on disk. And the
/// pane it acts on, with the entries it acts on there by name.
fn pane_places(panes: &Panes, name: &str, params: &Value) -> Option<(Vec<Touched>, HeldPane)> {
    let text = |key: &str| params.get(key).and_then(Value::as_str).filter(|text| !text.is_empty());
    let (id, pane) = panes.target(text("pane"))?;
    let other = || {
        let other = if id == "left" { "right" } else { "left" };
        panes
            .target(Some(other))
            .map_or(Touched::Unknown, |(_, state)| Touched::Place(state.path.clone()))
    };
    let mut places = vec![Touched::Place(pane.path.clone())];
    let mut items = Vec::new();
    match name {
        // Their dialog writes into the other pane's folder, and what it reports afterwards names it.
        "copy" | "move" | "compress" => places.push(other()),
        "nav_to_parent" => places.extend(parent_of(&pane.path).map(Touched::Place)),
        "nav_back" | "nav_forward" => {
            let history = pane
                .tabs
                .iter()
                .find(|tab| tab.active)
                .and_then(|tab| tab.history.clone());
            match (history, name) {
                (None, _) => places.push(Touched::Unknown),
                (Some(history), "nav_back") => places.extend(history.back.map(Touched::Place)),
                (Some(history), _) => places.extend(history.forward.map(Touched::Place)),
            }
        }
        "open_under_cursor" => match cursor_place(pane) {
            Some(place) => {
                items.push(place.clone());
                places.push(Touched::Place(place));
            }
            None => places.push(Touched::Unknown),
        },
        "tab" => places.extend(tab_lands_in(&pane.tabs, text("action")?, text("tabId"), || {
            (text("toPane").is_some_and(|to| to != id)).then(other)
        })),
        "select_volume" => places.push(Touched::Volume {
            id: text("volumeId").map(str::to_string),
            name: text("name").map(str::to_string),
        }),
        "go_to_latest_download" => places.push(
            dirs::download_dir()
                .and_then(|dir| cmdr_fs::app_path::app_text::of_native(&dir))
                .map_or(Touched::Unknown, Touched::Place),
        ),
        // It writes with nobody asked, on the entries themselves.
        "tag" => match tagged(pane, params) {
            Some(names) => items = names,
            None => places.push(Touched::Unknown),
        },
        _ => {}
    }
    Some((places, HeldPane::new(pane.path.clone(), items)))
}

/// The folder above, by its text. `None` at a root, where there's nowhere to go.
fn parent_of(path: &str) -> Option<String> {
    let path = cmdr_fs::app_path::app_text::read_on_volume(path).ok()?;
    Some(path.parent()?.wire().into_owned())
}

/// What's under the cursor, when the mirror holds that row and it's something on a disk.
fn cursor_place(pane: &PaneState) -> Option<String> {
    let row = pane.files.get(pane.cursor_index.checked_sub(pane.loaded_start)?)?;
    if row.is_action() {
        return None;
    }
    if row.name == ".." {
        return parent_of(&pane.path);
    }
    Some(row.path.clone())
}

/// Where a tab action leaves the pane. Which tab a close lands on is the window's choice, so every one it
/// could be has to be inside. What `reopen` brings back is only in the window.
fn tab_lands_in(
    tabs: &[TabInfo],
    action: &str,
    tab_id: Option<&str>,
    other_pane: impl Fn() -> Option<Touched>,
) -> Vec<Touched> {
    let place = |tab: &TabInfo| Touched::Place(tab.path.clone());
    let named = || match tab_id {
        Some(id) => tabs.iter().find(|tab| tab.id == id),
        None => tabs.iter().find(|tab| tab.active),
    };
    match (action, named()) {
        // The new tab stands where the pane does, and a pin moves nothing.
        ("new" | "set_pinned", _) => Vec::new(),
        ("activate" | "close_others", Some(tab)) => vec![place(tab)],
        ("close", Some(tab)) if !tab.active => Vec::new(),
        ("move", Some(tab)) => match other_pane() {
            None => vec![place(tab)],
            Some(there) => tabs.iter().map(place).chain([there]).collect(),
        },
        ("close", Some(closed)) if tabs.len() > 1 => tabs.iter().filter(|tab| tab.id != closed.id).map(place).collect(),
        _ => vec![Touched::Unknown],
    }
}

/// The names of the entries `tag` writes on: the ones it was given, else the selection's, else the
/// cursor's. A rename goes through a whole folder (`None`: nobody knows where), or with `spotlight`
/// through the whole disk and a person's yes.
fn tagged(pane: &PaneState, params: &Value) -> Option<Vec<String>> {
    if params.get("action").and_then(Value::as_str) == Some("rename") {
        return (params.get("scope").and_then(Value::as_str) == Some("spotlight")).then(Vec::new);
    }
    if let Some(names) = params.get("names").and_then(Value::as_array) {
        return Some(names.iter().filter_map(Value::as_str).map(str::to_string).collect());
    }
    if pane.selection.is_empty() {
        return cursor_place(pane).map(|place| vec![leaf_of(&place).to_string()]);
    }
    let rows = pane.selected_window_rows()?;
    Some(rows.into_iter().map(|row| leaf_of(&row.path).to_string()).collect())
}

/// Whether `admit` will ask where the pane is: the other rules refuse before it matters.
pub(super) fn asks_about_the_pane(facts: &CallFacts) -> bool {
    facts.reach == Reach::Pane && !matches!(facts.access, Access::DevOnly(_) | Access::Memory)
}

#[cfg(all(test, unix))] // the cells place real folders and links
#[path = "granted_escape_tests.rs"]
mod escape_tests;
#[cfg(all(test, unix))] // the cells place real folders and links
#[path = "granted_jobs_tests.rs"]
mod jobs_tests;
#[cfg(all(test, unix))] // the cells place real folders and links
#[path = "granted_reads_tests.rs"]
mod reads_tests;
#[cfg(all(test, unix))] // the cells place real folders and links
#[path = "granted_search_tests.rs"]
mod search_tests;
#[cfg(all(test, unix))] // the cells place real folders and links
#[path = "granted_tests.rs"]
mod tests;
#[cfg(all(test, unix))] // the cells place real folders and links
#[path = "granted_views_tests.rs"]
mod views_tests;
#[cfg(all(test, unix))] // the cells place real folders and links
#[path = "granted_volumes_tests.rs"]
mod volumes_tests;
