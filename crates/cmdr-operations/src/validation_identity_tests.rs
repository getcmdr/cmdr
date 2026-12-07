//! "Is the destination inside a source?" by file identity, the answer that sees a
//! folder through every spelling it has (#1639). The walk itself runs on every OS
//! here; the guard asks it on Windows only, where `canonicalize` leaves a loopback or
//! mapped share apart from the drive path it shows.

use std::fs;
use std::path::PathBuf;

use cmdr_fs::testing::TestDir;

use super::source_at_or_above_by_identity;

#[test]
fn a_destination_under_a_source_folder_is_found_by_identity() {
    let dir = TestDir::new("identity_inside_nested");
    let source = dir.join("x");
    fs::create_dir_all(source.join("sub")).unwrap();
    let sources = vec![source.clone()];

    let found = source_at_or_above_by_identity(&sources, &source.join("sub")).unwrap();

    assert_eq!(found, Some(&source));
}

#[test]
fn the_source_folder_itself_counts_as_inside() {
    let dir = TestDir::new("identity_inside_itself");
    let source = dir.join("x");
    fs::create_dir_all(&source).unwrap();
    let sources = vec![source.clone()];

    assert_eq!(
        source_at_or_above_by_identity(&sources, &source).unwrap(),
        Some(&source)
    );
}

/// The destination's tail that doesn't exist yet is skipped, and the walk goes on up.
#[test]
fn a_missing_tail_under_a_source_is_still_inside() {
    let dir = TestDir::new("identity_inside_missing_tail");
    let source = dir.join("x");
    fs::create_dir_all(&source).unwrap();
    let sources = vec![source.clone()];

    let found = source_at_or_above_by_identity(&sources, &source.join("new").join("deeper")).unwrap();

    assert_eq!(found, Some(&source));
}

#[test]
fn a_sibling_or_a_parent_of_the_source_is_not_inside() {
    let dir = TestDir::new("identity_inside_sibling");
    let source = dir.join("x");
    let sibling = dir.join("y");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    let sources = vec![source];

    assert_eq!(source_at_or_above_by_identity(&sources, &sibling).unwrap(), None);
    assert_eq!(source_at_or_above_by_identity(&sources, &dir.join("x2")).unwrap(), None);
    assert_eq!(source_at_or_above_by_identity(&sources, &dir).unwrap(), None);
}

/// A file source has nothing inside it, so it never matches.
#[test]
fn a_file_source_is_never_a_folder_above() {
    let dir = TestDir::new("identity_inside_file_source");
    let file = dir.join("a.txt");
    fs::write(&file, b"a").unwrap();
    let sources: Vec<PathBuf> = vec![file.clone()];

    assert_eq!(source_at_or_above_by_identity(&sources, &file).unwrap(), None);
}

/// The issue's own repro: `D:/x` copied into `//localhost/D$/x/sub`. `canonicalize`
/// keeps the share spelling (`\\?\UNC\localhost\D$\x\sub`), so only identity sees that
/// it's the source's own subfolder; before #1639 the copy recursed until the disk filled.
#[cfg(windows)]
mod windows {
    use std::fs;
    use std::path::{Path, PathBuf};

    use cmdr_fs::testing::{SKIP_MARKER, TestDir};

    use super::super::validate_destination_not_inside_source;
    use crate::types::WriteOperationError;

    /// `folder` as its drive's admin share (`\\localhost\D$\…`) reaches it, or `None`
    /// (saying why) when the share isn't reachable: it needs an administrator's token.
    #[expect(
        clippy::print_stderr,
        reason = "a skip says why, the way `cmdr_fs::testing::skip_without_symlinks` does"
    )]
    fn through_the_admin_share(folder: &Path) -> Option<PathBuf> {
        let canonical = folder.canonicalize().expect("canonicalize the folder");
        let text = canonical.to_string_lossy().into_owned();
        let local = text.strip_prefix(r"\\?\").unwrap_or(&text);
        let mut chars = local.chars();
        let (Some(letter), Some(':')) = (chars.next(), chars.next()) else {
            eprintln!("{SKIP_MARKER}the temp folder isn't on a drive letter ({local})");
            return None;
        };
        let rest = local[2..].trim_start_matches('\\');
        let through_share = PathBuf::from(format!(r"\\localhost\{letter}$\{rest}"));
        if fs::metadata(&through_share).is_err() {
            eprintln!("{SKIP_MARKER}\\\\localhost\\{letter}$ isn't reachable here (no administrator token)");
            return None;
        }
        Some(through_share)
    }

    #[test]
    fn copying_a_folder_into_its_own_loopback_share_alias_is_refused() {
        let dir = TestDir::new("identity_inside_loopback");
        let source = dir.join("x");
        fs::create_dir_all(source.join("sub")).unwrap();
        let Some(source_through_share) = through_the_admin_share(&source) else {
            return;
        };

        for destination in [
            source_through_share.join("sub"),
            source_through_share.join("new-folder"),
            source_through_share.clone(),
        ] {
            let result = validate_destination_not_inside_source(std::slice::from_ref(&source), &destination);
            assert!(
                matches!(result, Err(WriteOperationError::DestinationInsideSource { .. })),
                "{} → {}: {result:?}",
                source.display(),
                destination.display()
            );
        }
    }

    /// The other direction: the share spelling as the source, the drive path inside it.
    #[test]
    fn copying_a_loopback_share_folder_into_its_own_drive_path_is_refused() {
        let dir = TestDir::new("identity_inside_loopback_reverse");
        let source = dir.join("x");
        fs::create_dir_all(source.join("sub")).unwrap();
        let Some(source_through_share) = through_the_admin_share(&source) else {
            return;
        };

        let result = validate_destination_not_inside_source(&[source_through_share], &source.join("sub"));

        assert!(
            matches!(result, Err(WriteOperationError::DestinationInsideSource { .. })),
            "{result:?}"
        );
    }

    /// A sibling reached through the share is not inside, so the walk refuses nothing extra.
    #[test]
    fn a_sibling_through_the_loopback_share_is_allowed() {
        let dir = TestDir::new("identity_inside_loopback_sibling");
        let source = dir.join("x");
        let sibling = dir.join("y");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&sibling).unwrap();
        let Some(sibling_through_share) = through_the_admin_share(&sibling) else {
            return;
        };

        let result = validate_destination_not_inside_source(std::slice::from_ref(&source), &sibling_through_share);

        assert!(result.is_ok(), "{result:?}");
    }
}
