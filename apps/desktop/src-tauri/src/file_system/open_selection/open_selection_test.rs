//! The plan (which app each file goes to, what stays closed) over a pretend desktop, and the
//! report over pretend launches. Nothing here starts an app.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::plan::{AtPath, DefaultApp, Desktop, Group, Launch, Plan};
use super::*;
use crate::file_system::open_rules::RuleOpen;
use crate::ignore_poison::IgnorePoison;

/// [`plan::plan`], reading path texts as the frontend's are read.
fn plan(paths: &[String], desktop: &dyn Desktop) -> Plan {
    plan::plan(paths, desktop, from_app().sent_paths.native)
}

/// An absolute path text for `name` that's native on the OS the test runs on.
fn at(name: &str) -> String {
    if cfg!(windows) {
        format!("C:/test_dir/{name}")
    } else {
        format!("/test_dir/{name}")
    }
}

fn all(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| at(name)).collect()
}

/// A desktop where a type's app is its entry in `apps`, and everything not named is a file.
#[derive(Default)]
struct PretendDesktop {
    apps: HashMap<&'static str, DefaultApp>,
    rules: HashMap<&'static str, RuleOpen>,
    /// What's at a file name, when it's no plain file.
    places: HashMap<&'static str, AtPath>,
    /// The types that run, and the apps that run what they're handed.
    programs: Vec<&'static str>,
    running_apps: Vec<&'static str>,
    /// What a link leads to, by file name.
    links: HashMap<&'static str, PathBuf>,
    rule_lookups: Mutex<Vec<String>>,
}

fn extension(path: &Path) -> &str {
    path.extension().and_then(|e| e.to_str()).unwrap_or("")
}

impl Desktop for PretendDesktop {
    fn at(&self, _path_text: &str, path: &Path) -> AtPath {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        self.places.get(name).copied().unwrap_or(AtPath::File)
    }

    fn rule(&self, path_text: &str) -> RuleOpen {
        self.rule_lookups.lock_ignore_poison().push(path_text.to_string());
        self.rules
            .get(extension(Path::new(path_text)))
            .cloned()
            .unwrap_or(RuleOpen::NoRule)
    }

    fn default_app(&self, path: &Path) -> DefaultApp {
        self.apps.get(extension(path)).cloned().unwrap_or(DefaultApp::NoApp)
    }

    fn runs(&self, extension: Option<&str>, _path: &Path, app: Option<&str>) -> bool {
        extension.is_some_and(|e| self.programs.contains(&e)) || app.is_some_and(|a| self.running_apps.contains(&a))
    }

    fn link_target(&self, path: &Path) -> Option<PathBuf> {
        self.links.get(path.file_name()?.to_str()?).cloned()
    }
}

fn app(id: &str) -> DefaultApp {
    DefaultApp::App(id.to_string())
}

fn media_desktop() -> PretendDesktop {
    PretendDesktop {
        apps: HashMap::from([
            ("mkv", app("Player")),
            ("mp4", app("Player")),
            ("pdf", app("Reader")),
            ("odd", DefaultApp::OneByOne { program: None }),
        ]),
        ..PretendDesktop::default()
    }
}

fn together(app: &str, files: &[usize]) -> Group {
    Group {
        launch: Launch::Together { app: app.to_string() },
        files: files.to_vec(),
    }
}

#[test]
fn each_app_starts_once_with_its_files_in_the_panes_order() {
    let answer = plan(&all(&["b.mkv", "a.pdf", "a.mp4", "z.mkv", "b.pdf"]), &media_desktop());
    assert_eq!(
        answer,
        Plan {
            launches: vec![together("Player", &[0, 2, 3]), together("Reader", &[1, 4])],
            closed: vec![None; 5],
        }
    );
}

/// Windows spells one handler's id in two cases, depending on who wrote the registry.
#[test]
fn one_app_spelled_in_two_cases_is_one_app() {
    let mut desktop = media_desktop();
    desktop.apps.insert("mp4", app("PLAYER"));
    let answer = plan(&all(&["a.mkv", "a.mp4"]), &desktop);
    assert_eq!(answer.launches, vec![together("Player", &[0, 1])]);
}

#[test]
fn a_file_the_os_opens_only_one_by_one_starts_alone() {
    let answer = plan(&all(&["a.odd", "a.mkv", "b.odd"]), &media_desktop());
    let alone = |file| Group {
        launch: Launch::Alone,
        files: vec![file],
    };
    assert_eq!(answer.launches, vec![alone(0), together("Player", &[1]), alone(2)]);
}

#[test]
fn a_rules_app_takes_its_types_files_and_shares_a_launch_with_that_apps_own() {
    let mut desktop = media_desktop();
    desktop.rules.insert("pdf", RuleOpen::App(PathBuf::from("Player")));
    let answer = plan(&all(&["a.mkv", "a.pdf"]), &desktop);
    assert_eq!(answer.launches, vec![together("Player", &[0, 1])]);
}

