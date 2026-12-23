use super::*;
use crate::test_support::TestDir;
use std::process::{Child, Command, Stdio};

/// A `sleep` set up by `prepare`, killed when dropped.
struct Sleeper(Child);

impl Sleeper {
    fn start(prepare: impl FnOnce(&mut Command)) -> Self {
        let mut command = Command::new("sleep");
        command.arg("60");
        prepare(&mut command);
        Self(command.spawn().expect("`sleep` runs everywhere"))
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        // One that already exited has nothing left to stop.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn share(label: &str) -> (TestDir, PathBuf) {
    let dir = TestDir::new(label);
    // As the kernel spells it, which is what the links say.
    let root = fs::canonicalize(&*dir).unwrap().join("share");
    fs::create_dir(&root).unwrap();
    (dir, root)
}

#[test]
fn a_process_with_a_file_open_there_is_found_and_named() {
    let (_dir, root) = share("open-files-fd");
    let file = fs::File::create(root.join("held.txt")).unwrap();
    // The test's own handle goes with the closure's.
    let holding = Sleeper::start(|command| {
        command.stdin(Stdio::from(file));
    });

    assert_eq!(pids_under(&root), Some(vec![holding.0.id()]));
    let named = holder(holding.0.id()).expect("it's running");
    assert_eq!(named.kind, HolderKind::Unclassified);
    assert!(!named.name.is_empty());
}

#[test]
fn a_process_working_there_is_found() {
    let (_dir, root) = share("open-files-cwd");
    fs::create_dir(root.join("inside")).unwrap();
    let working = Sleeper::start(|command| {
        command.current_dir(root.join("inside"));
    });
    assert_eq!(pids_under(&root), Some(vec![working.0.id()]));
}

/// `public` and `public,user=…` are two mounts of one share, one path the start of the other.
#[test]
fn a_sibling_whose_name_starts_the_same_is_not_there() {
    let (_dir, root) = share("open-files-sibling");
    let sibling = root.with_file_name("share,user=test_user_1");
    fs::create_dir(&sibling).unwrap();
    let _working = Sleeper::start(|command| {
        command.current_dir(&sibling);
    });
    assert_eq!(pids_under(&root), Some(Vec::new()));
}

/// Our own copy half-written there has to stop the unmount. Our own folder listing doesn't: on a
/// dead share it's stuck, and would keep the share mounted.
#[test]
fn we_count_for_a_file_and_not_for_a_folder() {
    let (_dir, root) = share("open-files-ours");
    let _listing = cmdr_fs::dir_read::read_dir(&root).unwrap();
    assert_eq!(pids_under(&root), Some(Vec::new()));

    let _writing = fs::File::create(root.join("copy.part")).unwrap();
    assert_eq!(pids_under(&root), Some(vec![std::process::id()]));
    assert_eq!(holder(std::process::id()).map(|us| us.kind), Some(HolderKind::Cmdr));
}
