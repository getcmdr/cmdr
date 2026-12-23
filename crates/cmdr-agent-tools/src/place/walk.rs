//! The ONE walk from a request's path to the place it physically is, asking before it touches.
//!
//! Two doors go through it: `list_dir`'s live gate (`read/listing/gate.rs`) and the host's path door
//! for a caller with a grant (the app's `tools/scope_door.rs`), whose check is the grant's scope.
//! Both need every place on the way judged BEFORE an `lstat`, because an `lstat` that follows is
//! already the leak: it raises macOS's own prompt, and its answer (there, or not there) is what a
//! scoped caller may not learn about a place outside. `std::fs::canonicalize` would look first and
//! ask never.
//!
//! Each place is asked twice, in this order: the caller's own check, then the Full Disk Access
//! question ([`DiskAccess::before_touch`]). The caller's comes first, so a scope's "outside" never
//! depends on whether that question is on screen.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};

use cmdr_fs::physical_walk::{Step, WalkStop, resolve_physical, root_of, steps_of};

use crate::host::{DiskAccess, DiskAccessFact};

/// A request's path, ready to walk: where it starts and every step after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestSteps {
    /// The path's own root: `/`, or a drive's or a share's on Windows.
    pub start: PathBuf,
    /// The names and `..`s after it, in order.
    pub steps: VecDeque<Step>,
}

/// What stopped [`physical_place`].
#[derive(Debug)]
pub enum PlaceStop<E> {
    /// The caller's check refused a place, before anything looked at it.
    Refused {
        /// Its reason.
        why: E,
        /// The place it refused.
        place: PathBuf,
        /// What was still to resolve below it, by name.
        rest: VecDeque<Step>,
    },
    /// The Full Disk Access question is open and a privacy rule covers the next place, so nothing
    /// looked at it.
    NeedsDiskAccess,
    /// The OS wouldn't say what's at `place`.
    Io {
        /// What it answered.
        error: io::Error,
        /// The place it was asked about, its folder's links resolved.
        place: PathBuf,
        /// What was still to resolve below it.
        rest: VecDeque<Step>,
    },
    /// A link loop.
    TooManyLinks,
}

/// App text `text` as a walk's native start and steps, crossed typed: the part before its
/// first `..` name read as an app path (`app_text::parse`, a trailing `/` and `.` names
/// dropped) and crossed at `to_native`, then each later name crossed alone
/// (`AppName::to_native`) and each `..` kept as a step up, for the walk to resolve through
/// any link the OS would. `None` for text that's no absolute app path, or a name this OS can't
/// spell: there's nothing to walk to.
pub fn request_steps(text: &str) -> Option<RequestSteps> {
    use cmdr_fs::app_path::AppName;
    let names: Vec<&str> = text.split('/').collect();
    let first_up = names.iter().position(|name| *name == "..").unwrap_or(names.len());
    let head = match names[..first_up].join("/") {
        // `/..` starts at the root, as the OS reads it; relative text starts nowhere.
        head if head.is_empty() && text.starts_with('/') => "/".to_owned(),
        head => head,
    };
    let head = cmdr_fs::app_path::app_text::parse(&head).ok()?.to_native().ok()?;
    if !head.is_absolute() {
        return None;
    }
    let mut steps: VecDeque<Step> = steps_of(&head).collect();
    for name in &names[first_up..] {
        match *name {
            "" | "." => {}
            ".." => steps.push_back(Step::Up),
            name => steps.push_back(Step::Name(AppName::from_listed_text(name).ok()?.to_native().ok()?)),
        }
    }
    Some(RequestSteps {
        start: root_of(&head),
        steps,
    })
}

/// `text` as the native place it names, links unresolved: the walk's start with each name joined.
pub(crate) fn native_place(text: &str) -> Option<PathBuf> {
    let RequestSteps { start, steps } = request_steps(text)?;
    Some(steps.into_iter().fold(start, |place, step| match step {
        Step::Name(name) => place.join(name),
        Step::Up => place.parent().map_or(place.clone(), Path::to_path_buf),
    }))
}

