//! The disk half, on files in a scratch folder only. A test steps in at a [`Step`], so nothing here
//! waits or races.

use std::fs;

use cmdr_fs::testing::{TestDir, scratch_root, skip_without_symlinks, symlink};

use super::*;

const APP: App = App::ClaudeDesktop;
const ORIGINAL: &str = "\u{feff}{\r\n  \"key\": \"token\",\r\n  \"mcpServers\": {\r\n    \"a\": {}\r\n  }\r\n}";
const FOREIGN: &str = r#"{"mcpServers": {"cmdr": {"command": "mine", "args": []}}}"#;

fn command() -> CmdrCommand {
    CmdrCommand::new(&scratch_root().join("cmdr")).expect("a plain absolute path")
}

/// A scratch folder with a config in it, or none for `None`.
struct Fixture {
    dir: TestDir,
    config: PathBuf,
}

impl Fixture {
    fn new(content: Option<&str>) -> Self {
        let dir = TestDir::new("agent-connect");
        let config = dir.join("config.json");
        if let Some(content) = content {
            fs::write(&config, content).expect("writing the fixture");
        }
        Self { dir, config }
    }

    fn connect(&self) -> Result<Connected, Problem> {
        connect(APP, &self.config, &command(), None)
    }

    fn connect_with(&self, hook: impl FnMut(Step)) -> Result<Connected, Problem> {
        let mut hook = hook;
        connect_with(APP, &self.config, &command(), None, &mut hook)
    }

    fn disconnect(&self) -> Result<Disconnected, Problem> {
        disconnect(APP, &self.config, &command(), None)
    }

    fn content(&self) -> String {
        fs::read_to_string(&self.config).expect("reading the config")
    }

    fn backup(&self) -> PathBuf {
        self.dir.join("config.json.cmdr-backup")
    }

