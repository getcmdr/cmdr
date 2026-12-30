//! A local rename whose answer never came. Only a share the OS mounted, or a drive that left, fails
//! one so: the server may have done it before the connection went, and then the moved original is at
//! the new name, the only copy there is.
//!
//! ❗ After such a rename, nothing at the name it was after is removed or renamed over, and nothing
//! there counts as somebody else's.
//!
//! The volumes' twin, which waits for the server and then looks: `transfer/cut_off_call.rs`.

use std::path::Path;

use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::VolumeError;

use super::wire_paths::engine_text;

/// What the error a rename ended in says about whether it was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Says {
    /// It wasn't: the filesystem or the server refused it.
    Refused,
    /// The item isn't at its old name, which is also what a server answers that is asked a second
    /// time after a drop, the first having done it.
    NotThere,
    /// Nothing: the connection went, or the call was broken off, before the answer came. No local
    /// disk ends a rename so.
    Unanswered,
    /// It depends on where: a disk of this computer that says so can be asked. A share says so for
    /// a drop too (Linux's soft NFS mount), and for anything the OS has no code for.
    AskTheDisk,
}

/// ❗ Exhaustive on purpose: a new class decides here.
fn says(class: OsErrorClass) -> Says {
    use OsErrorClass as Class;
    match class {
        Class::NotPermitted
        | Class::AccessDenied
        | Class::Busy
        | Class::InUseByAnotherApp
        | Class::AlreadyExists
        | Class::CrossDevice
        | Class::NotADirectory
        | Class::IsADirectory
        | Class::NotEmpty
        | Class::InvalidArgument
        | Class::InappropriateIoctl
        | Class::NotImplemented
        | Class::Unsupported
        | Class::OperationNotSupported
        | Class::FileTooLarge
        | Class::NoSpace
        | Class::QuotaExceeded
        | Class::ReadOnlyFilesystem
        | Class::TooManyLinks
        | Class::NameTooLong
        | Class::NameNotStorable
        | Class::LinkLoop
        | Class::NoAttribute => Says::Refused,
        Class::NotFound => Says::NotThere,
        Class::BrokenPipe
        | Class::NetworkDown
        | Class::NetworkUnreachable
        | Class::NetworkReset
        | Class::ConnectionAborted
        | Class::ConnectionReset
        | Class::NotConnected
        | Class::ConnectionRefused
        | Class::TimedOut
        | Class::HostDown
        | Class::HostUnreachable
        | Class::Stale
        | Class::Remote
        // The connection came back, and the server wouldn't have us again.
        | Class::AuthFailed
        | Class::AuthNeeded
        // Linux's SMB client says EAGAIN for a request a reconnect took down with it.
        | Class::WouldBlock
        | Class::Interrupted
        | Class::Canceled => Says::Unanswered,
        Class::Io
        | Class::NoDevice
        | Class::DeviceNotConfigured
        | Class::DevicePoweredOff
        | Class::DeviceError
        | Class::Protocol
        | Class::BadMessage
        | Class::OutOfMemory
        | Class::NoLocks
        | Class::Other => Says::AskTheDisk,
    }
}

/// Whether the rename of `from` onto `to` that ended in `failed_with` may have been done all the
/// same.
///
/// ❗ On a share a look at `from` proves nothing: the OS may answer it from what it remembers. Too wide
/// costs a ` (recovered)` name, too narrow can cost the only copy.
pub(crate) fn may_have_happened(failed_with: &std::io::Error, from: &Path, to: &Path) -> bool {
    // One Rust made itself has no code: a name found taken, a path the OS was never asked about.
    let Some(class) = OsErrorClass::of_io_at(failed_with, &to.to_string_lossy()) else {
        return false;
    };
    let is_there = |path: &Path| cmdr_fs::disk::symlink_metadata(path).is_ok();
    let on_a_share = || to.parent().is_some_and(crate::mounted_dates::is_on_a_mounted_share);
    match says(class) {
        Says::Refused => false,
        Says::NotThere => is_there(to) && on_a_share(),
        Says::Unanswered => true,
        Says::AskTheDisk => !is_there(from) || on_a_share(),
    }
}

/// [`may_have_happened`] for a volume's rename, which a share the OS mounted can be behind as well.
/// Nothing is looked at: one that isn't surely a refusal counts.
pub(crate) fn a_volumes_may_have_happened(failed_with: &VolumeError) -> bool {
    match failed_with {
        VolumeError::NotFound(_) => true,
        failed => {
            failed.transport_fault().is_some() || failed.os_class().is_some_and(|class| says(class) != Says::Refused)
        }
    }
}

/// Runs `rename`, the one that takes `from` to `to`. One that may have happened without saying so is
/// something the operation can't account for, so its history never says that nothing changed.
pub(crate) fn asked(
    state: &super::state::WriteOperationState,
    from: &Path,
    to: &Path,
    rename: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    #[cfg(test)]
    let rename = || state.scope().lost_answers().over(from, to, rename);
    rename().inspect_err(|e| {
        if may_have_happened(e, from, to) {
            state.endings.something_unaccounted();
        }
    })
}

