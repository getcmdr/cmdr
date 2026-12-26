//! A granted agent for the cells: a home of the test's own (real folders and links), a scope over it
//! from the one test-only granted lookup, and a host whose Full Disk Access seam records every place a
//! walk is about to look at. The door, the dispatch, and `list_dir`'s own gate all ask that seam right
//! before an `lstat`, so its record is the count of what was touched.
//!
//! Nothing here makes a grant in an app: the lookup is built, no book is written.

use cmdr_fs::volume::VolumeId;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use cmdr_agent_tools::place::{IndexSources, VolumeFact, VolumeFacts, VolumeKind};
use cmdr_agent_tools::{DiskAccess, DiskAccessFact, Host, IndexReads, OperationCredit, OperationLogReads};
use cmdr_grants::{
    AgentKey, AgentLabel, AgentRecord, Allowance, BroadPlaces, Grant, GrantLimits, GrantPlaces, GrantSet, HomeRow,
    IdentityLevel, KeyBy, LentFolder, NameSource, PhysicalPath, PickedFolder, ResolvedScope, SignerFact, UnixMillis,
    Until,
};
use cmdr_operation_log::types::OperationId;
use cmdr_operations::Operations;
use cmdr_operations::testing::{CollectorEventSink, TestOperationLog};
use serde_json::Value;
use tauri::test::{MockRuntime, mock_app};
use tauri::{App, Listener, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio_util::sync::CancellationToken;

use super::registry_volumes::RegistryVolumes;
use crate::grants::agent_ops::agent_ops;
use crate::test_support::TestDir;
use cmdr_agent_tools::granted::{AgentCall, Lookup};
use cmdr_agent_tools::granted::{AgentScope, HostFacts, KnownFolders, Os, carve_outs, lent_folders, read_ground};
use cmdr_tools::testing::ask::{ToolAskRegistry, ToolAskResponse};
use cmdr_tools::testing::budget::MAX_TOOL_RESULT_TOKENS;
use cmdr_tools::testing::hosted::content_gate::{AppContentGate, protected_entries};
use cmdr_tools::testing::hosted::index_reads::AppIndexReads;
use cmdr_tools::testing::hosted::operation_credit::AppOperationCredit;
use cmdr_tools::testing::hosted::test_host::{FixedFacts, NoIndex};
use cmdr_tools::testing::sensitive::AppNeverGrantable;
use cmdr_tools::testing::{ToolCtx, ToolResult, execute_tool};
use cmdr_ui_state::PaneStateStore;
use cmdr_ui_state::dialog_state::SoftDialogTracker;
use cmdr_ui_state::pane_state::PaneState;

/// Every place a walk was about to look at, in order.
#[derive(Clone, Default)]
pub(super) struct Touched(Arc<Mutex<Vec<PathBuf>>>);

impl Touched {
    pub(super) fn all(&self) -> Vec<PathBuf> {
        self.0.lock().expect("no poison in a test").clone()
    }

    pub(super) fn clear(&self) {
        self.0.lock().expect("no poison in a test").clear();
    }

    /// How often a walk looked at `place` itself.
    pub(super) fn count(&self, place: &Path) -> usize {
        self.all().iter().filter(|touched| *touched == place).count()
    }

    /// The places at or below `folder`.
    pub(super) fn under(&self, folder: &Path) -> Vec<PathBuf> {
        self.all()
            .into_iter()
            .filter(|place| place.starts_with(folder))
            .collect()
    }
}

impl DiskAccess for Touched {
    fn before_touch(&self, place: &Path) -> DiskAccessFact {
        self.0.lock().expect("no poison in a test").push(place.to_path_buf());
        DiskAccessFact::Open
    }

    fn after_denial(&self, _place: &Path) -> DiskAccessFact {
        DiskAccessFact::Open
    }

    fn holds_full_disk_access(&self) -> bool {
        true
    }
}

/// What a person allowed.
pub(super) struct Given {
    pub(super) places: GrantPlaces,
    pub(super) contents: bool,
}

impl Given {
    /// The Home row with these lent folders ticked, and no contents.
    pub(super) fn home(lent: &[LentFolder]) -> Self {
        Self {
            places: GrantPlaces::Broad {
                places: BroadPlaces {
                    home: HomeRow::On {
                        lent: BTreeSet::from_iter(lent.iter().copied()),
                    },
                    ..BroadPlaces::NONE
                },
            },
            contents: false,
        }
    }

    /// One picked folder on the boot disk.
    pub(super) fn picked(path: &Path) -> Self {
        Self {
            places: GrantPlaces::Picked {
                folders: vec![PickedFolder {
                    volume: cmdr_fs::volume::root_volume_id(),
                    path: PhysicalPath::new(path).expect("an absolute path"),
                }],
            },
            contents: false,
        }
    }

    pub(super) fn with_contents(self) -> Self {
        Self { contents: true, ..self }
    }
}

/// A home, an agent with a grant over it, and an app to call tools in.
pub(super) struct Rig {
    pub(super) app: App<MockRuntime>,
    pub(super) touched: Touched,
    pub(super) log: TestOperationLog,
    root: PathBuf,
    scope: AgentScope,
    volumes: VolumeFacts,
    window: Arc<Mutex<Window>>,
    engine: Operations,
    credits: Arc<AppOperationCredit>,
    _dir: TestDir,
}

/// The rig's journal, as the job tools open it.
struct RigJournal(PathBuf);

impl OperationLogReads for RigJournal {
    fn open_read(&self) -> Result<Option<rusqlite::Connection>, String> {
        cmdr_operation_log::store::open_read_connection(&self.0)
            .map(Some)
            .map_err(|e| e.to_string())
    }
}

/// What the window does when it's asked where its panes are.
#[derive(Clone)]
pub(super) enum Window {
    /// The mirror is right: it answers what the store holds.
    AsMirrored,
    /// It shows this, and pushes it when asked, whatever the store held until then.
    Shows(Box<Shown>),
    /// It says the left pane is here, and its push never lands.
    SaysLeftIsAt(String),
    /// It can't say.
    Breaks,
}

/// Both panes, and the one with focus.
#[derive(Clone)]
pub(super) struct Shown {
    pub(super) focused: &'static str,
    pub(super) left: PaneState,
    pub(super) right: PaneState,
}

/// The home every rig starts with.
const FOLDERS: &[&str] = &[
    "Work/reports",
    "Documents",
    "Downloads",
    "Desktop",
    "Pictures",
    "Library/Preferences",
    ".Trash",
    ".ssh",
];

/// A rig with a window, ready for a question.
pub(super) fn rig(label: &str, given: Given) -> Rig {
    rig_with(label, |_| given, |_| {})
}

/// [`rig`] with the grant over the rig's own folders, and more volumes mounted.
pub(super) fn rig_with(label: &str, given: impl FnOnce(&Path) -> Given, more: impl FnOnce(&mut Mounts<'_>)) -> Rig {
    rig_reading(label, given, more, Arc::new(NoIndex))
}

/// [`rig`] whose tools read the app's own drive index, for a cell that builds one.
pub(super) fn rig_reading_the_index(label: &str, given: Given) -> Rig {
    rig_reading(label, |_| given, |_| {}, Arc::new(AppIndexReads))
}

fn rig_reading(
    label: &str,
    given: impl FnOnce(&Path) -> Given,
    more: impl FnOnce(&mut Mounts<'_>),
    index: Arc<dyn IndexReads>,
) -> Rig {
    crate::test_support::ensure_scratch_root_volume();
    crate::host_wiring::file_tools::connect();
    let dir = TestDir::new(&format!("granted-{label}"));
    let root = dir.canonicalize().expect("a real path");
    let home = root.join("home");
    for folder in FOLDERS {
        std::fs::create_dir_all(home.join(folder)).expect("a folder");
    }
    let mut volumes = VolumeFacts {
        volumes: vec![volume("root", "/", VolumeKind::Local)],
        mount_areas: vec!["/Volumes".into()],
    };
    let mut mounts = Mounts {
        root: &root,
        volumes: &mut volumes,
        points: vec![PathBuf::from("/")],
        connections: Vec::new(),
    };
    more(&mut mounts);
    let (points, connections) = (mounts.points, mounts.connections);
    // A Mac's home, on every OS the cells run on: its rules are the strictest.
    let (places, ground) = read_ground(HostFacts {
        volumes: &volumes,
        walkable: &|id| !connections.iter().any(|connection| connection == id),
        mounts: Some(points),
        lent: lent_folders(Os::Macos, &home, KnownFolders::default()),
        carve_outs: carve_outs(Os::Macos, &home),
        home: home.clone(),
    })
    .expect("a home to stand on");

    let given = given(&root);
    let agent = Arc::new(agent(Rig::AGENT));
    let mut set = GrantSet::new();
    set.insert(AgentRecord::Allowed(Grant {
        key: agent.key.clone(),
        label: agent.label.clone(),
        allowance: Allowance {
            places: given.places,
            contents: given.contents,
        },
        until: Until::Forever,
        made: UnixMillis(0),
        changed: UnixMillis(0),
    }))
    .expect("room for one grant");
    let resolved = ResolvedScope::for_agent(
        &set,
        &agent.key,
        UnixMillis(1),
        &GrantLimits::default(),
        places,
        Arc::new(AppNeverGrantable::now()),
    )
    .expect("a live grant has a scope");

    let touched = Touched::default();
    let log = TestOperationLog::opened(&format!("granted-{label}"));
    let engine = crate::operations_host::test_engine_journaling_protecting(
        &log,
        protected_entries(),
        Arc::new(CollectorEventSink::new()),
    );
    let disk = crate::volume_registry::get_volume_manager()
        .get("root")
        .expect("the scratch disk is registered");
    let credits = Arc::new(AppOperationCredit::over(engine.clone(), Arc::clone(agent_ops())));
    let mut host = Host::builder(crate::volume_host::host().runtime(), MAX_TOOL_RESULT_TOKENS)
        .engine(engine.clone())
        .log_reads(Arc::new(RigJournal(log.db().to_path_buf())))
        .operation_credit(Arc::clone(&credits) as Arc<dyn OperationCredit>)
        .days(Arc::new(cmdr_agent_tools::zone::SystemZone))
        .name_order(Arc::new(crate::operations_host::name_order::AppNameOrder))
        .volume_facts(Arc::new(FixedFacts(volumes.clone())))
        .disk_access(Arc::new(touched.clone()))
        .index_reads(index)
        .live_listing(Arc::new(RegistryVolumes::of("root", disk)))
        .content_gate(Arc::new(AppContentGate))
        .settled_ops(Arc::new(cmdr_tools::testing::hosted::settled_ops::AppSettledOps))
        .live_search(cmdr_tools::testing::hosted::live_search_for_test());
    if let Some(tags) = cmdr_tools::testing::hosted::tag_writer_for_test() {
        host = host.tags(tags);
    }
    let host = host.build();

    let app = mock_app();
    app.manage(ToolAskRegistry::default());
    app.manage(SoftDialogTracker::new());
    app.manage(PaneStateStore::new());
    cmdr_tools::testing::hosted::stand_in_for_test(app.handle(), host);
    WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
        .build()
        .expect("a mock window");
    app.state::<SoftDialogTracker>().register_known(Vec::new());
    let window = Arc::new(Mutex::new(Window::AsMirrored));
    answer_for_the_window(&app, &window);
    Rig {
        app,
        touched,
        log,
        root,
        scope: AgentScope::new(Arc::new(resolved), ground),
        volumes,
        window,
        engine,
        credits,
        _dir: dir,
    }
}

/// Plays the window's half of the round trips a pane tool makes before it acts.
fn answer_for_the_window(app: &App<MockRuntime>, window: &Arc<Mutex<Window>>) {
    use tauri::Emitter;
    for event in ["mcp-panes-now", "mcp-sync-state", "mcp-scroll-to"] {
        let (handle, window) = (app.handle().clone(), window.clone());
        app.listen_any(event, move |asked| {
            let asked: Value = serde_json::from_str(asked.payload()).expect("a payload");
            let store = handle.state::<PaneStateStore>();
            let window = window.lock().expect("no poison in a test").clone();
            if let Window::Shows(shown) = &window {
                store.set_left(shown.left.clone());
                store.set_right(shown.right.clone());
            }
            let (focused, left) = match &window {
                Window::Shows(shown) => (shown.focused.to_string(), shown.left.path.clone()),
                Window::SaysLeftIsAt(left) => (store.get_focused_pane(), left.clone()),
                Window::AsMirrored | Window::Breaks => (store.get_focused_pane(), store.get_left().path),
            };
            let answer = serde_json::json!({
                "requestId": asked["requestId"],
                "ok": !matches!(window, Window::Breaks),
                "focused": focused,
                "left": left,
                "right": store.get_right().path,
            });
            handle.emit("mcp-response", answer).expect("the answer goes out");
        });
    }
}

/// What a rig mounts besides the disk home is on.
pub(super) struct Mounts<'a> {
    pub(super) root: &'a Path,
    volumes: &'a mut VolumeFacts,
    points: Vec<PathBuf>,
    connections: Vec<String>,
}

impl Mounts<'_> {
    /// A volume Cmdr knows, mounted at `at` under the rig's folder.
    pub(super) fn known(&mut self, id: &str, kind: VolumeKind, at: &str) {
        let at = self.root.join(at);
        std::fs::create_dir_all(&at).expect("a mount point");
        self.volumes.volumes.push(volume(id, &at.to_string_lossy(), kind));
        self.points.push(at);
    }

    /// A volume mounted at `at` that was at `from` before: the resolver moves a path under the old root.
    pub(super) fn moved(&mut self, id: &str, from: &str, at: &str) {
        self.known(id, VolumeKind::Local, at);
        let from = self.root.join(from).to_string_lossy().into_owned();
        if let Some(volume) = self.volumes.volumes.last_mut() {
            volume.earlier_roots.push(from);
        }
    }

    /// The same, reached through Cmdr's own connection: links there are the server's.
    pub(super) fn connection(&mut self, id: &str, kind: VolumeKind, at: &str) {
        self.known(id, kind, at);
        self.connections.push(id.to_string());
    }

    /// Something mounted that Cmdr doesn't know.
    pub(super) fn stranger(&mut self, at: &str) {
        let at = self.root.join(at);
        std::fs::create_dir_all(&at).expect("a mount point");
        self.points.push(at);
    }

    /// A volume Cmdr knows that isn't connected right now.
    pub(super) fn away(&mut self, id: &str, kind: VolumeKind, root: &str) {
        self.volumes.volumes.push(VolumeFact {
            live: false,
            ..volume(id, root, kind)
        });
    }

    /// A server, rooted at a scheme path.
    pub(super) fn server(&mut self, id: &str, kind: VolumeKind, root: &str) {
        self.volumes.volumes.push(volume(id, root, kind));
    }
}

pub(super) fn volume(id: &str, root: &str, kind: VolumeKind) -> VolumeFact {
    VolumeFact {
        id: VolumeId::from_wire(id),
        name: format!("Test {id}"),
        kind,
        root: root.into(),
        live: true,
        connection_state: None,
        earlier_roots: Vec::new(),
        index: IndexSources::none(&VolumeId::from_wire(id)),
        share: None,
    }
}

/// The agent running the program at `exe`.
fn agent(exe: &str) -> AgentCall {
    AgentCall::new(
        AgentKey {
            level: IdentityLevel::CommandLine,
            by: KeyBy::Executable {
                path: exe.into(),
                signer: None,
            },
        },
        AgentLabel {
            name: exe.trim_start_matches("/bin/").into(),
            name_source: NameSource::FileName,
            folder: Some("/bin".into()),
            signer: SignerFact::NotSigned,
            runtime: None,
            parent: None,
            client_name: None,
        },
    )
}

impl Rig {
    pub(super) fn home(&self, below: &str) -> PathBuf {
        self.root.join("home").join(below)
    }

    pub(super) fn at(&self, below: &str) -> PathBuf {
        self.root.join(below)
    }

    pub(super) fn text(&self, below: &str) -> String {
        self.home(below).to_string_lossy().into_owned()
    }

    pub(super) fn scope(&self) -> &AgentScope {
        &self.scope
    }

    /// What the window does from now on.
    pub(super) fn window(&self, window: Window) {
        *self.window.lock().expect("no poison in a test") = window;
    }

    /// How often `event` reached the window, from now on.
    pub(super) fn heard(&self, event: &'static str) -> Arc<Mutex<Vec<Value>>> {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let into = heard.clone();
        self.app.listen_any(event, move |event| {
            let payload = serde_json::from_str(event.payload()).unwrap_or(Value::Null);
            into.lock().expect("no poison in a test").push(payload);
        });
        heard
    }

    pub(super) fn volumes(&self) -> &VolumeFacts {
        &self.volumes
    }

    /// The program the granted agent runs.
    pub(super) const AGENT: &str = "/bin/test-agent";

    /// The agent's call, as the socket builds one from its lookup.
    pub(super) fn ctx(&self) -> ToolCtx {
        self.ctx_as(Self::AGENT)
    }

    /// The same, for an agent running the program at `exe` under a grant of its own over the same places.
    fn ctx_as(&self, exe: &str) -> ToolCtx {
        ToolCtx::for_socket(
            Lookup::granted_for_test(Arc::new(agent(exe)), self.scope.clone()),
            CancellationToken::new(),
        )
    }

    /// One tool call by another agent than [`Self::AGENT`].
    pub(super) async fn call_as(&self, exe: &str, tool: &str, params: Value) -> ToolResult {
        execute_tool(self.app.handle(), &self.ctx_as(exe), tool, &params).await
    }

    /// The engine the job tools read and steer.
    pub(super) fn engine(&self) -> &Operations {
        &self.engine
    }

    /// Credits a live operation to an agent, as a tool that started it does.
    pub(super) fn credit(&self, exe: &str, operation_id: &OperationId) {
        self.credits.credit(operation_id, &agent(exe).agent_ref());
        self.credits.started(operation_id);
    }

    /// One tool call, through the whole dispatch.
    pub(super) async fn call(&self, tool: &str, params: Value) -> ToolResult {
        execute_tool(self.app.handle(), &self.ctx(), tool, &params).await
    }

    /// The refusal a call gets, whole.
    pub(super) async fn refusal(&self, tool: &str, params: Value) -> cmdr_tools::testing::ToolError {
        match self.call(tool, params).await {
            Err(refusal) => refusal,
            Ok(answer) => panic!("{tool} answered {answer}"),
        }
    }

    /// A person who answers every question with `response`, and what each asked.
    pub(super) fn person(&self, response: ToolAskResponse) -> Arc<Mutex<Vec<Value>>> {
        self.person_after(response, || {})
    }

    /// The same, running `during` while the question is up.
    pub(super) fn person_after(
        &self,
        response: ToolAskResponse,
        during: impl Fn() + Send + Sync + 'static,
    ) -> Arc<Mutex<Vec<Value>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (handle, asked) = (self.app.handle().clone(), seen.clone());
        self.app.listen_any("tool-ask-requested", move |event| {
            let request: Value = serde_json::from_str(event.payload()).expect("a request");
            during();
            let id = request["requestId"].as_str().expect("an id").to_string();
            asked
                .lock()
                .expect("no poison in a test")
                .push(request["facts"].clone());
            handle.state::<ToolAskRegistry>().answer(&id, response.clone());
        });
        seen
    }
}

/// The token a refusal carries.
pub(super) fn token(refusal: &cmdr_tools::testing::ToolError) -> &str {
    refusal
        .data
        .as_ref()
        .and_then(|data| data["refusal"].as_str())
        .unwrap_or_else(|| panic!("a typed refusal: {refusal:?}"))
}