/// #729's rule: a rule whose app is gone never falls back to the default app. The rest opens.
#[test]
fn a_rule_whose_app_is_gone_keeps_only_its_own_files_closed() {
    let missing = RuleOpen::Missing {
        extension: "pdf".into(),
        app_name: "Old Reader".into(),
    };
    let mut desktop = media_desktop();
    desktop.rules.insert("pdf", missing);
    let answer = plan(&all(&["a.pdf", "a.mkv"]), &desktop);
    assert_eq!(answer.launches, vec![together("Player", &[1])]);
    assert_eq!(
        answer.closed,
        vec![
            Some(StayedClosed::RuleAppMissing {
                extension: "pdf".into(),
                app_name: "Old Reader".into()
            }),
            None
        ]
    );
}

#[test]
fn a_types_rule_is_looked_up_once() {
    let desktop = media_desktop();
    let _ = plan(&all(&["a.mkv", "b.MKV", "c.mkv", "a.pdf"]), &desktop);
    assert_eq!(*desktop.rule_lookups.lock_ignore_poison(), all(&["a.mkv", "a.pdf"]));
}

#[test]
fn a_program_stays_closed_and_the_rest_opens() {
    let mut desktop = media_desktop();
    desktop.programs = vec!["cmd"];
    desktop.apps.insert("cmd", app("Shell"));
    let answer = plan(&all(&["run.cmd", "a.mkv"]), &desktop);
    assert_eq!(answer.launches, vec![together("Player", &[1])]);
    assert_eq!(answer.closed, vec![Some(StayedClosed::RunsWhenOpened), None]);
}

#[test]
fn a_program_nothing_is_set_to_open_is_called_a_program() {
    let mut desktop = media_desktop();
    desktop.programs = vec!["run"];
    let answer = plan(&all(&["setup.run"]), &desktop);
    assert_eq!(answer.closed, vec![Some(StayedClosed::RunsWhenOpened)]);
}

/// A link's name says nothing about what it starts: `Holiday.mkv` can lead to a program.
#[test]
fn a_link_to_a_program_stays_closed_whatever_its_name() {
    let mut desktop = media_desktop();
    desktop.programs = vec!["cmd"];
    desktop.running_apps = vec!["Terminal"];
    desktop.apps.insert("", app("Terminal"));
    desktop.links = HashMap::from([
        ("a.mkv", PathBuf::from("/bin_dir/tool.cmd")),
        ("b.mkv", PathBuf::from("/bin_dir/tool")),
        ("c.mkv", PathBuf::from("/other_dir/real.mkv")),
    ]);
    let answer = plan(&all(&["a.mkv", "b.mkv", "c.mkv", "d.mkv"]), &desktop);
    assert_eq!(answer.launches, vec![together("Player", &[2, 3])]);
    let runs = Some(StayedClosed::RunsWhenOpened);
    assert_eq!(answer.closed, vec![runs.clone(), runs, None, None]);
}

/// Windows can name what it starts for a type that no handler stands for.
#[test]
fn a_file_opened_one_by_one_in_a_script_host_stays_closed() {
    let mut desktop = media_desktop();
    desktop.running_apps = vec!["ScriptHost"];
    let program = Some("ScriptHost".to_string());
    desktop.apps.insert("script", DefaultApp::OneByOne { program });
    let answer = plan(&all(&["a.script"]), &desktop);
    assert_eq!(answer.closed, vec![Some(StayedClosed::RunsWhenOpened)]);
}

/// The person said "open scripts in my editor", so they're text, unless the rule's app runs them.
#[test]
fn a_rule_makes_a_script_a_document_unless_its_app_runs_it() {
    let mut desktop = media_desktop();
    desktop.programs = vec!["command"];
    desktop.running_apps = vec!["Terminal"];
    desktop.rules.insert("command", RuleOpen::App(PathBuf::from("Editor")));
    let files = all(&["a.command"]);
    assert_eq!(plan(&files, &desktop).launches, vec![together("Editor", &[0])]);

    desktop
        .rules
        .insert("command", RuleOpen::App(PathBuf::from("Terminal")));
    assert_eq!(plan(&files, &desktop).closed, vec![Some(StayedClosed::RunsWhenOpened)]);
}

#[test]
fn a_gone_file_a_replaced_one_and_one_with_no_app_each_say_so() {
    let mut desktop = media_desktop();
    desktop.places = HashMap::from([
        ("gone.mkv", AtPath::Nothing),
        ("now-a-folder.mkv", AtPath::Other),
        ("trailing.mkv", AtPath::NoPlainPath),
    ]);
    let answer = plan(
        &all(&["gone.mkv", "now-a-folder.mkv", "trailing.mkv", "a.unheard-of", "a.mkv"]),
        &desktop,
    );
    assert_eq!(answer.launches, vec![together("Player", &[4])]);
    assert_eq!(
        answer.closed,
        vec![
            Some(StayedClosed::Gone),
            Some(StayedClosed::NotOpened),
            Some(StayedClosed::NoPlainPath),
            Some(StayedClosed::NoApp),
            None
        ]
    );
}