/// [`asked`], for the rename that gives an item its name at the destination: one in doubt is marked,
/// so the operation can name the item (`not_sure.rs`).
pub(crate) fn asked_to_land(
    state: &super::state::WriteOperationState,
    from: &Path,
    to: &Path,
    rename: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    asked(state, from, to, rename).inspect_err(|e| {
        is_landing_in_doubt(state, e, from, to);
    })
}

/// [`may_have_happened`] for the rename that was to give an item its name, marking `to` when so. ❗ Once
/// in doubt it stays so, whatever a later look at the disk says.
pub(crate) fn is_landing_in_doubt(
    state: &super::state::WriteOperationState,
    failed_with: &std::io::Error,
    from: &Path,
    to: &Path,
) -> bool {
    let not_sure = &state.carry_on.not_sure;
    let in_doubt = not_sure.is_unsure_of(&engine_text(to)) || may_have_happened(failed_with, from, to);
    if in_doubt {
        not_sure.may_have_landed(|| engine_text(to));
    }
    in_doubt
}

/// Test seam: which local renames of an operation get no answer.
#[cfg(test)]
pub(crate) mod lost {
    use std::path::Path;
    use std::sync::Mutex;

    use cmdr_fs::ignore_poison::IgnorePoison;
    use cmdr_fs::os_error::OsErrorClass;

