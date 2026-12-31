//! Single source of truth for MCP tools.
//!
//! Each tool is authored exactly once in the `mcp_tools!` table in `table.rs`, bundling its name,
//! description, JSON input schema, access class, load, and handler. The macro expands that one table,
//! so the facets can't drift:
//!
//! - [`get_all_tools`](super::get_all_tools): the whole table but `Meta` and `AskCmdrOnly` entries: an outside client's
//!   `tools/list`. [`agent_tool_declarations`](super::agent_tool_declarations) takes the `Core` and
//!   `Meta` entries, and [`deferred_tool_lines`](super::deferred_tool_lines) one line for each of the rest.
//! - [`execute_tool`](super::execute_tool): the dispatch (generic over `Runtime`), asking
//!   [`admit`](super::policy::admit) first, for every caller.
//! - [`tool_access`](super::tool_access): what `admit` reads, and the structural tests too.
//! - [`ToolId`](super::ToolId): the typed name of every entry, with `KNOWN`, the wire-name
//!   conversions, and serde.
//! - [`SubjectSpec`](super::SubjectSpec): what a call's tool line names (`crates/cmdr-agent/src/line/`), in `subject.rs`.
//!
//! Adding a tool means adding one entry: you can't add it without supplying an id, a brief, a schema,
//! a subject, an access class, a load, and a handler, and you can't add a handler the dispatch doesn't
//! know about. No enum, no `KNOWN`, and no `crates/cmdr-agent/src/line/` arm unless it says
//! `SubjectSpec::Custom`. The count and coverage tests are then cheap guards over a property that's
//! true by construction.
//!
//! **One table, one axis.** A tool declares what it does (`access`), and
//! [`admit`](super::policy::admit) alone turns that and the caller into Allow, Ask, or Refuse. There
//! are no per-caller lists, so every tool is reachable by both callers unless its entry says why not
//! ([`Access::DevOnly`], [`Access::AskCmdrOnly`], [`Load::Meta`]). **The agent can start anything. A person finishes anything
//! sensitive.**
//!
//! Wire output must stay byte-identical: each schema is the exact `json!` block (hoisted into
//! [`schemas`](super::schemas) verbatim), and the tool order is the table's. The `tool_snapshot_tests`
//! fixture pins it. Schema keys serialize in authored order: genai turns on serde_json's
//! `preserve_order` for the whole build, so reordering a `json!` block's keys changes the bytes (and
//! the snapshot). Anything a model reads as a key LIST sorts explicitly (`params.rs`).
//!
//! Split: this file is the mechanism (the access classes and the `mcp_tools!` macro);
//! `table.rs` is the data the macro expands. Layering: the table depends on the `actions` handlers and
//! on `schemas`.

use crate::from_app::from_app;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use cmdr_fs::platform_capabilities::PlatformCapabilities;

/// A tool definition: the registry's output type, one `tools/list` element (serde `camelCase`, so
/// `input_schema` serializes as `inputSchema`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub annotations: ToolHints,
}

/// What MCP's tool annotations say about a tool, generated from its [`Access`] so they can't disagree
/// with what `admit` does. `tools/list` carries them; a provider's declaration doesn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolHints {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_only_hint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destructive_hint: Option<bool>,
}

/// What an OS has to offer for a tool to exist there. A tool names one in its table entry
/// (`needs:`), and an OS that doesn't offer it lists no such tool: the model never plans around
/// something that can only refuse. Each maps to one [`PlatformCapabilities`] flag, so every OS
/// answers on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    /// The system's color tags on files.
    ColorTags,
    /// A reading of Cmdr's own memory map.
    MemoryDiagnostics,
    /// A reading of Cmdr's own threads' names and CPU times.
    CpuDiagnostics,
}

impl Needs {
    pub fn met_by(self, offered: &PlatformCapabilities) -> bool {
        match self {
            Needs::ColorTags => offered.color_tags,
            Needs::MemoryDiagnostics => offered.memory_diagnostics,
            Needs::CpuDiagnostics => offered.cpu_diagnostics,
        }
    }

    /// Whether the OS this build runs on offers it.
    pub fn met_here(self) -> bool {
        self.met_by(&(from_app().capabilities)())
    }
}

