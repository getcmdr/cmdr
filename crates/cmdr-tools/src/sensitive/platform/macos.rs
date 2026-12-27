//! macOS: `~/Library` can't move, so only the XDG dirs a command-line tool follows can.

use std::path::{Path, PathBuf};

use super::{Dir, XDG_VARS, dirs_from};

pub(crate) fn moved_dirs() -> Vec<(Dir, PathBuf)> {
    dirs_from(XDG_VARS, |name| std::env::var_os(name))
}

/// macOS makes the folders right in `/Volumes` with their mount and removes them with it.
pub(crate) fn is_gone_mount(folder: &Path) -> bool {
    folder.parent() == Some(Path::new("/Volumes"))
}

#[cfg(test)]
mod tests {
    use super::super::super::physical::{Spelling, of_entry};
    use cmdr_operations::host::Grounds;

    #[test]
    fn a_mount_that_is_gone_is_no_answer_not_a_folder_to_come() {
        let entry = "/Volumes/cmdr-test-nobody-mounted-this/trip/x";
        assert_eq!(of_entry(entry), Spelling::Unchecked(Grounds::NO_ANSWER));
    }
}
