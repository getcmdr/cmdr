//! Everything the assistant needs of the running app, as one plain set of functions connected once at launch
//! (`host_wiring/agent/`). `agent` names no app module but `tools`, so it can become a crate (#2051,
//! `docs/notes/agent-crate-ties.md`).
//!
//! ❌ No trait here, and nothing the assistant decides: a function reports a fact or does one thing the app owns.
//! Consent and the organization's policy are asked inside [`Ai::model`], in `ai`'s one order.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use cmdr_agent_memory::MemoryStore;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::VolumeId;
use cmdr_main_db::AskCmdrSwitch;
use cmdr_main_db::types::ProposalVerb;
use cmdr_operations::{Operations, WriteOperationError};
use cmdr_search::translate::ManagedAiRefusal;

use super::activity::wire::{ActivitySource, SecurityActivity};
use super::chat::effort::ModelReport;
use super::chat::slot_status::ProviderReadiness;
use super::llm::AgentLlm;

/// A question for the app, asked anew at each call.
pub(crate) type Ask<T> = Box<dyn Fn() -> T + Send + Sync>;
/// The set-up service under a model.
pub(crate) type AskModel = Box<dyn Fn(Option<&str>) -> ModelAnswer + Send + Sync>;
/// What the service says about a model.
pub(crate) type AskReport = Box<dyn Fn(&str) -> Option<ModelReport> + Send + Sync>;

/// What the app hands the assistant at launch.
pub(crate) struct FromApp {
    /// Cmdr's data folder, made if it isn't there.
    pub(crate) data_dir: Ask<Result<PathBuf, String>>,
    /// The person's settings, each read fresh from the file.
    pub(crate) settings: Settings,
    /// The AI service the person set up.
    pub(crate) ai: Ai,
    /// Whether an automated run plays the scripted fake in a model's place.
    pub(crate) fake_active: fn() -> bool,
    /// The agent's notes, `None` while the data folder can't be resolved.
    pub(crate) memory: Ask<Option<MemoryStore>>,
    /// What an approved file card starts on.
    pub(crate) writes: Writes,
    /// The anonymous counts.
    pub(crate) counts: Counts,
    /// The security log, as the activity view reads it.
    pub(crate) security: Security,
    /// The root of a volume Cmdr holds, in app spelling.
    pub(crate) volume_root: fn(&VolumeId) -> Option<String>,
    /// Whether macOS' disk access question is still open.
    pub(crate) disk_access_pending: fn() -> bool,
    /// Sets an unreadable `main.db` aside and tells the person. `None` when it couldn't.
    pub(crate) set_aside_chats: fn(&Path) -> Option<PathBuf>,
    /// Logs an error the way the app's own `log_error!` does, so it can raise an error report.
    pub(crate) report_error: fn(ErrorSite, &str),
}

/// The person's settings, each read fresh from the file.
pub(crate) struct Settings {
    /// Ask Cmdr's switch, through the organization's locks.
    pub(crate) ask_cmdr: Ask<AskCmdrSwitch>,
    /// Ask Cmdr's own model, `None` for the one the AI service is set up with.
    pub(crate) model: Ask<Option<String>>,
    /// The picked chat memory size in tokens, `None` for automatic.
    pub(crate) chat_memory_size: Ask<Option<usize>>,
    /// The stored reasoning efforts, as `effort::choice_for` reads them.
    pub(crate) reasoning_efforts: Ask<String>,
    /// Where an answer pauses on spend, in micro-USD. `None` is the person's "Never".
    pub(crate) spend_pause: Ask<Option<i64>>,
    /// Where it pauses before the file was ever read.
    pub(crate) default_spend_pause: i64,
    /// Whether Cmdr may start a chat on its own, `None` when never touched.
    pub(crate) proactive: Ask<Option<bool>>,
    /// How long a wake waits, in seconds, `None` when never touched.
    pub(crate) wake_delay_secs: Ask<Option<u64>>,
}

