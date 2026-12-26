//! The Linux arm: wherever `user-dirs.dirs` puts the folders (a German desktop's `~/Bilder`,
//! `cmdr_os_shell::platform::xdg_user_dirs`), with XDG's Videos as the home for videos. A folder the
//! file turns off (points at home) isn't one.

use std::path::{Path, PathBuf};

use cmdr_os_shell::platform::xdg_user_dirs::{UserDir, UserDirs, of_this_user};

pub(crate) fn standard_home_folders(home: &Path) -> Vec<PathBuf> {
    in_walk_order(&of_this_user(home))
}

fn in_walk_order(dirs: &UserDirs) -> Vec<PathBuf> {
    [
        UserDir::Downloads,
        UserDir::Documents,
        UserDir::Desktop,
        UserDir::Pictures,
        UserDir::Videos,
        UserDir::Music,
    ]
    .into_iter()
    .filter_map(|dir| dirs.get(dir).map(Path::to_path_buf))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_folders_where_user_dirs_puts_them() {
        let home = Path::new("/home/test_user_1");
        let dirs = UserDirs::parse(b"XDG_PICTURES_DIR=\"$HOME/Bilder\"\nXDG_DESKTOP_DIR=\"$HOME/\"\n", home);
        assert_eq!(
            in_walk_order(&dirs),
            ["Downloads", "Documents", "Bilder", "Videos", "Music"]
                .map(|name| home.join(name))
                .to_vec()
        );
    }
}
