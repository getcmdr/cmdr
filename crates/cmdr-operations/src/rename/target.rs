//! Where a rename lands, built only through the door that refuses `.` and `..` as the new
//! name (#1229).
//!
//! ❗ The refusal has to read the TEXT a sender spelled: a typed app path drops a `.` name
//! (`/docs/.` reads as `/docs`), so a check on the typed target never fires, and a forced
//! rename of `/docs/a.txt` "to" `/docs/.` became a rename onto its own parent. There's no
//! other way to build a [`RenameTarget`], so every caller (the desktop's command, the browser
//! demo, a test) meets the refusal.

use cmdr_fs::app_path::{AppNameBuf, AppPath, AppPathBuf, Namer, PathArithmetic};

use super::super::mutation_error::MutationError;

/// A rename's destination: an app path whose last name, as its sender spelled it, is a real
/// name. Built only by [`RenameTarget::read`] (a sent path) and [`RenameTarget::edited`] (the
/// rename editor's text over the source's own name).
#[derive(Debug, Clone)]
pub struct RenameTarget(AppPathBuf);

impl RenameTarget {
    /// `text` (a pane's `parent/new name`) as a rename's destination, read through `read`, the
    /// host's own reading of path text (the desktop's `wire_path::start_path`, the demo's
    /// `demo_path`). A last name of `.` or `..` (a trailing `/` ignored, as the OS reads it)
    /// is refused as `NameNotAllowed { DotName }`, the rule's own words, BEFORE `read`
    /// normalizes it away.
    ///
    /// # Errors
    ///
    /// [`MutationError::NameNotAllowed`] for a dot name; whatever `read` refuses.
    pub fn read(
        text: &str,
        read: impl FnOnce(&str) -> Result<AppPathBuf, MutationError>,
    ) -> Result<Self, MutationError> {
        if ends_in_dot_name(text) {
            return Err(MutationError::NameNotAllowed {
                reason: cmdr_fs::validation::ValidationError::DotName,
            });
        }
        read(text).map(Self)
    }

    /// `from` renamed to what a person made of its SHOWN name (the inline editor's text,
    /// `edited`): `AppNameBuf::from_edit` against `from`'s own last name, so what they left
    /// untouched keeps its spelling (renaming only the extension of `caf\xE9.txt` keeps the
    /// byte), and only what they typed is read literally, through `namer` (the volume's
    /// alphabet). With no escape in the name this is the typed text itself.
    ///
    /// # Errors
    ///
    /// [`MutationError::CantRenameVolumeRoot`] for a path with no last name;
    /// [`MutationError::NameNotAllowed`] for an edit that's no plain name in `from`'s folder.
    pub fn edited(from: &AppPath, edited: &str, namer: Namer) -> Result<Self, MutationError> {
        let (Some(folder), Some(original)) = (from.parent(), from.file_name()) else {
            return Err(MutationError::CantRenameVolumeRoot);
        };
        let refused = |reason| MutationError::NameNotAllowed { reason };
        let name = AppNameBuf::from_edit(original, edited, namer)
            .map_err(|_| refused(crate::wire_paths::name_refusal(edited)))?;
        crate::wire_paths::named_child(folder, &name).map(Self).map_err(refused)
    }

    /// The destination's app path.
    pub fn as_app_path(&self) -> &AppPath {
        &self.0
    }

    /// The destination's app path, owned.
    pub fn into_app_path(self) -> AppPathBuf {
        self.0
    }
}

impl crate::Operations {
    /// The alphabet `volume_id`'s names spell in (`Volume::namer`), which a typed
    /// escape-range character is escaped through; this host's own for a volume that isn't
    /// registered (the local disk's answer).
    #[must_use]
    pub fn namer_of_volume(&self, volume_id: &str) -> Namer {
        self.host()
            .volumes()
            .get(volume_id)
            .map_or(Namer::HOST, |volume| volume.namer())
    }

    /// [`RenameTarget::edited`] in `volume_id`'s alphabet: the rename editor's target.
    ///
    /// # Errors
    ///
    /// As [`RenameTarget::edited`].
    pub fn edited_rename_target(
        &self,
        from: &AppPath,
        edited: &str,
        volume_id: &str,
    ) -> Result<RenameTarget, MutationError> {
        RenameTarget::edited(from, edited, self.namer_of_volume(volume_id))
    }
}

/// Whether `text`'s last name is `.` or `..`, a trailing `/` ignored.
fn ends_in_dot_name(text: &str) -> bool {
    matches!(text.trim_end_matches('/').rsplit('/').next(), Some("." | ".."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn as_wire(text: &str) -> Result<AppPathBuf, MutationError> {
        AppPathBuf::parse(text, cmdr_fs::app_path::PathFlavor::Posix).map_err(|_| MutationError::NameEmpty)
    }

    /// The text is judged before the reading drops its `.`: `/docs/.` would read as `/docs`.
    #[test]
    fn a_dot_or_dot_dot_new_name_is_refused_before_the_text_is_read() {
        for text in ["/docs/.", "/docs/..", "/docs/./", "/docs/..//", ".", ".."] {
            let refused = RenameTarget::read(text, |_| panic!("{text}: the reading never runs"));
            assert!(
                matches!(
                    refused,
                    Err(MutationError::NameNotAllowed {
                        reason: cmdr_fs::validation::ValidationError::DotName
                    })
                ),
                "{text}: {refused:?}"
            );
        }
    }

    /// The rename editor's text over the source's own name: renaming only the extension of
    /// `caf\xE9.txt` keeps the byte (`caf\xE9.md`), ❌ never `caf\u{FFFD}.md`; an untouched
    /// name is the source itself; plain text is the text, byte for byte.
    #[test]
    fn an_edited_name_keeps_what_the_person_left_of_the_shown_one() {
        use cmdr_fs::app_path::{AppPathBuf, Namer, PathFlavor};
        let from = AppPathBuf::from_native_posix(b"/docs/caf\xE9.txt", PathFlavor::Posix).expect("a path");
        let md = RenameTarget::edited(&from, "caf\u{FFFD}.md", Namer::Bytes).expect("a name");
        assert_eq!(
            md.as_app_path().to_native_posix().expect("bytes").as_ref(),
            b"/docs/caf\xE9.md"
        );
        let same = RenameTarget::edited(&from, "caf\u{FFFD}.txt", Namer::Bytes).expect("a name");
        assert_eq!(same.as_app_path(), &*from);

        let plain = as_wire("/docs/a.txt").expect("a path");
        let renamed = RenameTarget::edited(&plain, "b c.md", Namer::Bytes).expect("a name");
        assert_eq!(&*renamed.as_app_path().wire(), "/docs/b c.md");
        for dot in [".", ".."] {
            assert!(matches!(
                RenameTarget::edited(&plain, dot, Namer::Bytes),
                Err(MutationError::NameNotAllowed {
                    reason: cmdr_fs::validation::ValidationError::DotName
                })
            ));
        }
        assert!(matches!(
            RenameTarget::edited(&as_wire("/").expect("root"), "x", Namer::Bytes),
            Err(MutationError::CantRenameVolumeRoot)
        ));
    }

    #[test]
    fn a_real_new_name_reads_through_the_hosts_door() {
        for (text, read) in [
            ("/docs/b.txt", "/docs/b.txt"),
            ("/docs/.hidden", "/docs/.hidden"),
            ("/docs/a..", "/docs/a.."),
        ] {
            let target = RenameTarget::read(text, as_wire).expect(text);
            assert_eq!(target.as_app_path().as_str(), read);
        }
    }
}
