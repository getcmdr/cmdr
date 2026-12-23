//! macOS: which bundle this process runs as, and whether it's the one a user installs.

use crate::prod_instance::non_prod_env_var_in;

/// The bundle identifier a shipped Cmdr carries (`tauri.conf.json` § `identifier`). Dev,
/// per-worktree, and E2E instances carry a `-<instance>` suffix instead, which is what
/// keeps them out of the `NSFileViewer` key (`crate::reveal`). See [`own_bundle_id`].
pub(crate) const PRODUCTION_BUNDLE_ID: &str = "com.veszelovszki.cmdr";

/// The bundle id this process may write into the `NSFileViewer` key, or `None` when it may not.
///
/// Three independent conditions, each of which alone disqualifies a build:
///
/// - a debug build (`pnpm dev` straight off `tauri.conf.json` still carries the
///   production identifier, so the identifier check alone wouldn't catch it);
/// - any harness environment (`crate::prod_instance`), which covers a release-mode E2E lane;
/// - a bundle id that isn't the production one, which is every `--worktree` and E2E
///   instance (`apps/desktop/scripts/instance-id.ts` suffixes them).
pub(crate) fn own_bundle_id() -> Option<String> {
    if cfg!(debug_assertions) {
        return None;
    }
    if non_prod_env_var_in(&|name| std::env::var_os(name).is_some()).is_some() {
        return None;
    }
    let running = running_bundle_id()?;
    (running == PRODUCTION_BUNDLE_ID).then_some(running)
}

/// This process's own bundle identifier, straight from `NSBundle`. ❌ Never a hardcoded
/// string: the dev, worktree, and E2E instances each run under their own id, and the
/// point of the check is to tell them apart.
fn running_bundle_id() -> Option<String> {
    use objc2_foundation::NSBundle;
    Some(NSBundle::mainBundle().bundleIdentifier()?.to_string())
}