/// Resolves `request` to the place it physically is, one component at a time, asking `check` and
/// then `access` about each place before anything looks at it. Blocking.
///
/// # Errors
///
/// [`PlaceStop`]: a refused place, an open privacy question, a place the OS wouldn't describe (one
/// that isn't there included), or a link loop.
pub fn physical_place<E>(
    request: RequestSteps,
    access: &dyn DiskAccess,
    check: &mut dyn FnMut(&Path) -> Result<(), E>,
) -> Result<PathBuf, PlaceStop<E>> {
    let mut before = |place: &Path| {
        check(place).map_err(Some)?;
        match access.before_touch(place) {
            DiskAccessFact::Pending => Err(None),
            DiskAccessFact::Open | DiskAccessFact::Refused => Ok(()),
        }
    };
    resolve_physical(request.start, request.steps, &mut before).map_err(|stop| match stop {
        WalkStop::Refused {
            why: Some(why),
            place,
            rest,
        } => PlaceStop::Refused { why, place, rest },
        WalkStop::Refused { why: None, .. } => PlaceStop::NeedsDiskAccess,
        WalkStop::Io { error, place, rest } => PlaceStop::Io { error, place, rest },
        WalkStop::TooManyLinks => PlaceStop::TooManyLinks,
    })
}

#[cfg(all(test, unix))] // the cells place real folders and links
mod tests {
    use std::cell::RefCell;
    use std::os::unix::fs::symlink;
    use std::sync::Mutex;

    use cmdr_fs::testing::TestDir;

    use super::*;

    /// Records every place it's asked about; a question on screen guards folders named `guarded`.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<PathBuf>>);

    impl DiskAccess for Recorder {
        fn before_touch(&self, place: &Path) -> DiskAccessFact {
            self.0.lock().expect("no poison").push(place.to_path_buf());
            match place.ends_with("guarded") {
                true => DiskAccessFact::Pending,
                false => DiskAccessFact::Open,
            }
        }
        fn after_denial(&self, _place: &Path) -> DiskAccessFact {
            DiskAccessFact::Open
        }
        fn holds_full_disk_access(&self) -> bool {
            false
        }
    }

    fn scratch(label: &str) -> (TestDir, PathBuf) {
        let dir = TestDir::new(label);
        let root = dir.canonicalize().expect("a real path");
        (dir, root)
    }

    fn steps(path: &Path) -> RequestSteps {
        request_steps(&path.to_string_lossy()).expect("an absolute path")
    }

    #[test]
    fn the_callers_check_comes_first_and_a_refused_place_is_never_asked_about_again() {
        let (_dir, root) = scratch("walk-order");
        std::fs::create_dir_all(root.join("in")).expect("a folder");
        symlink(root.join("out/secret"), root.join("in/link")).expect("a link");
        let access = Recorder::default();
        let checked = RefCell::new(Vec::new());
        let edge = root.join("out");
        let stop = physical_place(steps(&root.join("in/link/deep")), &access, &mut |place| {
            checked.borrow_mut().push(place.to_path_buf());
            match place == edge {
                true => Err("outside"),
                false => Ok(()),
            }
        });
        let Err(PlaceStop::Refused { why, place, rest }) = stop else {
            panic!("refused: {stop:?}");
        };
        assert_eq!((why, &place), ("outside", &edge));
        assert_eq!(rest, [Step::Name("secret".into()), Step::Name("deep".into())]);
        assert_eq!(checked.borrow().last(), Some(&edge), "the walk ended at the edge");
        let touched = access.0.lock().expect("no poison");
        assert!(
            !touched.contains(&edge),
            "nothing past the check was reached: {touched:?}"
        );
    }

    #[test]
    fn an_open_privacy_question_stops_before_the_place() {
        let (_dir, root) = scratch("walk-guarded");
        let stop = physical_place(steps(&root.join("guarded/x")), &Recorder::default(), &mut |_| {
            Ok::<(), ()>(())
        });
        assert!(matches!(stop, Err(PlaceStop::NeedsDiskAccess)));
    }

    /// A dangling link's own steps are part of what's missing: without them a caller would judge
    /// `new` and miss that the path leads to `new/.ssh`.
    #[test]
    fn a_missing_place_carries_what_was_left_to_walk_the_links_own_steps_included() {
        let (_dir, root) = scratch("walk-rest");
        symlink("new/.ssh", root.join("link")).expect("a link");
        let stop = physical_place(steps(&root.join("link/id")), &Recorder::default(), &mut |_| {
            Ok::<(), ()>(())
        });
        let Err(PlaceStop::Io { place, rest, .. }) = stop else {
            panic!("a missing place: {stop:?}");
        };
        assert_eq!(place, root.join("new"));
        assert_eq!(rest, [Step::Name(".ssh".into()), Step::Name("id".into())]);
    }
}