/// How the agent gets a tool's schema: declared up front, on request, or as one of the two tools
/// that do the requesting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Load {
    /// Declared in full on every call: the tools the everyday flows and the system prompt name.
    Core,
    /// One line in the prompt, the schema on request.
    Deferred,
    /// A tool that's about tools, for the in-process agent only, so `tools/list` leaves it out. The
    /// string is the one-line reason, so the table carries it.
    Meta(&'static str),
}

/// What a tool can reveal about places, declared by every table entry (required, so a new tool can't forget).
/// `policy::admit` reads it for a caller with a grant (`admit_socket`), and the dispatch checks what it says. Every
/// value is hand-listed in `tests/tool_registry_tests/reach.rs`, and the whole column is pinned there, so a new tool's reach is a deliberate choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Names and touches no place.
    Nothing,
    /// Reads and changes only under its declared path fields, which the door checks against the scope.
    Inputs,
    /// Acts on or reveals a pane, so it needs that pane's folder inside the scope. Its answer never names a
    /// folder outside, and a tool that navigates is judged at its destination too.
    Pane,
    /// Names places it wasn't given, and filters every row by the caller's scope itself.
    Filters,
    /// Can't keep to a scope yet, so every socket caller is refused. The string is the one-line reason.
    Unscoped(&'static str),
}

