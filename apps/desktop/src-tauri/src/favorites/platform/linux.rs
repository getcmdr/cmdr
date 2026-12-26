//! The Linux arm: the home folder first, as GNOME Files and Dolphin list it, then the Desktop,
//! Documents, and Downloads folders wherever `user-dirs.dirs` puts them
//! (`cmdr_os_shell::platform::xdg_user_dirs`), so a German desktop seeds `~/Schreibtisch`. A folder the
//! file turns off (points at the home folder) isn't seeded twice.

use std::path::{Path, PathBuf};

use cmdr_os_shell::platform::xdg_user_dirs::{self, UserDir, UserDirs};

pub(crate) fn default_seed(home: &Path) -> Vec<(PathBuf, &'static str, char)> {
    seed_from(home, &xdg_user_dirs::of_this_user(home))
}

fn seed_from(home: &Path, dirs: &UserDirs) -> Vec<(PathBuf, &'static str, char)> {
    let seeded = [
        (UserDir::Desktop, "Desktop", 'D'),
        (UserDir::Documents, "Documents", 'O'),
        (UserDir::Downloads, "Downloads", 'W'),
    ]
    .into_iter()
    .filter_map(|(dir, name, letter)| Some((dirs.get(dir)?.to_path_buf(), name, letter)));
    std::iter::once((home.to_path_buf(), "Home", 'H'))
        .chain(seeded)
        .collect()
}

/// No cloud row ships a default letter here: iCloud Drive's `I` is macOS-only.
pub(crate) fn cloud_letter() -> Option<(String, char)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_the_home_folder_first() {
        let home = Path::new("/home/me");
        let seed = seed_from(home, &UserDirs::english(home));
        assert_eq!(seed[0], (PathBuf::from("/home/me"), "Home", 'H'));
        let names: Vec<&str> = seed.iter().map(|(_, name, _)| *name).collect();
        assert_eq!(names, vec!["Home", "Desktop", "Documents", "Downloads"]);
        assert_eq!(seed[3].0, PathBuf::from("/home/me/Downloads"));
    }

    /// A desktop in another language names the folders its own way: the seed follows them,
    /// and skips one the file points at the home folder.
    #[test]
    fn seeds_the_folders_where_user_dirs_puts_them() {
        let home = Path::new("/home/me");
        let dirs = UserDirs::parse(
            b"XDG_DESKTOP_DIR=\"$HOME/\"\nXDG_DOCUMENTS_DIR=\"$HOME/Dokumente\"\nXDG_DOWNLOAD_DIR=\"/data/Downloads\"\n",
            home,
        );
        assert_eq!(
            seed_from(home, &dirs),
            vec![
                (PathBuf::from("/home/me"), "Home", 'H'),
                (PathBuf::from("/home/me/Dokumente"), "Documents", 'O'),
                (PathBuf::from("/data/Downloads"), "Downloads", 'W'),
            ]
        );
    }
}