    /// One rename without an answer.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct LostAnswer {
        /// Whether the rename was done all the same.
        pub(crate) happened: bool,
        /// What the OS says instead.
        pub(crate) reads_as: OsErrorClass,
    }

    /// Those of `classes` this OS has a code for, so the only ones a [`LostAnswer`] can read as: Windows
    /// has none for `Stale`, which is NFS'. ❗ Never empty, or a test over them would check nothing.
    pub(crate) fn said_here(classes: impl IntoIterator<Item = OsErrorClass>) -> Vec<OsErrorClass> {
        let said: Vec<_> = (classes.into_iter())
            .filter(|class| class.host_code().is_some())
            .collect();
        assert!(!said.is_empty(), "this OS has a code for none of them");
        said
    }

    type Loses = Box<dyn FnMut(&Path, &Path) -> Option<LostAnswer> + Send>;

    /// One operation's lost answers.
    // DEFAULT-OK: every rename is answered until a test says otherwise.
    #[derive(Default)]
    pub(crate) struct LostAnswers(Mutex<Option<Loses>>);

    impl LostAnswers {
        /// Asks `loses` about every rename from here on, by where it's from and to.
        pub(crate) fn set(&self, loses: impl FnMut(&Path, &Path) -> Option<LostAnswer> + Send + 'static) {
            *self.0.lock_ignore_poison() = Some(Box::new(loses));
        }

        pub(super) fn over(
            &self,
            from: &Path,
            to: &Path,
            rename: impl FnOnce() -> std::io::Result<()>,
        ) -> std::io::Result<()> {
            let lost = self.0.lock_ignore_poison().as_mut().and_then(|loses| loses(from, to));
            let Some(LostAnswer { happened, reads_as }) = lost else {
                return rename();
            };
            if happened {
                rename()?;
            }
            let code = reads_as.host_code().expect("this OS has a code for it (`said_here`)");
            Err(std::io::Error::from_raw_os_error(code))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::lost::said_here;
    use super::*;
    use crate::mounted_dates::played::PlayedMount;
    use cmdr_fs::testing::TestDir;

    fn error(class: OsErrorClass) -> Option<std::io::Error> {
        class.host_code().map(std::io::Error::from_raw_os_error)
    }

    /// Whether a rename that ended in `class` is in doubt, with the item still at its old name, and
    /// with it gone.
    fn in_doubt(dir: &TestDir, class: OsErrorClass) -> (bool, bool) {
        let (there, gone, to) = (dir.join("there"), dir.join("gone"), dir.join("to"));
        std::fs::write(&there, "there").expect("write");
        let error = error(class).expect("this OS has a code for it (`said_here`)");
        (
            may_have_happened(&error, &there, &to),
            may_have_happened(&error, &gone, &to),
        )
    }

    #[test]
    fn a_class_this_os_has_no_code_for_is_left_out_and_never_all_of_them() {
        // No OS has a code for `Other`.
        let said = said_here([OsErrorClass::Other, OsErrorClass::TimedOut, OsErrorClass::Io]);
        assert_eq!(said, [OsErrorClass::TimedOut, OsErrorClass::Io]);
        assert!(std::panic::catch_unwind(|| said_here([OsErrorClass::Other])).is_err());
    }

    #[test]
    fn a_failed_rename_on_this_computers_disk_is_in_doubt_by_its_code_and_a_look() {
        let dir = TestDir::new("unanswered-rename-disk");
        let cells = [
            (OsErrorClass::TimedOut, (true, true)),
            (OsErrorClass::NotConnected, (true, true)),
            (OsErrorClass::Io, (false, true)),
            (OsErrorClass::NoDevice, (false, true)),
            (OsErrorClass::AccessDenied, (false, false)),
            (OsErrorClass::NotFound, (false, false)),
            (OsErrorClass::NoSpace, (false, false)),
        ];
        for (class, expected) in cells {
            assert_eq!(in_doubt(&dir, class), expected, "{class:?}");
        }
    }

    /// ❗ On a share the look at the old name is one the OS can answer from memory, so only a refusal
    /// counts as one. What each system says for a request a drop took with it is in here.
    #[test]
    fn a_failed_rename_on_a_share_is_in_doubt_unless_it_was_refused() {
        let dir = TestDir::new("unanswered-rename-share");
        let _mount = PlayedMount::at(&dir);
        for class in said_here([
            OsErrorClass::TimedOut,
            OsErrorClass::NotConnected,
            OsErrorClass::ConnectionRefused,
            OsErrorClass::HostDown,
            OsErrorClass::Stale,
            OsErrorClass::WouldBlock,
            OsErrorClass::Interrupted,
            OsErrorClass::Canceled,
            OsErrorClass::Io,
            OsErrorClass::NoDevice,
            OsErrorClass::DeviceNotConfigured,
        ]) {
            assert_eq!(in_doubt(&dir, class), (true, true), "{class:?}");
        }
        for class in said_here([
            OsErrorClass::NotPermitted,
            OsErrorClass::AccessDenied,
            OsErrorClass::Busy,
            OsErrorClass::InUseByAnotherApp,
            OsErrorClass::AlreadyExists,
            OsErrorClass::NotEmpty,
            OsErrorClass::NoSpace,
            OsErrorClass::QuotaExceeded,
            OsErrorClass::ReadOnlyFilesystem,
            OsErrorClass::NameTooLong,
            OsErrorClass::Unsupported,
        ]) {
            assert_eq!(in_doubt(&dir, class), (false, false), "{class:?}");
        }
        // Codes no table names: ERROR_UNEXP_NET_ERR on Windows, and made-up ones elsewhere.
        let unnamed = std::io::Error::from_raw_os_error(if cfg!(windows) { 59 } else { 9_999 });
        assert!(may_have_happened(&unnamed, &dir.join("there"), &dir.join("to")));
    }

    /// A server that did it, lost the connection, and is asked again finds nothing at the old name.
    #[test]
    fn an_item_not_found_on_a_share_is_in_doubt_once_something_has_the_new_name() {
        let dir = TestDir::new("unanswered-rename-not-found");
        let (from, to) = (dir.join("from"), dir.join("to"));
        let not_found = error(OsErrorClass::NotFound).expect("every OS has it");
        let mount = PlayedMount::at(&dir);
        assert!(!may_have_happened(&not_found, &from, &to), "nothing went anywhere");
        std::fs::write(&to, "the moved").expect("write");
        assert!(may_have_happened(&not_found, &from, &to));
        drop(mount);
        assert!(!may_have_happened(&not_found, &from, &to), "a local disk answers once");
    }

    /// ❗ Marked for an operation that carries on past failures, and for good: a later look that finds the
    /// item back at its old name may be answered from memory.
    #[test]
    fn a_landing_in_doubt_is_marked_and_stays_in_doubt() {
        let dir = TestDir::new("unanswered-rename-marked");
        let engine = crate::testing::TestOperations::new();
        let state = || engine.new_operation_state(std::time::Duration::ZERO);
        let (from, to) = (dir.join("from"), dir.join("to"));
        std::fs::write(&from, "from").expect("write");
        let lost = || error(OsErrorClass::TimedOut).expect("every OS has it");
        let refused = error(OsErrorClass::AccessDenied).expect("every OS has it");
        let place = engine_text(&to);

        let carrying_on = state().carrying_on();
        asked_to_land(&carrying_on, &from, &to, || {
            Err(error(OsErrorClass::AccessDenied).expect("a code"))
        })
        .expect_err("refused");
        assert!(
            !carrying_on.carry_on.not_sure.is_unsure_of(&place),
            "a refusal is an answer"
        );
        asked_to_land(&carrying_on, &from, &to, || Err(lost())).expect_err("no answer");
        assert!(carrying_on.carry_on.not_sure.is_unsure_of(&place));
        assert!(is_landing_in_doubt(&carrying_on, &refused, &from, &to));

        let stopping = state();
        asked_to_land(&stopping, &from, &to, || Err(lost())).expect_err("no answer");
        assert!(
            !stopping.carry_on.not_sure.is_unsure_of(&place),
            "nothing is kept with the switch off"
        );
        assert!(
            is_landing_in_doubt(&stopping, &lost(), &from, &to),
            "but the doubt is the same"
        );
    }
}