/// The AI service the person set up.
pub(crate) struct Ai {
    /// The set-up service under this model, or its own for `None`. ❗ The policy and the consent for cloud AI are
    /// asked in here, on every call.
    pub(crate) model: AskModel,
    /// What the service's own list says about a cloud model. Never waits for it.
    pub(crate) report: AskReport,
    /// Whether the service on this computer is the one picked.
    pub(crate) is_local: fn() -> bool,
    /// The model the local server runs.
    pub(crate) local_model: fn() -> String,
    /// The local server's window, in tokens.
    pub(crate) local_context_tokens: fn() -> u32,
    /// The model the cloud service is set up with.
    pub(crate) cloud_model: fn() -> String,
    /// The picked cloud service's preset id.
    pub(crate) cloud_preset: fn() -> String,
    /// Whether the service is set up, as `slot_status::provider_readiness` judges it.
    pub(crate) readiness: fn() -> ProviderReadiness,
}

/// What asking for a model came to.
pub(crate) enum ModelAnswer {
    Ready(ReadyModel),
    /// The person turned AI off.
    Off,
    /// A service is picked and isn't usable yet, or isn't one we know.
    NotConfigured,
    /// A cloud service is picked, and the person hasn't allowed cloud AI.
    NoCloudConsent,
    /// The organization's policy refuses the service or its host.
    Managed(ManagedAiRefusal),
}

/// A model that may be called, built once the caller knows where its calls are logged.
pub type ReadyModel = Box<dyn FnOnce(CallLog) -> Box<dyn AgentLlm> + Send>;

/// Where a model's calls land in `llm-logs/`, when the person turned those on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallLog {
    /// Under this chat.
    Chat(i64),
    /// Nowhere, whatever the setting says.
    Never,
}

/// What an approved file card starts on.
#[derive(Clone, Copy)]
pub(crate) struct Writes {
    /// The write engine, or the refusal a start answers before it's up.
    pub(crate) engine: fn() -> Result<&'static Operations, WriteOperationError>,
    /// Stored paths as a write start takes them, the whole set refused on the first that names no place.
    pub(crate) start_paths: fn(&[&str]) -> Result<Vec<AppPathBuf>, WriteOperationError>,
}

/// The anonymous counts. The app names each event and asks the person's opt-out.
#[derive(Clone, Copy)]
pub(crate) struct Counts {
    /// One Ask Cmdr turn, or a send refused before it.
    pub(crate) ask_cmdr_turn: fn(serde_json::Value),
    /// How one wake ended.
    pub(crate) agent_wake: fn(serde_json::Value),
    /// A suggestion the person approved, with how many items it held.
    pub(crate) suggestion_approved: fn(ProposalVerb, u64),
    /// A suggestion the person rejected, with how many items it held.
    pub(crate) suggestion_rejected: fn(ProposalVerb, u64),
    /// A count as the coarse bucket an event carries.
    pub(crate) bucket: fn(usize) -> &'static str,
}

/// The security log, as the activity view reads it.
#[derive(Clone, Copy)]
pub(crate) struct Security {
    /// A stored line about AI or an outside client. `None` for any other, and for one that doesn't read.
    pub(crate) read_line: fn(&str) -> Option<SecurityLine>,
    /// Calls this each time such a line is written.
    pub(crate) on_line: fn(fn()),
}

/// One line of the security log, in the activity view's words.
pub(crate) struct SecurityLine {
    pub(crate) at_ms: i64,
    pub(crate) source: ActivitySource,
    pub(crate) event: SecurityActivity,
}

/// Where an error was logged.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ErrorSite {
    pub(crate) target: &'static str,
    pub(crate) module: &'static str,
    pub(crate) line: u32,
}

/// Logs an error that can raise an error report, from the line it's written on, the way the app's `log_error!` does.
macro_rules! report_error {
    (target: $target:expr, $($arg:tt)+) => {
        ($crate::agent::from_app::from_app().report_error)(
            $crate::agent::from_app::ErrorSite {
                target: $target,
                module: module_path!(),
                line: line!(),
            },
            &format!($($arg)+),
        )
    };
}
pub(crate) use report_error;

static FROM_APP: OnceLock<FromApp> = OnceLock::new();

/// Connects the app. Startup only, before anything can ask the assistant; the first call wins.
pub(crate) fn connect(app: FromApp) {
    if FROM_APP.set(app).is_err() {
        log::warn!(target: "agent", "the assistant was connected to the app twice; keeping the first");
    }
}