    fn names(&self) -> Vec<String> {
        let entries = cmdr_fs::dir_read::read_dir(&self.dir).expect("listing the scratch folder");
        let mut names: Vec<_> = entries
            .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// `file` was written, with this backup, and no temp is left.
    fn assert_written(&self, done: Result<Connected, Problem>, backup: Backup) {
        let file = self.config.clone();
        assert_eq!(done, Ok(Connected::Written(Written { file, backup })));
        let has_backup = backup != Backup::NothingBefore;
        let backup = has_backup.then_some("config.json.cmdr-backup");
        assert_eq!(
            self.names(),
            ["config.json"].into_iter().chain(backup).collect::<Vec<_>>()
        );
    }

    /// Nothing changed, and nothing was left behind.
    fn assert_untouched(&self, content: &str) {
        assert_eq!(self.content(), content);
        assert_eq!(self.names(), ["config.json"]);
    }
}

#[test]
fn a_config_is_connected_once_and_disconnected_to_the_byte() {
    let fixture = Fixture::new(Some(ORIGINAL));
    fixture.assert_written(fixture.connect(), Backup::Made);
    assert_eq!(fs::read_to_string(fixture.backup()).unwrap(), ORIGINAL);
    assert_eq!(fixture.connect(), Ok(Connected::Already));

    let file = fixture.config.clone();
    let backup = Backup::Kept;
    assert_eq!(
        fixture.disconnect(),
        Ok(Disconnected::Written(Written { file, backup }))
    );
    assert_eq!(fixture.content(), ORIGINAL);
    assert_eq!(fixture.disconnect(), Ok(Disconnected::Already));
}

#[test]
fn every_app_connects_a_missing_file_with_the_fields_it_wants() {
    let path = serde_json::json!(command().as_str());
    for (app, expected) in [
        (
            App::ClaudeDesktop,
            format!(
                "{{\n  \"mcpServers\": {{\n    \"cmdr\": {{\n      \"command\": {path},\n      \"args\": [\"mcp\"]\n    }}\n  }}\n}}\n"
            ),
        ),
        (
            App::Cursor,
            format!(
                "{{\n  \"mcpServers\": {{\n    \"cmdr\": {{\n      \"type\": \"stdio\",\n      \"command\": {path},\n      \"args\": [\"mcp\"]\n    }}\n  }}\n}}\n"
            ),
        ),
        (
            App::GitHubCopilot,
            format!(
                "{{\n  \"mcpServers\": {{\n    \"cmdr\": {{\n      \"type\": \"stdio\",\n      \"command\": {path},\n      \"args\": [\"mcp\"],\n      \"tools\": [\"*\"]\n    }}\n  }}\n}}\n"
            ),
        ),
        (
            App::ChatGptAndCodex,
            format!("[mcp_servers.cmdr]\ncommand = {path}\nargs = [\"mcp\"]\n"),
        ),
    ] {
        let fixture = Fixture::new(None);
        let done = connect(app, &fixture.config, &command(), None);
        fixture.assert_written(done, Backup::NothingBefore);
        assert_eq!(fixture.content(), expected);
        assert!(private_file::is_private_to_current_user(&fixture.config).unwrap());
        assert_eq!(connect(app, &fixture.config, &command(), None), Ok(Connected::Already));
    }
}

#[test]
fn an_answer_without_a_write_leaves_no_trace() {
    let fixture = Fixture::new(Some(FOREIGN));
    assert!(matches!(fixture.connect(), Ok(Connected::OtherEntry(_))));
    assert!(matches!(fixture.disconnect(), Ok(Disconnected::OtherEntry(_))));
    fixture.assert_untouched(FOREIGN);

    let broken = Fixture::new(Some("{ nope"));
    assert_eq!(broken.connect(), Err(Problem::NotParsed));
    assert_eq!(broken.disconnect(), Err(Problem::NotParsed));
    broken.assert_untouched("{ nope");
}

#[test]
fn another_entry_goes_with_a_yes_for_it() {
    let fixture = Fixture::new(Some(FOREIGN));
    let Ok(Connected::OtherEntry(seen)) = fixture.connect() else {
        panic!("it should ask");
    };
    fixture.assert_written(connect(APP, &fixture.config, &command(), Some(&seen)), Backup::Made);
    // The same yes again, for an entry that isn't there any more.
    fs::write(&fixture.config, FOREIGN.replace("mine", "newer")).unwrap();
    let again = disconnect(APP, &fixture.config, &command(), Some(&seen));
    assert!(matches!(again, Ok(Disconnected::OtherEntry(newer)) if newer.text().contains("newer")));
}

#[test]
fn the_first_backup_stays() {
    let fixture = Fixture::new(Some(ORIGINAL));
    fs::write(fixture.backup(), "older").unwrap();
    fixture.assert_written(fixture.connect(), Backup::Kept);
    assert_eq!(fs::read_to_string(fixture.backup()).unwrap(), "older");
}

#[test]
fn a_folder_at_the_backups_name_stops_the_write() {
    let fixture = Fixture::new(Some(ORIGINAL));
    fs::create_dir(fixture.backup()).unwrap();
    assert_eq!(fixture.connect(), Err(Problem::BackupBlocked));
    assert_eq!(fixture.content(), ORIGINAL);
    assert_eq!(fixture.names(), ["config.json", "config.json.cmdr-backup"]);
}

#[test]
fn a_backup_gets_its_name_only_once_its_whole() {
    let fixture = Fixture::new(Some(ORIGINAL));
    let mut temps = 0;
    let done = fixture.connect_with(|step| match step {
        // Both the new config and the backup are written under another name first.
        Step::TempWritten => {
            temps += 1;
            assert!(!fixture.backup().exists());
            assert_eq!(fixture.content(), ORIGINAL);
        }
        Step::BeforeLastLook => {
            assert_eq!(fs::read_to_string(fixture.backup()).unwrap(), ORIGINAL);
            assert_eq!(fixture.content(), ORIGINAL);
        }
        Step::Replaced => assert_ne!(fixture.content(), ORIGINAL),
    });
    fixture.assert_written(done, Backup::Made);
    assert_eq!(temps, 2);
}

#[test]
fn a_leftover_of_a_crash_is_cleared_and_never_taken_for_the_backup() {
    let fixture = Fixture::new(Some(ORIGINAL));
    for name in ["config.json", "config.json.cmdr-backup"] {
        fs::write(staging::temp_sibling_path(&fixture.dir.join(name)), "half").unwrap();
    }
    fixture.assert_written(fixture.connect(), Backup::Made);
    assert_eq!(fs::read_to_string(fixture.backup()).unwrap(), ORIGINAL);
}

#[test]
fn a_leftover_stays_while_there_is_no_config() {
    let fixture = Fixture::new(None);
    let leftover = staging::temp_sibling_path(&fixture.config);
    fs::write(&leftover, ORIGINAL).unwrap();
    assert!(matches!(fixture.connect(), Ok(Connected::Written(_))));
    assert_eq!(fs::read_to_string(&leftover).unwrap(), ORIGINAL);
    assert!(matches!(fixture.disconnect(), Ok(Disconnected::Written(_))));
    assert!(!leftover.exists(), "a write over a config clears it");
}

#[test]
fn a_change_before_the_last_look_is_never_overwritten() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 3] = [
        ("another content", |config| fs::write(config, "{\"new\": 1}").unwrap()),
        // The same bytes in another file: whoever put it there may still be at it.
        ("another file", |config| {
            let other = config.with_extension("other");
            fs::write(&other, ORIGINAL).unwrap();
            fs::rename(&other, config).unwrap();
        }),
        ("no file", |config| fs::remove_file(config).unwrap()),
    ];
    for (what, change) in changes {
        let fixture = Fixture::new(Some(ORIGINAL));
        let mut after = None;
        let done = fixture.connect_with(|step| {
            if step == Step::BeforeLastLook {
                change(&fixture.config);
                after = fs::read(&fixture.config).ok();
            }
        });
        assert_eq!(done, Err(Problem::ChangedMeanwhile), "{what}");
        assert_eq!(fs::read(&fixture.config).ok(), after, "{what}");
        // With the config gone, its backup may be all there is, so it stays.
        let left = if after.is_some() {
            "config.json"
        } else {
            "config.json.cmdr-backup"
        };
        assert_eq!(fixture.names(), [left], "{what}");
    }
}

