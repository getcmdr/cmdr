//! The watcher against a real themes folder: OS events for each save shape (FSEvents on macOS,
//! inotify on Linux; Windows runs them only on a real Windows machine), and scripted batches for
//! what an OS can't be made to do on cue (an overflow, a case-variant name, a lost event).

use std::sync::mpsc::{Receiver, channel};

use notify_debouncer_full::DebouncedEvent;
use notify_debouncer_full::notify::event::{DataChange, Flag, ModifyKind};
use notify_debouncer_full::notify::{Event, EventKind};

use super::*;
use crate::test_support::TestDir;
use crate::themes::fill::ThemeSupport;
use crate::themes::folder::FOLDER_NAME;
use crate::themes::host::ThemeHost;
use crate::themes::selection::PolicyPins;
use cmdr_theme::ThemeProblemKind;

const SUPPORTED: ThemeSupport = ThemeSupport {
    color_mix: true,
    forced_colors: false,
};

/// Long enough for any OS to deliver a debounced event on a loaded CI machine.
const DELIVERY: Duration = Duration::from_secs(10);
/// A window in which no further change may arrive: several debounces.
const QUIET: Duration = Duration::from_millis(800);
/// A grace short enough to wait out in a test.
const SHORT_GRACE: Duration = Duration::from_millis(300);

const SOURCE: &str = "accent = \"#4b8fe0\"\n";
const EDITED: &str = "accent = \"#e04b4b\"\n";

/// A data dir with `themes/blue.toml`, and the host that selects it.
fn selected(label: &str) -> (TestDir, ThemeHost) {
    let dir = TestDir::new(label);
    let folder = dir.join(FOLDER_NAME);
    std::fs::create_dir(&folder).expect("create the themes folder");
    std::fs::write(folder.join("blue.toml"), SOURCE).expect("write the theme");
    let mut host = ThemeHost::new(dir.to_path_buf(), PolicyPins::default());
    host.select("file:blue.toml");
    host.set_support(SUPPORTED);
    (dir, host)
}

fn file(dir: &TestDir, name: &str) -> PathBuf {
    dir.join(FOLDER_NAME).join(name)
}

/// A real watch on what `host` selects, reporting into the returned channel.
fn watching(host: &ThemeHost, grace: Duration) -> (Watch, Receiver<Change>) {
    let (sink, changes) = channel();
    let spec = host.watch_spec().expect("a file theme is selected");
    let watch = Watch::start(spec, grace, move |change| sink.send(change).expect("the test listens")).expect("watch");
    // allowed-test-sleep: FSEvents' stream start has no "armed" signal; a write before it lands unseen
    std::thread::sleep(Duration::from_millis(300));
    (watch, changes)
}

/// A watch with no OS stream, for scripted batches.
fn scripted(host: &ThemeHost) -> (Watch, Receiver<Change>) {
    let (sink, changes) = channel();
    let spec = host.watch_spec().expect("a file theme is selected");
    let watch = Watch::scripted(spec, SHORT_GRACE, move |change| {
        sink.send(change).expect("the test listens");
    });
    (watch, changes)
}

fn next(changes: &Receiver<Change>) -> Change {
    changes
        .recv_timeout(DELIVERY)
        .expect("a change within the delivery window")
}

fn assert_quiet(changes: &Receiver<Change>) {
    if let Ok(change) = changes.recv_timeout(QUIET) {
        panic!("expected no further change, got {change:?}");
    }
}

fn batch(kind: EventKind, paths: &[PathBuf]) -> DebounceEventResult {
    let event = paths
        .iter()
        .fold(Event::new(kind), |event, path| event.add_path(path.clone()));
    Ok(vec![DebouncedEvent::new(event, Instant::now())])
}

fn data_change() -> EventKind {
    EventKind::Modify(ModifyKind::Data(DataChange::Any))
}

#[test]
fn a_temp_and_rename_save_is_one_reload() {
    let (dir, host) = selected("theme-watch-atomic");
    let (_watch, changes) = watching(&host, GRACE);
    let temp = file(&dir, ".blue.toml.tmp-1");
    std::fs::write(&temp, EDITED).expect("write the temp file");
    std::fs::rename(&temp, file(&dir, "blue.toml")).expect("rename it over the theme");
    assert_eq!(next(&changes), Change::Changed);
    assert_quiet(&changes);
}

#[test]
fn an_in_place_write_is_one_reload() {
    let (dir, host) = selected("theme-watch-in-place");
    let (_watch, changes) = watching(&host, GRACE);
    std::fs::write(file(&dir, "blue.toml"), EDITED).expect("write in place");
    assert_eq!(next(&changes), Change::Changed);
    assert_quiet(&changes);
}

