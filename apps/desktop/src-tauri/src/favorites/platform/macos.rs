//! The macOS arm: Finder's sidebar four.

use std::path::{Path, PathBuf};

pub(crate) fn default_seed(home: &Path) -> Vec<(PathBuf, &'static str, char)> {
    vec![
        (PathBuf::from("/Applications"), "Applications", 'A'),
        (home.join("Desktop"), "Desktop", 'D'),
        (home.join("Documents"), "Documents", 'O'),
        (home.join("Downloads"), "Downloads", 'W'),
    ]
}

/// The picker's default letter for iCloud Drive. `cmdr_fs::cloud_provider` exists on macOS only,
/// which is why this lives behind the seam, ❌ never a `cfg!()` branch in `mod.rs` (that still
/// compiles on Linux and Windows).
pub(crate) fn cloud_letter() -> Option<(String, char)> {
    Some((
        cmdr_fs::cloud_provider::CloudProvider::ICloudDrive
            .volume_id()
            .into_unswept(),
        'I',
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_the_finder_sidebar_four() {
        let names: Vec<&str> = default_seed(Path::new("/Users/me"))
            .iter()
            .map(|(_, name, _)| *name)
            .collect();
        assert_eq!(names, vec!["Applications", "Desktop", "Documents", "Downloads"]);
    }
}