#[test]
fn two_calls_at_once_take_turns() {
    let fixture = Fixture::new(Some(ORIGINAL));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..10 {
                    fixture.connect().expect("nobody else writes here");
                    fixture.disconnect().expect("nobody else writes here");
                }
            });
        }
    });
    assert_eq!(fixture.content(), ORIGINAL);
    assert_eq!(fs::read_to_string(fixture.backup()).unwrap(), ORIGINAL);
    assert_eq!(fixture.names(), ["config.json", "config.json.cmdr-backup"]);
}

#[test]
fn a_config_that_appears_meanwhile_is_never_overwritten() {
    let fixture = Fixture::new(None);
    let done = fixture.connect_with(|step| {
        if step == Step::BeforeLastLook {
            fs::write(&fixture.config, "theirs").unwrap();
        }
    });
    assert_eq!(done, Err(Problem::ChangedMeanwhile));
    fixture.assert_untouched("theirs");
}

#[test]
fn a_write_that_reads_back_as_something_else_is_no_success() {
    for content in [Some(ORIGINAL), None] {
        let fixture = Fixture::new(content);
        let done = fixture.connect_with(|step| {
            if step == Step::Replaced {
                fs::write(&fixture.config, "theirs").unwrap();
            }
        });
        assert_eq!(done, Err(Problem::NotConfirmed));
        assert_eq!(fixture.backup().exists(), content.is_some());
    }
}