#[test]
fn a_delete_and_recreate_within_the_grace_is_a_reload() {
    let (dir, host) = selected("theme-watch-recreate");
    let (_watch, changes) = watching(&host, Duration::from_secs(5));
    std::fs::remove_file(file(&dir, "blue.toml")).expect("delete the theme");
    // allowed-test-sleep: the gap between vim's rename-away and its new write, past one debounce
    std::thread::sleep(Duration::from_millis(500));
    std::fs::write(file(&dir, "blue.toml"), EDITED).expect("write it anew");
    // Within the grace, and as soon as the new file's event lands rather than at its end.
    let back = changes
        .recv_timeout(Duration::from_secs(4))
        .expect("the reload before the grace ends");
    assert_eq!(back, Change::Changed);
    assert_quiet(&changes);
}

#[test]
fn a_delete_past_the_grace_is_gone() {
    let (dir, host) = selected("theme-watch-gone");
    let (_watch, changes) = watching(&host, SHORT_GRACE);
    std::fs::remove_file(file(&dir, "blue.toml")).expect("delete the theme");
    assert_eq!(next(&changes), Change::Gone);
    assert_quiet(&changes);
}

#[test]
fn a_rename_is_renamed_to_the_new_name() {
    let (dir, host) = selected("theme-watch-rename");
    let (_watch, changes) = watching(&host, SHORT_GRACE);
    std::fs::rename(file(&dir, "blue.toml"), file(&dir, "navy.toml")).expect("rename the theme");
    assert_eq!(next(&changes), Change::Renamed("navy.toml".to_owned()));
    assert_quiet(&changes);
}

#[cfg(unix)]
#[test]
fn an_edit_to_a_symlinks_target_reloads() {
    let dir = TestDir::new("theme-watch-symlink");
    let folder = dir.join(FOLDER_NAME);
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir(&folder).expect("create the themes folder");
    std::fs::create_dir(&elsewhere).expect("create the target's folder");
    std::fs::write(elsewhere.join("real.toml"), SOURCE).expect("write the target");
    std::os::unix::fs::symlink(elsewhere.join("real.toml"), folder.join("blue.toml")).expect("link it in");
    let mut host = ThemeHost::new(dir.to_path_buf(), PolicyPins::default());
    host.select("file:blue.toml");
    host.set_support(SUPPORTED);
    let spec = host.watch_spec().expect("a file theme is selected");
    assert_eq!(
        spec.target,
        Some(dunce::canonicalize(elsewhere.join("real.toml")).expect("canonical"))
    );
    let (_watch, changes) = watching(&host, GRACE);
    std::fs::write(elsewhere.join("real.toml"), EDITED).expect("edit the target");
    assert_eq!(next(&changes), Change::Changed);
    assert_quiet(&changes);
}

#[test]
fn an_overflow_with_no_paths_restats() {
    let (dir, host) = selected("theme-watch-overflow");
    let (watch, changes) = scripted(&host);
    let overflow: DebounceEventResult = Ok(vec![DebouncedEvent::new(
        Event::new(EventKind::Other).set_flag(Flag::Rescan),
        Instant::now(),
    )]);
    // Nothing changed: the re-stat says nothing.
    watch.deliver(&overflow);
    assert_quiet(&changes);
    std::fs::write(file(&dir, "blue.toml"), EDITED).expect("write in place");
    watch.deliver(&overflow);
    assert_eq!(next(&changes), Change::Changed);
}

/// A themes folder that's replaced whole can say so only about itself: the debouncer drops
/// what it held for the files in a folder that went.
#[test]
fn a_replaced_folder_restats() {
    let (dir, host) = selected("theme-watch-replaced-folder");
    let (watch, changes) = scripted(&host);
    std::fs::write(file(&dir, "blue.toml"), EDITED).expect("write in place");
    watch.deliver(&batch(
        EventKind::Remove(notify::event::RemoveKind::Any),
        &[dir.join(FOLDER_NAME)],
    ));
    assert_eq!(next(&changes), Change::Changed);
}

#[test]
fn an_event_naming_the_file_in_another_case_counts_and_another_file_doesnt() {
    let (dir, host) = selected("theme-watch-case");
    let (watch, changes) = scripted(&host);
    std::fs::write(file(&dir, "blue.toml"), EDITED).expect("write in place");
    watch.deliver(&batch(data_change(), &[file(&dir, "other.toml")]));
    assert_quiet(&changes);
    watch.deliver(&batch(data_change(), &[file(&dir, "BLUE.TOML")]));
    assert_eq!(next(&changes), Change::Changed);
}