/// What a tool does, whoever calls it. [`admit`](super::policy::admit) reads this and nothing else to
/// decide who may run it. It's registry metadata: `tools/list` shows it only as [`ToolHints`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Reads state and mutates nothing.
    Read,
    /// Reads inside file contents, or image-derived text. Exactly [`Access::Read`] for the agent, and
    /// direct mode only for an outside client. Authored by hand into
    /// `EXPECTED_READ_CONTENTS_TOOL_NAMES`, because it's the class that decides what an outside client
    /// can read through Cmdr's Full Disk Access.
    ReadContents,
    /// Stages a proposal and opens a review surface for the user. Mutates nothing: no filesystem
    /// write, no silent config change. **The agent can propose; only the user can approve** —
    /// approval originates in the frontend as a user action, and there is no tool that approves a
    /// proposal. A `Propose` tool is authored by hand into the test allowlist
    /// (`EXPECTED_PROPOSE_TOOL_NAMES`), because no structural check can prove a handler doesn't
    /// mutate.
    Propose,
    /// Writes inside the agent's OWN memory folder (`<data-dir>/ai/memory/`), and nowhere else. An
    /// outside client gets it only in direct mode.
    ///
    /// Authored by hand into `EXPECTED_MEMORY_TOOL_NAMES` for the same reason [`Access::Propose`] is:
    /// no structural check can prove a handler stays in the jail, so a human has to put the name there
    /// having read it. ❌ It must never be acquired as a side effect of editing a registry line.
    ///
    /// The containment itself is `cmdr-agent-memory`'s jail, not this tag.
    Memory,
    /// Opens a session to a place the user saved, with credentials the user stored. Adds or
    /// edits no file, server, account, credential, pin, or setting; the saved place's own
    /// connection bookkeeping updates the way a user's connect updates it.
    ///
    /// Authored by hand into `EXPECTED_SESSION_TOOL_NAMES` for the same reason [`Access::Memory`] is:
    /// no structural check can prove a handler dials only a saved place. Only on a turn the user
    /// started, since a background connect can wake a sleeping NAS for a digest nobody asked for.
    Session,
    /// Changes what's on screen, never data: navigation, cursor, selection, tabs, view, and queue
    /// steering. Only on a turn the user started.
    AppState,
    /// Opens a dialog or editor a person must confirm; the handler can't start the operation. Only on
    /// a turn the user started. Hand-allowlisted (`EXPECTED_INITIATE_TOOL_NAMES`).
    Initiate,
    /// Writes with no confirmation, the ONE written exception to "nothing writes without a person":
    /// `create_folder_in_pane` and `create_file_in_pane` with a name, and `tag_in_pane`, which `operations_rollback` undoes from the
    /// operation log. Only on a turn the user started.
    /// Hand-allowlisted (`EXPECTED_LIGHT_WRITE_TOOL_NAMES`).
    LightWrite,
    /// Runs only after a person confirms an Ask, and on a turn the user started. Hand-allowlisted
    /// (`EXPECTED_SENSITIVE_TOOL_NAMES`).
    Sensitive,
    /// The handshake an outside agent on the agent socket uses to ask a person for a grant (`request_access`).
    /// Names no place and reveals nothing but the agent's own standing, so it's the one access a caller with no
    /// grant can run. Socket callers only: Ask Cmdr and the HTTP door refuse it (`socketOnly`). No tool declares it
    /// until G6a, and it'll be hand-allowlisted then.
    GrantRequest,
    /// Reads something only Ask Cmdr may know, on a turn the user started. An outside client isn't told
    /// the tool exists: it's off `tools/list`, and a call to it is an unknown tool, direct mode
    /// included. Hand-allowlisted (`EXPECTED_ASK_CMDR_ONLY_TOOL_NAMES`). The string is the one-line
    /// reason, so the table carries it.
    AskCmdrOnly(&'static str),
    /// Never the agent, and an outside client only in direct mode
    /// ([`policy::direct_mode`](super::policy::direct_mode)). The string is the one-line reason, so
    /// the table carries it.
    DevOnly(&'static str),
}

impl Access {
    /// The MCP annotations this class earns. A client that trusts `destructiveHint: false` skips its
    /// own prompt, so a class is destructive whenever what it starts could lose something.
    pub(crate) fn hints(self) -> ToolHints {
        let (read_only_hint, destructive_hint) = match self {
            Access::Read | Access::ReadContents | Access::AskCmdrOnly(_) => (Some(true), None),
            Access::Propose | Access::Memory | Access::Session | Access::AppState | Access::LightWrite => {
                (None, Some(false))
            }
            Access::Initiate | Access::Sensitive | Access::DevOnly(_) => (None, Some(true)),
            Access::GrantRequest => (None, Some(false)),
        };
        ToolHints {
            read_only_hint,
            destructive_hint,
        }
    }
}

/// Properties only Ask Cmdr may send, by tool: left out of the schema an outside client lists, and
/// refused as unknown when one sends it anyway.
///
/// `sshHost` answers from the user's SSH config, whose names an outside client never gets
/// (`list_ssh_hosts`): the property would tell it they're there to ask about.
const ASK_CMDR_ONLY_PROPERTIES: &[(&str, &str)] = &[("propose_server", "sshHost")];

/// The refusal of a name that's no tool to this caller, whatever the reason. A tool's old name hears the new one.
pub(super) fn unknown_tool(name: &str) -> crate::ToolError {
    crate::renamed::refuse_a_gone_name(name).err().unwrap_or_else(|| {
        crate::ToolError::refused(crate::refusal_tokens::UNKNOWN_TOOL, format!("Unknown tool: {name}"))
    })
}

/// `name`'s schema as an outside client may see it.
pub(super) fn outside_schema(name: &str, mut schema: Value) -> Value {
    for (_, property) in ASK_CMDR_ONLY_PROPERTIES.iter().filter(|(tool, _)| *tool == name) {
        if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            properties.shift_remove(*property);
        }
    }
    schema
}

