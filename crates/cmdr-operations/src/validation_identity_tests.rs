//! "Is the destination inside a source?" by file identity, the answer that sees a
//! folder through every spelling it has (#1639): a link, a firmlink, a Windows
//! loopback or mapped share that `canonicalize` leaves apart from the drive path.

use std::fs;
use std::path::{Path, PathBuf};

use cmdr_fs::testing::TestDir;

use super::{is_already_in_place, lands_on_itself, proven_id, validate_destination_not_inside_source};
use crate::types::WriteOperationError;

/// The source the guard refuses `destination` for, if any.
fn source_at_or_above_by_identity<'a>(
    sources: &'a [PathBuf],
    destination: &Path,
) -> Result<Option<&'a PathBuf>, WriteOperationError> {
    match validate_destination_not_inside_source(sources, destination) {
        Ok(()) => Ok(None),
        Err(WriteOperationError::DestinationInsideSource { source, .. }) => Ok(sources
            .iter()
            .find(|candidate| crate::wire_paths::engine_text(candidate) == source)),
        Err(other) => Err(other),
    }
}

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

/// A batch hashes ids where a single question pairs them, so the two agree on every pair: files,
/// folders, live links, a second name, and links that lead nowhere or round in circles.
#[test]
fn landing_on_itself_and_the_proven_ids_agree_on_every_pair() {
    use cmdr_fs::testing::{skip_without_symlinks, symlink};
    if skip_without_symlinks() {
        return;
    }
    let dir = TestDir::new("identity_pairs");
    fs::write(dir.join("file"), b"file").unwrap();
    fs::write(dir.join("other"), b"other").unwrap();
    fs::hard_link(dir.join("file"), dir.join("second-name")).unwrap();
    fs::create_dir(dir.join("folder")).unwrap();
    for (link, target) in [
        ("live-link", "file"),
        ("folder-link", "folder"),
        ("broken", "nowhere"),
        ("broken-too", "nowhere"),
        ("to-broken", "broken"),
        ("loop", "loop"),
    ] {
        symlink(target, dir.join(link)).unwrap();
    }
    let paths: Vec<PathBuf> = [
        "file",
        "other",
        "second-name",
        "folder",
        "live-link",
        "folder-link",
        "broken",
        "broken-too",
        "to-broken",
        "loop",
        "absent",
    ]
    .iter()
    .map(|name| dir.join(name))
    // The same entries by another spelling.
    .chain([dir.join("folder").join("..").join("broken")])
    .collect();

    for source in &paths {
        for destination in &paths {
            let by_ids = proven_id(source).is_some_and(|id| proven_id(destination) == Some(id));
            assert_eq!(
                lands_on_itself(source, destination),
                by_ids,
                "{source:?} on {destination:?}"
            );
        }
    }
    let one = |a: &str, b: &str| lands_on_itself(&dir.join(a), &dir.join(b));
    for link in ["live-link", "broken", "to-broken", "loop"] {
        assert!(one(link, link), "{link} is itself");
    }
    assert!(one("folder/../broken", "broken"), "by any spelling");
    assert!(
        one("live-link", "file"),
        "a link that leads somewhere is what it leads to"
    );
    for (a, b) in [
        ("broken", "broken-too"),
        ("to-broken", "broken"),
        ("broken", "file"),
        ("absent", "absent"),
    ] {
        assert!(!one(a, b) && !one(b, a), "{a} and {b}");
    }
    assert!(is_already_in_place(&dir.join("broken"), &dir.join("broken")));
    assert!(!is_already_in_place(&dir.join("broken"), &dir.join("broken-too")));
}