#[test]
fn an_access_event_never_counts() {
    let (dir, host) = selected("theme-watch-access");
    let blue = file(&dir, "blue.toml");
    let names = host.watch_spec().expect("a file theme is selected").names();
    let open = EventKind::Access(notify::event::AccessKind::Any);
    assert_eq!(
        classify(&batch(open, std::slice::from_ref(&blue)), &names),
        Signal::default()
    );
    assert!(classify(&batch(data_change(), &[blue]), &names).restat);
}

#[test]
fn coming_back_to_the_front_restats_once() {
    let (dir, host) = selected("theme-watch-focus");
    let (watch, changes) = scripted(&host);
    watch.restat();
    assert_quiet(&changes);
    std::fs::write(file(&dir, "blue.toml"), EDITED).expect("write in place");
    watch.restat();
    watch.restat();
    assert_eq!(next(&changes), Change::Changed);
    assert_quiet(&changes);
}

#[test]
fn the_watch_follows_the_selection_and_never_leaks_one() {
    let (dir, mut host) = selected("theme-watch-follow");
    std::fs::write(file(&dir, "green.toml"), SOURCE).expect("write a second theme");
    let mut watching = Watching::new();
    let start = |spec: WatchSpec| Some(Watch::scripted(spec, SHORT_GRACE, |_| {}));

    watching.follow(host.watch_spec(), start);
    let first = Arc::clone(&watching.current.as_ref().expect("watching blue").alive);
    // The same selection keeps the same watch.
    watching.follow(host.watch_spec(), |_| panic!("the running watch already matches"));
    assert!(first.load(Ordering::Acquire));

    host.select("file:green.toml");
    watching.follow(host.watch_spec(), start);
    assert!(!first.load(Ordering::Acquire), "the old watch stopped");
    let second = Arc::clone(&watching.current.as_ref().expect("watching green").alive);
    assert_eq!(
        watching.current.as_ref().map(|watch| watch.spec.name.as_str()),
        Some("green.toml")
    );

    host.select("retro-blue");
    watching.follow(host.watch_spec(), start);
    assert!(!second.load(Ordering::Acquire) && watching.current.is_none());

    host.select("file:green.toml");
    watching.follow(host.watch_spec(), start);
    assert!(watching.current.is_some());
    watching.stop();
    assert!(watching.current.is_none());
}

#[test]
fn the_host_wants_a_watch_only_for_a_supported_file_theme_in_a_folder_that_exists() {
    let dir = TestDir::new("theme-watch-spec");
    let mut host = ThemeHost::new(dir.to_path_buf(), PolicyPins::default());
    host.select("file:blue.toml");
    // Support unknown, then no `color-mix()`: no watch.
    assert_eq!(host.watch_spec(), None);
    host.set_support(ThemeSupport {
        color_mix: false,
        forced_colors: false,
    });
    assert_eq!(host.watch_spec(), None);
    // No folder (a `settings.json` synced from another Mac): no watch.
    host.set_support(SUPPORTED);
    assert_eq!(host.watch_spec(), None);
    // The folder appears and the file is selected again: a watch, even before the file exists.
    std::fs::create_dir(dir.join(FOLDER_NAME)).expect("create the themes folder");
    host.select("file:blue.toml");
    let spec = host.watch_spec().expect("watch the folder");
    assert_eq!((spec.name.as_str(), spec.target.as_ref()), ("blue.toml", None));
    // Forced colors pause the theme, not the watch.
    host.set_support(ThemeSupport {
        color_mix: true,
        forced_colors: true,
    });
    assert!(host.watch_spec().is_some());
    host.select("cmdr");
    assert_eq!(host.watch_spec(), None);
    host.select("retro-blue");
    assert_eq!(host.watch_spec(), None);
}

#[test]
fn a_renamed_file_reads_as_renamed_and_keeps_its_last_good_theme() {
    let (dir, mut host) = selected("theme-watch-renamed-host");
    std::fs::rename(file(&dir, "blue.toml"), file(&dir, "navy.toml")).expect("rename the theme");
    host.select("file:blue.toml");
    host.mark_renamed("navy.toml");
    let theme = host.active();
    assert!(theme.payload.is_some(), "the last good theme still paints");
    let kinds: Vec<_> = theme.problems.iter().map(|problem| problem.kind.clone()).collect();
    assert_eq!(
        kinds,
        [ThemeProblemKind::FileRenamed {
            new_name: "navy.toml".to_owned()
        }]
    );
}