/// Declarative tool table → `get_all_tools`, `execute_tool`, `ToolId`, `tool_access`, and `tool_schema`.
///
/// Entry form:
/// `"name" => { id: <Variant>, brief, desc, schema, subject: .., access: .., reach: .., cli: .., load: .., run: <shape> <handler-path> }`.
///
/// `cli` is the tool's `cmdr <verb>`, or why it has none (`cli.rs`).
///
/// `ask` names a [`Sensitive`](Access::Sensitive) tool's plan: an `async fn(app, ctx, params) -> AskPlan` the
/// dispatch runs ahead of the handler, and again after a yes (`ask.rs`).
///
/// `id` becomes the entry's [`ToolId`](super::ToolId) variant. `brief` is the one line (at most 100
/// characters, test-capped) a model reads for a tool it hasn't loaded in full. `desc` is what it reads
/// once it has.
///
/// The `run` shape tag selects how the generated dispatch calls the handler, sidestepping
/// `macro_rules!` hygiene (call-site idents from the table can't bind to the def-site fn params,
/// so the shape helper passes the macro's own `app`/`params`/`name` positionally):
///
/// - `app_params` — `handler(app, params).await` (async; most tools).
/// - `app_only` — `handler(app).await` (async; no params: `toggle_hidden`, …).
/// - `params_only` — `handler(params).await` (async; no `app`: `search`, `favorites`, …).
/// - `sync_app` — `handler(app)` (sync; `quit`, `switch_pane`, `swap_panes`).
/// - `sync_app_params` — `handler(app, params)` (sync; `remove_manual_server`).
/// - `nav` / `nav_params` — `handler(app, name)` / `handler(app, ctx, name, params)` for the nav
///   family, which routes several tools through one handler by passing the tool name as a literal.
/// - `ctx_params` — `handler(app, ctx, params).await`, for a tool that needs to know who's calling:
///   the [`ToolCtx`](super::policy::ToolCtx) with its caller, cancel token, and thread.
/// - `host_params` — `handler(&host, &call, params).await` for a `cmdr-agent-tools` handler: the
///   app's `Host` and the call's `CallCtx` from [`hosted`](super::hosted), and the crate's answer
///   mapped back to a `ToolResult` there.
///
/// Sync arms deliberately don't `.await` (the handlers are sync), matching the hand-written
/// dispatch this replaced.
macro_rules! mcp_tools {
    ( $( $name:literal => {
        id: $id:ident,
        brief: $brief:expr,
        desc: $desc:expr,
        schema: $schema:expr,
        subject: $subject:expr,
        access: $access:expr,
        reach: $reach:expr,
        cli: $cli:expr,
        load: $load:expr,
        $( needs: $needs:expr, )?
        $( ask: $ask:path, )?
        run: $shape:tt $path:path
    } ),* $(,)? ) => {
        /// [`ToolId`] alone, so `cmdr_agent::llm::types` can hold one without reaching the handlers: a
        /// module of its own is what stops `tools` and `cmdr-agent` welding into one tangle
        /// (`DETAILS.md` § What's left of the cycle).
        pub(crate) mod tool_id {
            use crate::subject::SubjectSpec;

            /// A tool's typed name, one variant per table entry.
            ///
            /// [`ToolId::Unrecognized`] holds any name outside the table: a provider returns each tool
            /// call's name as a raw string, and a hallucinated or mistyped one has to stay representable
            /// for the transparent UI and the typed refusal. It carries no dispatch path. A name in the
            /// table parses as known whether or not the agent may run it: that's the gate's call
            /// (`cmdr_agent::tool_gate`), never this parse's.
            ///
            /// Serializes transparently as its wire name (a bare string), so the DB token, the genai
            /// `fn_name`, and the IPC form are one identical value. A stored name reloads through the
            /// same parse, so a thread that once asked for a tool keeps that tool's line.
            #[derive(Debug, Clone, PartialEq, Eq, Hash)]
            pub enum ToolId {
                $( $id, )*
                /// A name outside the table. Always refused by dispatch.
                Unrecognized(String),
            }

            impl ToolId {
                /// Every table entry, in wire order. Excludes [`ToolId::Unrecognized`] by design: it's
                /// the refusal case, never an entry.
                pub const KNOWN: [ToolId; <[&str]>::len(&[$( $name ),*])] = [ $( ToolId::$id ),* ];

                /// The wire name for this tool: the genai `fn_name`, the DB token, and the IPC
                /// string, all one value.
                pub fn as_wire_name(&self) -> &str {
                    match self {
                        $( ToolId::$id => $name, )*
                        ToolId::Unrecognized(name) => name.as_str(),
                    }
                }

                /// Resolves a raw provider-supplied tool name to a typed [`ToolId`]. Total: a name
                /// outside the table resolves to [`ToolId::Unrecognized`] rather than failing.
                pub fn from_wire_name(name: &str) -> Self {
                    match name {
                        $( $name => ToolId::$id, )*
                        other => ToolId::Unrecognized(other.to_string()),
                    }
                }

                /// True for a table entry. Says nothing about who may run it.
                pub fn is_known(&self) -> bool {
                    !matches!(self, ToolId::Unrecognized(_))
                }

                /// True when the provider named no function at all. A nameless call is never a real
                /// invocation: nothing can dispatch it, and providers that validate the field reject
                /// it on replay, so both directions of `genai_impl` drop it rather than carry it.
                pub fn is_nameless(&self) -> bool {
                    self.as_wire_name().trim().is_empty()
                }

                /// What this tool's line names, or `None` for a name outside the table.
                pub fn subject_spec(&self) -> Option<SubjectSpec> {
                    match self {
                        $( ToolId::$id => Some($subject), )*
                        ToolId::Unrecognized(_) => None,
                    }
                }

                /// This tool's one-line summary, or `None` for a name outside the table.
                pub(crate) fn brief(&self) -> Option<&'static str> {
                    match self {
                        $( ToolId::$id => Some($brief), )*
                        ToolId::Unrecognized(_) => None,
                    }
                }
            }

            impl serde::Serialize for ToolId {
                fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                    serializer.serialize_str(self.as_wire_name())
                }
            }

            impl<'de> serde::Deserialize<'de> for ToolId {
                fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                    let name = <String as serde::Deserialize>::deserialize(deserializer)?;
                    Ok(ToolId::from_wire_name(&name))
                }
            }
        }
        pub use tool_id::ToolId;

        /// Every entry in table order: what the views below filter.
        pub fn table_tools() -> Vec<Tool> {
            vec![$(
                Tool {
                    name: $name.into(),
                    description: $desc.into(),
                    input_schema: $schema,
                    annotations: ($access).hints(),
                },
            )*]
        }

        /// What an outside client lists on this OS: every tool it offers, in table order, but
        /// `Meta` and `AskCmdrOnly` entries.
        pub fn get_all_tools() -> Vec<Tool> {
            tools_listed(Needs::met_here)
        }

        /// [`get_all_tools`] for an OS that answers `offered` for each need.
        pub fn tools_listed(offered: impl Fn(Needs) -> bool) -> Vec<Tool> {
            table_tools()
                .into_iter()
                .filter(|tool| !ask_cmdr_alone(&tool.name))
                .filter(|tool| tool_needs(&tool.name).is_none_or(&offered))
                .map(|tool| Tool {
                    input_schema: super::registry::outside_schema(&tool.name, tool.input_schema),
                    ..tool
                })
                .collect()
        }

        /// Whether the tool is the in-process agent's alone: to an outside client it's no tool at all.
        pub fn ask_cmdr_alone(name: &str) -> bool {
            matches!(tool_load(name), Some(Load::Meta(_)))
                || matches!(tool_access(name), Some(Access::AskCmdrOnly(_)))
        }

        /// What the OS has to offer for this tool to exist there, or `None` for a tool every OS
        /// runs (and for an unknown name).
        pub fn tool_needs(name: &str) -> Option<Needs> {
            match name {
                $( $name => mcp_tools!(@needs $( $needs )?), )*
                _ => None,
            }
        }

        /// Whether this OS offers the tool. `false` makes it no tool at all here: off every list,
        /// and "Unknown tool" to a call.
        pub fn tool_offered(name: &str) -> bool {
            tool_needs(name).is_none_or(Needs::met_here)
        }

        /// How the agent gets this tool's schema, or `None` for an unknown name.
        pub(crate) fn tool_load(name: &str) -> Option<Load> {
            match name {
                $( $name => Some($load), )*
                _ => None,
            }
        }

        /// The access class for a tool, or `None` for an unknown name: all [`admit`](super::policy::admit)
        /// ever reads about a tool.
        pub fn tool_access(name: &str) -> Option<Access> {
            match name {
                $( $name => Some($access), )*
                _ => None,
            }
        }

        /// The reach for a tool, or `None` for an unknown name.
        pub fn tool_reach(name: &str) -> Option<Reach> {
            match name {
                $( $name => Some($reach), )*
                _ => None,
            }
        }

        /// What the tool is on the command line, or `None` for an unknown name. Test builds alone read the
        /// column (`cli.rs`).
        #[cfg(test)]
        pub(crate) fn tool_cli(name: &str) -> Option<Cli> {
            match name {
                $( $name => {
                    const CLI: Cli = $cli;
                    Some(CLI)
                } )*
                _ => None,
            }
        }

        /// Whether this tool names an `ask` plan. A test pins it to `Sensitive`, both ways.
        pub fn tool_has_ask_plan(name: &str) -> bool {
            match name {
                $( $name => mcp_tools!(@has_plan $( $ask )?), )*
                _ => false,
            }
        }

        /// The input schema a tool declares, or `None` for an unknown name, so [`validate_params`]
        /// gates a call against exactly what the caller was told the tool takes.
        pub fn tool_schema(name: &str) -> Option<Value> {
            match name {
                $( $name => Some($schema), )*
                _ => None,
            }
        }

        /// Refuse a params object its tool's own declared schema doesn't allow, before a handler
        /// reads a single field off it.
        ///
        /// Handlers pluck fields off the raw value, so without this an undeclared property is
        /// swallowed in silence and the call runs as something the caller never asked for. What the
        /// check does and (just as deliberately) doesn't look at: `params.rs`. An unknown name passes
        /// through untouched: the dispatch paths refuse it on their own, with their own wording. But for a name
        /// a tool used to have, which is refused as `toolRenamed`, with the new one in `renamedTo`.
        pub fn validate_params(name: &str, params: &Value) -> Result<(), ToolError> {
            match tool_schema(name) {
                Some(schema) => params::gate(name, &schema, params),
                None => super::renamed::refuse_a_gone_name(name),
            }
        }

        /// [`validate_params`] against the schema THIS caller was shown.
        fn validate_params_from(
            caller: super::policy::Caller,
            name: &str,
            params: &Value,
        ) -> Result<(), ToolError> {
            match (caller, tool_schema(name)) {
                (super::policy::Caller::Agent { .. }, _) | (_, None) => validate_params(name, params),
                (_, Some(schema)) => params::gate(name, &super::registry::outside_schema(name, schema), params),
            }
        }

        /// The dispatch, for both callers. [`admit`](super::policy::admit) decides first, so a refused
        /// call never reaches a schema check, a person, or a handler. A name outside the table refuses
        /// as `unknownTool`, or `toolRenamed` for a name a tool used to have. Generic over `Runtime`.
        pub async fn execute_tool<R: tauri::Runtime>(
            app: &tauri::AppHandle<R>,
            ctx: &ToolCtx,
            name: &str,
            params: &Value,
        ) -> ToolResult {
            let Some(access) = tool_access(name) else {
                return Err(super::registry::unknown_tool(name));
            };
            // Not a tool on this OS, for either caller: its handler has nothing to call.
            if !tool_offered(name) {
                return Err(super::registry::unknown_tool(name));
            }
            // Not on an outside client's list, so to that client it isn't a tool at all.
            if matches!(
                ctx.caller(),
                super::policy::Caller::External { .. } | super::policy::Caller::Socket { .. }
            ) && ask_cmdr_alone(name)
            {
                return Err(super::registry::unknown_tool(name));
            }
            let mut facts = super::policy::CallFacts {
                access,
                reach: tool_reach(name).unwrap_or(Reach::Unscoped("not in the table")),
                pane_inside: None,
                write: None,
            };
            // Only under a grant, where `admit` asks where the pane is. The turn is held to the end of the call.
            let _turn = super::granted::pane_turn(ctx, &facts, name).await?;
            let mut held = None;
            if ctx.scope().is_some() && super::granted::asks_about_the_pane(&facts) {
                validate_params_from(ctx.caller(), name, params)?;
                held = super::granted::judge_the_pane(app, ctx, name, params, &mut facts).await?;
            }
            let verdict = super::policy::admit(ctx.caller(), &facts);
            if let super::policy::Verdict::Refuse(refusal) = verdict {
                return Err(refusal.into_error(name));
            }
            validate_params_from(ctx.caller(), name, params)?;
            // Every path input as the volume answers it (`agent_path.rs`), before a person is
            // asked about it or a handler reads it: no handler sees an agent's raw path text. Under a
            // grant, the door that keeps each one inside it (`granted.rs`).
            let granted = matches!(
                ctx.caller(),
                super::policy::Caller::Socket { standing: cmdr_grants::Standing::Granted { .. } }
            );
            let cleared = if granted {
                Some(super::granted::clear(app, ctx, name, params, &facts, verdict).await?)
            } else {
                None
            };
            let typed;
            let walked;
            let (params, ctx, verdict): (&Value, &ToolCtx, _) = match cleared {
                Some(cleared) => {
                    typed = std::borrow::Cow::Owned(cleared.params);
                    walked = ctx.having_walked(cleared.walked).having_asked(cleared.asked).holding(held);
                    (&typed, &walked, cleared.verdict)
                }
                None => {
                    typed = super::agent_path::typed_params(name, params).await?;
                    (&typed, ctx, verdict)
                }
            };
            match verdict {
                super::policy::Verdict::Allow | super::policy::Verdict::Ask => {}
                // A judged write's verdicts, acted on above for the one caller that gets them. Anywhere else
                // nothing may run on one.
                super::policy::Verdict::PlanFirst
                | super::policy::Verdict::Queue(_)
                | super::policy::Verdict::Refuse(_) => {
                    return Err(super::policy::Refusal::NeedsPerson.into_error(name));
                }
            }
            // An `Ask` with no plan to ask with would run the handler unasked: refuse instead.
            if let Some(refusal) = super::policy::ask_without_plan(verdict, tool_has_ask_plan(name)) {
                return Err(refusal.into_error(name));
            }
            // Ahead of the handler and after the schema, so a malformed call never reaches a person.
            let asked = if verdict == super::policy::Verdict::Ask {
                match name {
                    $( $name => mcp_tools!(@ask [$( $ask )?] app, ctx, params), )*
                    _ => None,
                }
            } else {
                None
            };
            let confirmed;
            let ctx = if asked.is_some() {
                confirmed = ctx.clone().having_asked(asked);
                &confirmed
            } else {
                ctx
            };
            let answer = match name {
                $( $name => mcp_tools!(@call $shape $path, $name, app, ctx, params), )*
                _ => Err(super::registry::unknown_tool(name)),
            };
            if answer.is_ok() {
                super::policy::note_content_read(ctx.caller(), name, access);
            }
            answer
        }
    };

    (@needs) => { None };
    (@needs $n:expr) => { Some($n) };
    (@has_plan) => { false };
    (@has_plan $p:path) => { true };
    (@ask [] $app:ident, $ctx:ident, $params:ident) => { None };
    (@ask [$p:path] $app:ident, $ctx:ident, $params:ident) => {
        super::ask::gate($app, $ctx.caller().initiator(), &$ctx.cancel, || $p($app, $ctx, $params)).await?
    };

    // Handler-shape arms: each evaluates to a `ToolResult`. Sync handlers deliberately
    // don't `.await`. `app`/`ctx`/`params`/`name` are passed positionally from the generated
    // dispatch (the macro's own body context) so `macro_rules!` hygiene never bites.
    (@call app_params      $p:path, $name:literal, $app:ident, $ctx:ident, $params:ident) => { $p($app, $params).await };
    (@call app_only        $p:path, $name:literal, $app:ident, $ctx:ident, $params:ident) => { $p($app).await };
    (@call params_only     $p:path, $name:literal, $app:ident, $ctx:ident, $params:ident) => { $p($params).await };
    (@call sync_app        $p:path, $name:literal, $app:ident, $ctx:ident, $params:ident) => { $p($app) };
    (@call sync_app_params $p:path, $name:literal, $app:ident, $ctx:ident, $params:ident) => { $p($app, $params) };
    (@call nav             $p:path, $name:literal, $app:ident, $ctx:ident, $params:ident) => { $p($app, $name).await };
    (@call nav_params      $p:path, $name:literal, $app:ident, $ctx:ident, $params:ident) => { $p($app, $ctx, $name, $params).await };
    (@call ctx_params      $p:path, $name:literal, $app:ident, $ctx:ident, $params:ident) => { $p($app, $ctx, $params).await };
    (@call host_params     $p:path, $name:literal, $app:ident, $ctx:ident, $params:ident) => {
        super::hosted::tool_result($p(&super::hosted::host($app), &super::hosted::call_ctx($ctx), $params).await)
    };
}
