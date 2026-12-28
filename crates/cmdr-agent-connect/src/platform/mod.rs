//! What replacing somebody's file takes per OS: keeping its owner, and putting the new file in its
//! place with the old one's access.

use std::fs::{File, Metadata};
use std::io;
use std::path::Path;

#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod imp;

const _: fn(&File, &Metadata) -> io::Result<()> = keep_owner;
const _: fn(&Path, &Path) -> io::Result<()> = replace;

/// Gives the new `file` the owner and group `like` has.
pub(crate) use imp::keep_owner;

/// Puts the finished file at the first path over the one at the second.
pub(crate) use imp::replace;

/// After a replacement that failed halfway: gives the old file, moved to `aside`, its name back,
/// unless something has that name. If it can't, the file stays at `aside`.
#[cfg(any(windows, test))]
fn put_back(aside: &Path, old: &Path) {
    if cmdr_fs::disk::exists(aside) {
        let _ = cmdr_local::rename_local_exclusive(aside, old); // The caller looks whether it's there.
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use cmdr_fs::testing::TestDir;

    use super::*;

    #[test]
    fn a_replacement_puts_the_new_file_there_and_leaves_nothing_else() {
        let dir = TestDir::new("agent-connect-replace");
        let (new, old) = (dir.join("new"), dir.join("old"));
        fs::write(&new, "new").unwrap();
        fs::write(&old, "old").unwrap();
        replace(&new, &old).unwrap();
        assert_eq!(fs::read_to_string(&old).unwrap(), "new");
        assert_eq!(cmdr_fs::dir_read::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn a_file_moved_aside_comes_back_unless_its_name_is_taken() {
        let dir = TestDir::new("agent-connect-put-back");
        let (aside, old) = (dir.join("aside"), dir.join("old"));
        fs::write(&aside, "old").unwrap();
        put_back(&aside, &old);
        assert_eq!(fs::read_to_string(&old).unwrap(), "old");
        assert!(!aside.exists());

        fs::write(&aside, "older").unwrap();
        put_back(&aside, &old);
        assert_eq!(fs::read_to_string(&old).unwrap(), "old");
        assert_eq!(fs::read_to_string(&aside).unwrap(), "older");
    }
}