#[test]
fn a_missing_app_folder_is_never_made() {
    let fixture = Fixture::new(None);
    let config = fixture.dir.join("app").join("config.json");
    assert_eq!(connect(APP, &config, &command(), None), Err(Problem::FolderMissing));
    assert_eq!(disconnect(APP, &config, &command(), None), Ok(Disconnected::Already));
    assert_eq!(fixture.disconnect(), Ok(Disconnected::Already));
    assert!(fixture.names().is_empty());
}

#[test]
fn a_config_that_isnt_a_plain_file_is_refused() {
    let fixture = Fixture::new(None);
    fs::create_dir(&fixture.config).unwrap();
    assert_eq!(fixture.connect(), Err(Problem::NotAFile));

    let linked = Fixture::new(Some(ORIGINAL));
    fs::hard_link(&linked.config, linked.dir.join("second")).unwrap();
    assert_eq!(linked.connect(), Err(Problem::HardLinked));
    assert_eq!(linked.content(), ORIGINAL);
    assert_eq!(linked.names(), ["config.json", "second"]);
}

#[test]
fn a_read_only_config_is_refused() {
    let fixture = Fixture::new(Some(ORIGINAL));
    let writable = fs::metadata(&fixture.config).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&fixture.config, read_only).unwrap();
    assert_eq!(fixture.connect(), Err(Problem::NotWritable));
    fixture.assert_untouched(ORIGINAL);
    // So Windows can remove the scratch folder.
    fs::set_permissions(&fixture.config, writable).unwrap();
}

#[test]
fn a_linked_config_is_written_where_it_leads_and_stays_a_link() {
    if skip_without_symlinks() {
        return;
    }
    let fixture = Fixture::new(None);
    let dotfiles = fixture.dir.join("dotfiles");
    fs::create_dir(&dotfiles).unwrap();
    fs::write(dotfiles.join("real.json"), ORIGINAL).unwrap();
    // A chain, its second link relative to its own folder.
    symlink("real.json", dotfiles.join("link.json")).unwrap();
    symlink(Path::new("dotfiles").join("link.json"), &fixture.config).unwrap();

    let Ok(Connected::Written(written)) = fixture.connect() else {
        panic!("it should write");
    };
    assert_eq!(
        fs::canonicalize(&written.file).unwrap(),
        fs::canonicalize(dotfiles.join("real.json")).unwrap()
    );
    assert!(fs::symlink_metadata(&fixture.config).unwrap().is_symlink());
    assert!(fs::symlink_metadata(dotfiles.join("link.json")).unwrap().is_symlink());
    assert_ne!(fixture.content(), ORIGINAL);
    assert_eq!(
        fs::read_to_string(dotfiles.join("real.json.cmdr-backup")).unwrap(),
        ORIGINAL
    );
    assert_eq!(fixture.names(), ["config.json", "dotfiles"]);
}

#[test]
fn a_link_that_moves_meanwhile_is_noticed() {
    if skip_without_symlinks() {
        return;
    }
    let fixture = Fixture::new(None);
    for name in ["one", "two"] {
        fs::write(fixture.dir.join(name), ORIGINAL).unwrap();
    }
    symlink("one", &fixture.config).unwrap();
    let done = fixture.connect_with(|step| {
        if step == Step::BeforeLastLook {
            fs::remove_file(&fixture.config).unwrap();
            symlink("two", &fixture.config).unwrap();
        }
    });
    assert_eq!(done, Err(Problem::ChangedMeanwhile));
    assert_eq!(fixture.names(), ["config.json", "one", "two"]);
}

#[test]
fn a_link_to_nothing_and_a_loop_are_told_apart() {
    if skip_without_symlinks() {
        return;
    }
    let fixture = Fixture::new(None);
    symlink("gone", &fixture.config).unwrap();
    assert_eq!(fixture.connect(), Err(Problem::DanglingLink));
    assert_eq!(fixture.disconnect(), Err(Problem::DanglingLink));
    fs::remove_file(&fixture.config).unwrap();
    symlink("config.json", &fixture.config).unwrap();
    assert_eq!(fixture.connect(), Err(Problem::LinkLoop));
    assert_eq!(fixture.names(), ["config.json"]);
}