#[test]
fn a_path_that_names_no_file_on_this_computer_says_so() {
    let answer = plan(&["adb://phone/DCIM/a.mkv".to_string()], &media_desktop());
    assert_eq!(answer.closed, vec![Some(StayedClosed::NotOnThisMac)]);
}

/// Runs `plan` over `files`, recording each launch, `answer` standing in for the OS.
async fn run_recorded(
    files: &[String],
    plan: Plan,
    answer: impl Fn(&Launch) -> Result<(), OpenPathError>,
) -> (OpenSelectionReport, Vec<(Launch, Vec<String>)>) {
    let started = Mutex::new(Vec::new());
    let report = run(files, plan, |launch, files| {
        let result = answer(&launch);
        started.lock_ignore_poison().push((launch, files));
        std::future::ready(result)
    })
    .await;
    (report, started.into_inner().expect("no launch panicked"))
}

#[tokio::test]
async fn one_app_that_refuses_leaves_the_others_open_and_names_only_its_files() {
    let files = all(&["a.mkv", "a.pdf", "b.mkv", "gone.pdf"]);
    let mut desktop = media_desktop();
    desktop.places.insert("gone.pdf", AtPath::Nothing);
    let plan = plan(&files, &desktop);
    let (report, started) = run_recorded(&files, plan, |launch| match launch {
        Launch::Together { app } if app == "Player" => Err(OpenPathError::NotOpened { exit_code: Some(1) }),
        _ => Ok(()),
    })
    .await;

    let player = Launch::Together { app: "Player".into() };
    let reader = Launch::Together { app: "Reader".into() };
    assert_eq!(
        started,
        vec![(player, all(&["a.mkv", "b.mkv"])), (reader, all(&["a.pdf"]))]
    );
    let closed = |name: &str, reason| ClosedFile { path: at(name), reason };
    assert_eq!(
        report,
        OpenSelectionReport {
            opened: 1,
            stayed_closed: vec![
                closed("a.mkv", StayedClosed::NotOpened),
                closed("b.mkv", StayedClosed::NotOpened),
                closed("gone.pdf", StayedClosed::Gone),
            ],
        }
    );
}

/// The person cancelled the OS's own question: they know, so no message, and no file counted open.
#[tokio::test]
async fn a_launch_the_person_cancelled_is_neither_open_nor_reported() {
    let files = all(&["a.mkv", "a.pdf"]);
    let plan = plan(&files, &media_desktop());
    let (report, _) = run_recorded(&files, plan, |launch| match launch {
        Launch::Together { app } if app == "Player" => Err(OpenPathError::Cancelled),
        _ => Ok(()),
    })
    .await;
    assert_eq!(report.opened, 1);
    assert_eq!(report.stayed_closed, vec![]);
}

/// Many files an app takes one at a time never all start at once.
#[tokio::test]
async fn launches_wait_their_turn() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let files: Vec<String> = (0..40).map(|n| at(&format!("{n}.odd"))).collect();
    let plan = plan(&files, &media_desktop());
    let (waiting, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let report = run(&files, plan, |_, _| async {
        most.fetch_max(waiting.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        waiting.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    })
    .await;
    assert_eq!(report.opened, 40);
    assert_eq!(most.into_inner(), LAUNCHES_AT_ONCE);
}

/// A direct share whose OS mount is gone: every file is refused before anything is looked up.
#[tokio::test]
async fn a_volume_other_apps_cant_reach_opens_nothing() {
    use crate::file_system::volume::Volume;
    use crate::test_support::CapabilityStub;
    use crate::volume_registry::test_support::TestVolumeRegistration;

    const ID: &str = "open-selection-test-stranded-smb";
    let _volume = TestVolumeRegistration::install(
        ID,
        std::sync::Arc::new(CapabilityStub {
            supports_local_fs_access: false,
            paths_are_os_visible: false,
        }) as std::sync::Arc<dyn Volume>,
    );
    let report = open_selection(all(&["a.mkv", "b.mkv"]), Some(ID.to_string())).await;
    assert_eq!(report.opened, 0);
    assert!(
        report
            .stayed_closed
            .iter()
            .all(|file| file.reason == StayedClosed::NotOnThisMac)
    );
    assert_eq!(report.stayed_closed.len(), 2);
}

/// The real platform arm, on files that aren't there: every OS answers "gone", and starts nothing.
#[tokio::test]
async fn files_that_are_gone_start_nothing() {
    let files = all(&["cmdr-never-here-1.txt", "cmdr-never-here-2.txt"]);
    let report = open_selection(files, None).await;
    assert_eq!(report.opened, 0);
    assert!(
        report
            .stayed_closed
            .iter()
            .all(|file| file.reason == StayedClosed::Gone)
    );
    assert_eq!(report.stayed_closed.len(), 2);
}
