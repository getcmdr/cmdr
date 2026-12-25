//! A mirror from an archive, from the comparison to the files: through the app's own routes, off a
//! volume with no local path, as a server's archive is read.

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, build_zip, links_archive, stored};
use cmdr_sync::model::{CompareBy, CompareOptions, SyncMode};

use super::run_test::{roomy, run};
use super::test_support::{Disk, opened, store};
use crate::ignore_poison::IgnorePoison;

/// Mirrors the folder `from` of an archive on one drive onto `/R` of another, and answers what the
/// engine had to say against it.
async fn mirror(from: &str, archives: &Disk, right: &Disk) -> usize {
    let sessions = store();
    let (id, ready) = opened(
        &sessions,
        archives.at(from),
        right.at("/R"),
        SyncMode::MirrorRight,
        // Not every format here records a date.
        CompareOptions {
            by: CompareBy::SizeOnly,
            ..CompareOptions::default()
        },
    )
    .await;
    ready.expect("ready");
    let (started, events) = run(&sessions, &id, roomy()).await;
    started.expect("the run starts");
    events.errors.lock_ignore_poison().len()
}

/// Three files, the last one past where a cut goes.
const FILES: [LinkItem<'static>; 3] = [
    LinkItem::File("a.txt", b"the first file, all of it"),
    LinkItem::File("b.txt", b"the second file, all of it"),
    LinkItem::File("c.txt", b"the third file, all of it"),
];

#[tokio::test]
async fn a_mirror_makes_the_right_a_copy_of_every_kind_of_archive() {
    for format in LinksFormat::ALL {
        let whole = links_archive(format, &FILES);
        let in_a_zip = build_zip(&[stored(format.file_name(), whole.clone())]);
        for (name, bytes, from) in [
            (format.file_name(), whole, format!("/A/{}", format.file_name())),
            ("outer.zip", in_a_zip, format!("/A/outer.zip/{}", format.file_name())),
        ] {
            let (archives, right) = (Disk::new("archives"), Disk::new("archive-right"));
            archives.file(&format!("/A/{name}"), &bytes, 1_000).await;
            right.file("/R/b.txt", b"older", 100).await;
            right.file("/R/extra.txt", b"extra", 100).await;

            let errors = mirror(&from, &archives, &right).await;

            assert_eq!(errors, 0, "{from}");
            for item in &FILES {
                let LinkItem::File(rel, text) = item else { continue };
                assert_eq!(
                    right.read(&format!("/R/{rel}")).await.as_deref(),
                    Some(*text),
                    "{from}: {rel}"
                );
            }
            assert!(!right.has("/R/extra.txt").await, "{from}");
        }
    }
}

/// A download that stopped early still lists what came before the cut, in the formats read front to
/// back. What the list lacks isn't gone from the archive, so the other side keeps it.
#[tokio::test]
async fn what_a_cut_off_archive_lost_stays_on_the_other_side() {
    for format in [LinksFormat::Rar, LinksFormat::Lha, LinksFormat::Tar] {
        let whole = links_archive(format, &FILES);
        // Inside the second file's data; a tar only lists in part where the cut falls between two.
        let cut = match format {
            LinksFormat::Tar => 4 * 512,
            _ => whole
                .windows(8)
                .position(|w| w == b"e second")
                .expect("stored as it is"),
        };
        let name = format.file_name();
        let (archives, right) = (Disk::new("cut"), Disk::new("cut-right"));
        archives.file(&format!("/A/{name}"), &whole[..cut], 1_000).await;
        right.file("/R/c.txt", b"the only whole one", 100).await;
        right.file("/R/older/d.txt", b"d", 100).await;

        mirror(&format!("/A/{name}"), &archives, &right).await;

        let here = right.read("/R/c.txt").await;
        assert_eq!(here.as_deref(), Some(&b"the only whole one"[..]), "{name}");
        assert!(right.has("/R/older/d.txt").await, "{name}");
        assert!(right.has("/R/a.txt").await, "{name}: what's there still arrives");
    }
}

/// A zip may hold files its listing leaves out (`Volume::unlisted_files`). What it doesn't show isn't
/// known to be missing from it either, so the other side keeps it.
#[tokio::test]
async fn what_an_archive_cant_show_stays_on_the_other_side() {
    let zip = build_zip(&[
        stored("a.txt", "a"),
        stored("__MACOSX/notes.txt", "in the zip, never listed"),
    ]);
    let (archives, right) = (Disk::new("unlisted"), Disk::new("unlisted-right"));
    archives.file("/A/some.zip", &zip, 1_000).await;
    right.file("/R/__MACOSX/notes.txt", b"the one within reach", 100).await;

    let errors = mirror("/A/some.zip", &archives, &right).await;

    assert_eq!(errors, 0);
    assert!(right.has("/R/a.txt").await, "what's listed still arrives");
    let here = right.read("/R/__MACOSX/notes.txt").await;
    assert_eq!(here.as_deref(), Some(&b"the one within reach"[..]));
}