#[test]
fn debug_text_marks_the_path_as_private() {
    let file = PathBuf::from("/test/config.json");
    let marked = LogPrivate::file_path(&file).to_string();
    let written = Connected::Written(Written {
        file,
        backup: Backup::Made,
    });
    assert!(format!("{written:?}").contains(&marked));
}

#[cfg(unix)]
mod permissions {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};

    use cmdr_fs::testing::{SKIP_MARKER, is_root, make_fifo};

    use super::*;

    #[allow(
        clippy::print_stderr,
        reason = "the runner's captured output says which cells didn't run"
    )]
    fn skipped(why: &str) {
        eprintln!("{SKIP_MARKER}{why}");
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("it exists").mode() & 0o7777
    }

    #[test]
    fn the_mode_is_kept_and_nobody_else_reads_a_temp() {
        for wanted in [0o600, 0o640, 0o664, 0o755] {
            let fixture = Fixture::new(Some(ORIGINAL));
            fs::set_permissions(&fixture.config, fs::Permissions::from_mode(wanted)).unwrap();
            let done = fixture.connect_with(|step| {
                if step == Step::TempWritten {
                    let temps: Vec<_> = fixture
                        .names()
                        .into_iter()
                        .filter(|name| name.contains("-tmp-"))
                        .collect();
                    assert!(!temps.is_empty());
                    // The finished one already has the config's own mode.
                    assert!(temps.iter().any(|temp| mode(&fixture.dir.join(temp)) == 0o600));
                }
            });
            fixture.assert_written(done, Backup::Made);
            assert_eq!((mode(&fixture.config), mode(&fixture.backup())), (wanted, wanted));
        }
    }

    #[test]
    fn a_mode_that_changes_meanwhile_is_a_change() {
        let fixture = Fixture::new(Some(ORIGINAL));
        fs::set_permissions(&fixture.config, fs::Permissions::from_mode(0o644)).unwrap();
        let done = fixture.connect_with(|step| {
            if step == Step::BeforeLastLook {
                fs::set_permissions(&fixture.config, fs::Permissions::from_mode(0o600)).unwrap();
            }
        });
        assert_eq!(done, Err(Problem::ChangedMeanwhile));
        fixture.assert_untouched(ORIGINAL);
        assert_eq!(mode(&fixture.config), 0o600);
    }

    #[test]
    fn a_pipe_is_refused_without_waiting_for_a_writer() {
        let fixture = Fixture::new(None);
        make_fifo(&fixture.config).unwrap();
        assert_eq!(fixture.connect(), Err(Problem::NotAFile));
    }

    #[test]
    fn a_folder_that_takes_no_file_is_refused() {
        if is_root() {
            skipped("root writes anywhere");
            return;
        }
        let fixture = Fixture::new(Some(ORIGINAL));
        fs::set_permissions(&fixture.dir, fs::Permissions::from_mode(0o500)).unwrap();
        let done = fixture.connect();
        fs::set_permissions(&fixture.dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(done, Err(Problem::NotWritable));
        fixture.assert_untouched(ORIGINAL);
    }

    #[test]
    fn root_keeps_somebody_elses_file_theirs() {
        if !is_root() {
            skipped("only root can make a file somebody else's");
            return;
        }
        let fixture = Fixture::new(Some(ORIGINAL));
        chown(&fixture.config, Some(12345), Some(12346)).unwrap();
        fixture.assert_written(fixture.connect(), Backup::Made);
        for path in [&fixture.config, &fixture.backup()] {
            let meta = fs::metadata(path).unwrap();
            assert_eq!((meta.uid(), meta.gid()), (12345, 12346));
        }
    }
}
