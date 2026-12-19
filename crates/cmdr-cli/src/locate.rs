//! Which Cmdr this command belongs to: the bundle it ships in, that bundle's id, and the data dir
//! the id names, where the agent socket lives. The same precedence the `sh` script uses for
//! `cmdr <path>`: an explicit `CMDR_BUNDLE_ID` wins, then the enclosing bundle, then the
//! installed production app. `CMDR_DATA_DIR` overrides the data dir, as it does for the app.

use std::path::{Path, PathBuf};

use crate::platform;

/// The release bundle id, the fallback outside a bundle (`tauri.conf.json` `identifier`).
pub(crate) const PRODUCTION_BUNDLE_ID: &str = "com.veszelovszki.cmdr";

/// Where this command sits inside a bundle: `Cmdr.app/Contents/Helpers/cmdr`.
const HELPERS_DIR: &str = "Contents/Helpers";

/// Everything `cmdr` needs to find and start its Cmdr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    /// The `.app` this command ships in, when it runs from one (through any symlinks).
    pub(crate) bundle: Option<PathBuf>,
    /// `CMDR_BUNDLE_ID`, which picks the Cmdr to start over the enclosing bundle.
    pub(crate) bundle_id_override: Option<String>,
    pub(crate) data_dir: Option<PathBuf>,
}

impl Place {
    pub(crate) fn from_environment() -> Self {
        let exe = std::env::current_exe().and_then(std::fs::canonicalize).ok();
        let bundle = exe.as_deref().and_then(enclosing_bundle);
        let env = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let bundle_id_override = env("CMDR_BUNDLE_ID");
        let bundle_id = bundle_id_override
            .clone()
            .or_else(|| bundle.as_deref().and_then(bundle_id_of))
            .unwrap_or_else(|| PRODUCTION_BUNDLE_ID.to_string());
        let data_dir = env("CMDR_DATA_DIR")
            // allowed-native-text: CMDR_DATA_DIR is a native path, as the app reads it
            .map(PathBuf::from)
            .or_else(|| platform::os_data_dir().map(|base| base.join(&bundle_id)));
        Self {
            bundle,
            bundle_id_override,
            data_dir,
        }
    }
}

/// The `.app` holding `exe`, when `exe` sits in its `Contents/Helpers` and the bundle has an
/// `Info.plist`.
pub(crate) fn enclosing_bundle(exe: &Path) -> Option<PathBuf> {
    let helpers = exe.parent()?;
    let bundle = helpers.ancestors().nth(2)?;
    let is_helpers = helpers.ends_with(HELPERS_DIR);
    (is_helpers && bundle.join("Contents/Info.plist").is_file()).then(|| bundle.to_path_buf())
}

fn bundle_id_of(bundle: &Path) -> Option<String> {
    plist_value(bundle, "CFBundleIdentifier")
}

/// A string value of the bundle's `Info.plist`.
pub(crate) fn plist_value(bundle: &Path, key: &str) -> Option<String> {
    let plist = std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?;
    string_in_plist(&plist, key)
}

/// A string value from an XML `Info.plist` (what the Tauri bundler writes). A binary plist or a
/// missing key reads as `None`, and the caller falls back to a default.
pub(crate) fn string_in_plist(plist: &str, key: &str) -> Option<String> {
    let after_key = plist.split_once(&format!("<key>{key}</key>"))?.1;
    let value = after_key.trim_start().strip_prefix("<string>")?;
    let id = value.split_once("</string>")?.0.trim();
    (!id.is_empty()).then(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundle_id_comes_from_the_plists_key() {
        let plist = "<?xml version=\"1.0\"?>\n<plist><dict>\n\t<key>CFBundleName</key>\n\t<string>Cmdr</string>\n\t<key>CFBundleIdentifier</key>\n\t<string>com.veszelovszki.cmdr-dev</string>\n</dict></plist>";
        assert_eq!(
            string_in_plist(plist, "CFBundleIdentifier").as_deref(),
            Some("com.veszelovszki.cmdr-dev")
        );
        assert_eq!(
            string_in_plist("<plist><dict></dict></plist>", "CFBundleIdentifier"),
            None
        );
        assert_eq!(
            string_in_plist("<key>CFBundleIdentifier</key><string>  </string>", "CFBundleIdentifier"),
            None
        );
    }

    #[test]
    fn only_a_helpers_folder_inside_a_bundle_counts() {
        let root = tempfile::tempdir().expect("tempdir");
        let bundle = root.path().join("Cmdr.app");
        std::fs::create_dir_all(bundle.join("Contents/Helpers")).expect("mkdir");
        std::fs::write(bundle.join("Contents/Info.plist"), "<plist/>").expect("plist");

        let inside = bundle.join("Contents/Helpers/cmdr");
        assert_eq!(enclosing_bundle(&inside), Some(bundle.clone()));
        assert_eq!(enclosing_bundle(&bundle.join("Contents/MacOS/cmdr")), None);
        assert_eq!(enclosing_bundle(&root.path().join("target/debug/cmdr-cli")), None);
    }
}