/// The app's functions.
///
/// In the app, a read before [`connect`] is a launch that forgot it: an error in the log each time, and answers that
/// refuse ([`unconnected`]). A test binary runs no launch, so there the app's own.
pub(crate) fn from_app() -> &'static FromApp {
    #[cfg(test)]
    let _ = FROM_APP.get_or_init(crate::host_wiring::agent::for_tests);
    connected(&FROM_APP)
}

/// [`from_app`] over a given slot, so a test can hand an empty one in.
fn connected(slot: &'static OnceLock<FromApp>) -> &'static FromApp {
    slot.get().unwrap_or_else(|| {
        log::log!(target: "agent", log::Level::Error, "nothing connected the assistant to the app at launch, so it stays off");
        unconnected()
    })
}

/// An app where Ask Cmdr is off, no AI service answers, and nothing can be started.
fn unconnected() -> &'static FromApp {
    static NOTHING: OnceLock<FromApp> = OnceLock::new();
    fn no_engine() -> WriteOperationError {
        WriteOperationError::IoError {
            path: String::new(),
            message: "the write engine isn't ready yet".into(),
        }
    }
    NOTHING.get_or_init(|| FromApp {
        data_dir: Box::new(|| Err("Cmdr's data folder isn't known yet".to_string())),
        settings: Settings {
            ask_cmdr: Box::new(|| AskCmdrSwitch::Off),
            model: Box::new(|| None),
            chat_memory_size: Box::new(|| None),
            reasoning_efforts: Box::new(|| "{}".to_string()),
            spend_pause: Box::new(|| Some(0)),
            default_spend_pause: 0,
            proactive: Box::new(|| Some(false)),
            wake_delay_secs: Box::new(|| None),
        },
        ai: Ai {
            model: Box::new(|_| ModelAnswer::Off),
            report: Box::new(|_| None),
            is_local: || false,
            local_model: String::new,
            local_context_tokens: || 0,
            cloud_model: String::new,
            cloud_preset: String::new,
            readiness: || ProviderReadiness::Off,
        },
        fake_active: || false,
        memory: Box::new(|| None),
        writes: Writes {
            engine: || Err(no_engine()),
            start_paths: |_| Err(no_engine()),
        },
        counts: Counts {
            ask_cmdr_turn: |_| (),
            agent_wake: |_| (),
            suggestion_approved: |_, _| (),
            suggestion_rejected: |_, _| (),
            bucket: |_| "unknown",
        },
        security: Security {
            read_line: |_| None,
            on_line: |_| (),
        },
        volume_root: |_| None,
        // The question counts as open, so nothing thinks about what it can't see.
        disk_access_pending: || true,
        set_aside_chats: |_| None,
        report_error: |site, message| log::log!(target: site.target, log::Level::Error, "{message}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{capture_logs, place_in_lib_rs as place};

    /// A launch that forgot [`connect`]: Ask Cmdr is off, no model answers, and nothing is written.
    #[test]
    fn a_missing_connect_is_an_error_in_the_log_and_refuses() {
        static EMPTY: OnceLock<FromApp> = OnceLock::new();
        let (app, logged) = capture_logs(|| connected(&EMPTY));

        assert!(
            logged
                .iter()
                .any(|line| line.level == log::Level::Error && line.target == "agent"),
            "a launch that forgot it must say so"
        );
        assert_eq!((app.settings.ask_cmdr)(), AskCmdrSwitch::Off);
        assert!(matches!((app.ai.model)(None), ModelAnswer::Off));
        assert!((app.memory)().is_none());
        assert!((app.writes.engine)().is_err());
        assert!((app.writes.start_paths)(&["/tmp/test/a.txt"]).is_err());
        assert!((app.disk_access_pending)());
    }

    /// The assistant answers nothing before the app connects, so the connection comes before whatever asks it.
    #[test]
    fn the_app_connects_the_assistant_before_anything_asks_it() {
        let connected = place("host_wiring::agent::connect(app.handle()");
        for later in [
            "ai::effects::connect(",
            "managed_policy::init(",
            "agent::start(",
            "settings::store_watch::watch(",
        ] {
            assert!(
                connected < place(later),
                "`{later}` comes before the assistant is connected"
            );
        }
    }
}
