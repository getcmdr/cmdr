//! macOS: `SMAppService.mainAppService`, the login item macOS 13+ lists by the app's own name
//! in System Settings > General > Login Items. Registering needs the running copy to be an app
//! bundle; a dev build out of `target/` isn't one, so it reports `Unavailable` and never asks.
//!
//! Called by message, with the framework linked by hand: the typed bindings
//! (`objc2-service-management`) would add two crates, and adding any crate re-resolves the
//! lockfile, which moved a dozen unrelated crates' `windows-sys` and `syn` when tried.

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::NSError;

use crate::background::login_item::LoginItemState;

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// `SMAppServiceStatus`, an `NSInteger`.
const STATUS_ENABLED: isize = 1;
const STATUS_REQUIRES_APPROVAL: isize = 2;
const STATUS_NOT_FOUND: isize = 3;

/// Whether this process runs from inside an `.app` bundle.
fn in_a_bundle() -> bool {
    std::env::current_exe().is_ok_and(|exe| {
        exe.ancestors()
            .any(|dir| dir.extension().is_some_and(|extension| extension == "app"))
    })
}

/// `+[SMAppService mainAppService]`, or `None` before macOS 13.
fn main_app_service() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"SMAppService")?;
    // SAFETY: a class getter with no arguments that returns the shared service object (never
    // nil on macOS 13+, typed nullable here anyway).
    unsafe { msg_send![class, mainAppService] }
}

pub(crate) fn state() -> LoginItemState {
    if !in_a_bundle() {
        return LoginItemState::Unavailable;
    }
    let Some(service) = main_app_service() else {
        return LoginItemState::Unavailable;
    };
    // SAFETY: `status` is an `SMAppServiceStatus` (`NSInteger`) getter with no arguments.
    let status: isize = unsafe { msg_send![&*service, status] };
    match status {
        STATUS_ENABLED => LoginItemState::On,
        STATUS_REQUIRES_APPROVAL => LoginItemState::NeedsApproval,
        STATUS_NOT_FOUND => LoginItemState::Unavailable,
        _ => LoginItemState::Off,
    }
}

pub(crate) fn set_enabled(enabled: bool) -> Result<(), String> {
    if !in_a_bundle() {
        return if enabled {
            Err("this build isn't an app bundle, so it can't start at login".to_string())
        } else {
            Ok(())
        };
    }
    let service = main_app_service().ok_or("this macOS has no login item service")?;
    if !enabled && state() == LoginItemState::Off {
        return Ok(());
    }
    let result: Result<(), Retained<NSError>> = if enabled {
        // SAFETY: `registerAndReturnError:` returns `BOOL` with an `NSError **` out-parameter,
        // which objc2's `_` form turns into a `Result`.
        unsafe { msg_send![&*service, registerAndReturnError: _] }
    } else {
        // SAFETY: as above, for `unregisterAndReturnError:`.
        unsafe { msg_send![&*service, unregisterAndReturnError: _] }
    };
    result.map_err(|error| error.localizedDescription().to_string())
}
