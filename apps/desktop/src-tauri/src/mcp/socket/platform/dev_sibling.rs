//! Whether a macOS peer is our own `cmdr-cli` in a dev build.

use std::path::Path;

/// Whether a peer counts as our own `cmdr`, in a dev build: it's `cmdr-cli` in the running app's own folder.
/// Why: a dev `cmdr-cli` is ad hoc, so it can't pass the release requirement, and without this every dev agent
/// would read as the `cmdr-cli` binary itself and no grant could be tried. `e2e_honored` is
/// `E2E_HONORED`, passed in so a debug test covers the release arm, where this is always `false`.
fn is_dev_sibling(e2e_honored: bool, peer_exe: &Path, own_exe: &Path) -> bool {
    e2e_honored
        && peer_exe.file_stem().is_some_and(|stem| stem == "cmdr-cli")
        && peer_exe.parent().is_some()
        && peer_exe.parent() == own_exe.parent()
}

/// The dev sibling rule against this process's own executable.
pub(super) fn is_our_dev_sibling(peer_exe: &Path) -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|own| is_dev_sibling(crate::test_mode::E2E_HONORED, peer_exe, &own))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dev_sibling_rule_matches_only_a_neighbour_named_cmdr_cli() {
        let own = Path::new("/work/target/debug/cmdr");
        assert!(is_dev_sibling(true, Path::new("/work/target/debug/cmdr-cli"), own));
        assert!(is_dev_sibling(true, Path::new("/work/target/debug/cmdr-cli.exe"), own));
        assert!(
            !is_dev_sibling(true, Path::new("/work/target/debug/other"), own),
            "another name"
        );
        assert!(!is_dev_sibling(true, Path::new("/tmp/cmdr-cli"), own), "another folder");
        assert!(
            !is_dev_sibling(true, Path::new("/work/target/debug/x/cmdr-cli"), own),
            "a deeper folder"
        );
    }

    #[test]
    fn the_dev_sibling_rule_never_matches_in_a_release_build() {
        let own = Path::new("/work/target/debug/cmdr");
        assert!(!is_dev_sibling(false, Path::new("/work/target/debug/cmdr-cli"), own));
    }
}
