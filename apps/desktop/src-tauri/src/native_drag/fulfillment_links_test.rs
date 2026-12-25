//! What a drag out of an archive does with the links in it (`fulfillment.rs::make_links`):
//! each comes out as itself, last, and nothing ever goes through one (#2314).

use super::*;
use crate::file_system::volume::InMemoryVolume;
use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, links_archive};
use cmdr_archive::{ArchiveVolume, format_for_name};
use cmdr_fs::app_path::PathArithmetic as _;
use std::path::Path;
use std::sync::Arc;

struct ArchiveResolver(Arc<dyn Volume>);

impl VolumeResolver for ArchiveResolver {
    fn resolve(&self, _volume_id: &str, _source_path: &AppPath) -> Option<Arc<dyn Volume>> {
        Some(Arc::clone(&self.0))
    }
}

/// A folder with an archive of `items` in it, and `outside/`, which no drag may touch.
struct Drag {
    dir: tempfile::TempDir,
    format: LinksFormat,
}

impl Drag {
    fn of(format: LinksFormat, items: &[LinkItem<'_>]) -> Self {
        let dir = tempfile::tempdir().expect("a folder");
        std::fs::create_dir(dir.path().join("outside")).expect("a folder");
        std::fs::create_dir(dir.path().join("dropped")).expect("a folder");
        std::fs::write(dir.path().join(format.file_name()), links_archive(format, items)).expect("the archive");
        Self { dir, format }
    }

    /// Drags `inner` out, to `dropped/<leaf>`.
    async fn out(&self, inner: &str, leaf: &str) -> Result<FulfillOutcome, FulfillError> {
        let archive = AppPathBuf::from_native(&self.dir.path().join(self.format.file_name())).expect("an app path");
        let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
        let format = format_for_name(self.format.file_name()).expect("a known name");
        let host = crate::volume_host::host();
        let volume = Arc::new(ArchiveVolume::new_at(parent, archive.clone(), format, host));
        let mut source = archive;
        for name in inner.split('/') {
            source = source
                .join(&cmdr_fs::app_path::AppName::from_listed_text(name).expect("a plain name"))
                .expect("joins");
        }
        fulfill_with_resolver(&ArchiveResolver(volume), "zip", &source, &self.dropped(leaf)).await
    }

    fn dropped(&self, path: &str) -> PathBuf {
        self.dir.path().join("dropped").join(path)
    }

    fn outside_is_untouched(&self) -> bool {
        cmdr_fs::dir_read::read_dir(self.dir.path().join("outside"))
            .expect("still there")
            .next()
            .is_none()
    }
}

fn target_of(path: &Path) -> Option<String> {
    std::fs::read_link(path)
        .ok()
        .map(|target| target.to_string_lossy().into_owned())
}

#[tokio::test]
async fn a_dragged_folder_brings_its_links_as_links() {
    for format in LinksFormat::ALL {
        let drag = Drag::of(
            format,
            &[
                LinkItem::Dir("app"),
                LinkItem::Link("app/current", b"versions/a"),
                LinkItem::Link("app/gone", b"nowhere"),
                LinkItem::Dir("app/versions"),
                LinkItem::Dir("app/versions/a"),
                LinkItem::File("app/versions/a/code", b"code"),
            ],
        );
        let outcome = drag.out("app", "app 2").await.expect("lands");
        assert!(
            outcome.is_dir && outcome.links_left_out.is_empty(),
            "{format:?}: {outcome:?}"
        );
        assert_eq!(target_of(&drag.dropped("app 2/current")).as_deref(), Some("versions/a"));
        assert_eq!(target_of(&drag.dropped("app 2/gone")).as_deref(), Some("nowhere"));
        let through = std::fs::read(drag.dropped("app 2/current/code")).expect("the link works");
        assert_eq!(through, b"code", "{format:?}");
    }
}

/// CVE-2025-55188's shape: a link first, then a file "inside" it, under the same name and under
/// one this disk takes for the same (`X`, and `é` with its accent apart).
#[tokio::test]
async fn a_dragged_folder_never_writes_through_a_link_in_it() {
    for format in LinksFormat::ALL {
        let mut items = vec![
            LinkItem::Dir("app"),
            LinkItem::Link("app/x", b"../../outside"),
            LinkItem::File("app/x/planted", b"planted"),
            LinkItem::Link("app/y", b"../../outside/planted"),
            LinkItem::Link("app/Folded", b"../../outside"),
            LinkItem::File("app/folded/planted", b"planted"),
            LinkItem::Link("app/\u{e9}", b"../../outside"),
            LinkItem::File("app/e\u{301}/planted", b"planted"),
        ];
        // The test zip's writer takes a name once.
        if format != LinksFormat::Zip {
            items.push(LinkItem::File("app/y", b"planted"));
        }
        let drag = Drag::of(format, &items);
        let _ = drag.out("app", "app").await;
        assert!(drag.outside_is_untouched(), "{format:?} wrote through a link");
    }
}

/// Two links of one name, as a tar can hold them and as two names are on a disk that folds case:
/// the second finds the name taken, and stays out by name.
#[tokio::test]
async fn a_link_whose_name_is_taken_stays_out_and_is_named() {
    let drag = Drag::of(LinksFormat::Zip, &[LinkItem::Link("app/link", b"code")]);
    let archive_link = |name: &str| WaitingLink {
        source: AppPathBuf::from_native(&drag.dir.path().join("links.zip/app/link")).expect("an app path"),
        dest: drag.dropped(name),
    };
    std::fs::create_dir(drag.dropped("taken folder")).expect("a folder");
    std::fs::write(drag.dropped("taken file"), "mine").expect("a file");
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let volume = ArchiveVolume::new_at(
        parent,
        AppPathBuf::from_native(&drag.dir.path().join("links.zip")).expect("an app path"),
        format_for_name("links.zip").expect("a known name"),
        crate::volume_host::host(),
    );
    let waiting = ["taken folder", "taken file", "free", "free"].map(archive_link).into();
    let left_out = make_links(&volume, waiting).await.expect("reads");
    assert_eq!(left_out, ["taken folder", "taken file", "free"]);
    assert!(
        drag.dropped("taken folder")
            .symlink_metadata()
            .expect("still there")
            .is_dir()
    );
    assert_eq!(std::fs::read(drag.dropped("taken file")).expect("still there"), b"mine");
    assert_eq!(target_of(&drag.dropped("free")).as_deref(), Some("code"));
}

#[tokio::test]
async fn a_link_nobody_could_make_stays_out_and_the_folder_still_lands() {
    let drag = Drag::of(
        LinksFormat::Zip,
        &[
            LinkItem::Dir("app"),
            LinkItem::Link("app/bad", b"a\0b"),
            LinkItem::Link("app/empty", b""),
            LinkItem::File("app/code", b"code"),
        ],
    );
    let outcome = drag.out("app", "app").await.expect("lands");
    assert_eq!(outcome.links_left_out, ["bad", "empty"]);
    assert_eq!(std::fs::read(drag.dropped("app/code")).expect("lands"), b"code");
    assert!(drag.dropped("app/bad").symlink_metadata().is_err());
}

/// The toast says what else the archive holds that no pane shows (#2240).
#[tokio::test]
async fn an_item_out_of_an_archive_counts_the_files_the_archive_cant_show() {
    let shown = LinkItem::File("app/code", b"code");
    let drag = Drag::of(LinksFormat::Zip, &[shown, LinkItem::File("app/../up.txt", b"up")]);
    let outcome = drag.out("app", "app").await.expect("lands");
    assert_eq!(outcome.unlisted_in_archive, 1);

    let drag = Drag::of(LinksFormat::Zip, &[LinkItem::File("app/code", b"code")]);
    let outcome = drag.out("app", "app").await.expect("lands");
    assert_eq!(outcome.unlisted_in_archive, 0);
}

/// Finder leaves a file where one dragged item goes: the link takes its place, ❌ never written
/// through, and with no scratch left beside it.
#[tokio::test]
async fn one_dragged_link_replaces_finders_placeholder() {
    for format in LinksFormat::ALL {
        let drag = Drag::of(format, &[LinkItem::Link("link", b"../outside")]);
        std::fs::write(drag.dropped("link"), "").expect("the placeholder");
        let outcome = drag.out("link", "link").await.expect("lands");
        assert!(!outcome.is_dir, "{format:?}");
        assert_eq!(
            target_of(&drag.dropped("link")).as_deref(),
            Some("../outside"),
            "{format:?}"
        );
        let left = cmdr_fs::dir_read::read_dir(drag.dropped("")).expect("reads").count();
        assert_eq!(left, 1, "{format:?} left scratch behind");
        assert!(drag.outside_is_untouched(), "{format:?}");
    }
}

/// Two items of one drag whose names a disk takes for one (`X` and `x`), or an item dropped where
/// an earlier drag left a link: whichever way the second comes, it stays out, the link's target is
/// untouched, and what the first left is still there.
#[tokio::test]
async fn nothing_dragged_goes_through_a_link_an_earlier_item_left() {
    for format in LinksFormat::ALL {
        let items = [
            LinkItem::Link("to folder", b"../outside"),
            LinkItem::Link("to file", b"../outside/file"),
            LinkItem::Link("to nothing", b"../outside/planted"),
            LinkItem::Dir("folder"),
            LinkItem::File("folder/planted", b"evil"),
            LinkItem::File("file", b"evil"),
        ];
        let drag = Drag::of(format, &items);
        let theirs = drag.dir.path().join("outside/file");
        std::fs::write(&theirs, "mine").expect("write");
        for (link, target) in [
            ("to folder", "../outside"),
            ("to file", "../outside/file"),
            ("to nothing", "../outside/planted"),
        ] {
            drag.out(link, link).await.expect("the link lands");
            for item in ["folder", "file"] {
                let what = format!("{format:?}: {item} onto {link}");
                assert!(drag.out(item, link).await.is_err(), "{what}");
                assert_eq!(std::fs::read(&theirs).expect("read"), b"mine", "{what}");
                let outside = cmdr_fs::dir_read::read_dir(drag.dir.path().join("outside"));
                assert_eq!(outside.expect("list").count(), 1, "{what}: nothing new outside");
                assert_eq!(target_of(&drag.dropped(link)).as_deref(), Some(target), "{what}");
            }
        }
    }
}

/// The same one level down: a folder that meets one an earlier item left, links and all.
#[tokio::test]
async fn a_dragged_folder_goes_through_no_link_of_the_folder_it_meets() {
    for format in LinksFormat::ALL {
        for second in [
            LinkItem::File("second/a/planted", b"evil"),
            LinkItem::File("second/b", b"evil"),
        ] {
            let items = [
                LinkItem::Link("first/a", b"../../outside"),
                LinkItem::Link("first/b", b"../../outside/planted"),
                LinkItem::File("first/file", b"theirs"),
                second,
            ];
            let drag = Drag::of(format, &items);
            drag.out("first", "app").await.expect("lands");
            let _ = drag.out("second", "app").await;
            assert!(drag.outside_is_untouched(), "{format:?} wrote through a link");
            assert_eq!(target_of(&drag.dropped("app/a")).as_deref(), Some("../../outside"));
            assert_eq!(std::fs::read(drag.dropped("app/file")).expect("stays"), b"theirs");
        }
    }
}

/// A link takes only Finder's empty placeholder, ❌ never a file or a folder another item left.
#[tokio::test]
async fn a_dragged_link_takes_no_other_items_place() {
    for format in LinksFormat::ALL {
        let drag = Drag::of(format, &[LinkItem::Link("link", b"../outside")]);
        std::fs::write(drag.dropped("file"), "theirs").expect("write");
        std::fs::create_dir(drag.dropped("folder")).expect("a folder");
        assert!(drag.out("link", "file").await.is_err(), "{format:?}");
        assert!(drag.out("link", "folder").await.is_err(), "{format:?}");
        assert_eq!(std::fs::read(drag.dropped("file")).expect("stays"), b"theirs");
        assert!(drag.dropped("folder").symlink_metadata().expect("stays").is_dir());
        let left = cmdr_fs::dir_read::read_dir(drag.dropped("")).expect("reads").count();
        assert_eq!(left, 2, "{format:?} left scratch behind");
    }
}
