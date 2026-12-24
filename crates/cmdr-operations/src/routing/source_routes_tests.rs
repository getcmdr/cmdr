//! The batch check against its plain reading, over generated path lists and route tables. The
//! app's own routes: `operations_host/source_routes_tests.rs` there.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor};
use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume};
use proptest::prelude::*;

use super::reference::{gate_answers, source_on_another_volume_by_name};
use crate::host::OperationVolumes;
use crate::testing::TestOperations;

const FOLDERS: [&str; 8] = [
    "/",
    "/d",
    "/d/a",
    "/d/a/b",
    "/D/a",
    "/\u{e9}",
    "/e\u{301}",
    "sftp://nas/d",
];
const NAMES: [&str; 6] = ["a", "b", "A", "\u{e9}", "e\u{301}", "c.txt"];

/// A path as a pane's row spells it, canonical or not.
fn row(text: &str) -> AppPathBuf {
    AppPath::from_listed_row(text)
        .unwrap_or_else(|why| panic!("{text:?} is no row: {why}"))
        .into_owned()
}

fn place() -> impl Strategy<Value = String> {
    let folder = prop::sample::select(FOLDERS.to_vec());
    let name = prop::sample::select(NAMES.to_vec());
    (folder, name).prop_map(|(folder, name)| format!("{}/{name}", folder.trim_end_matches('/')))
}

/// A place, now and then in a spelling no canonical path has.
fn path() -> impl Strategy<Value = String> {
    (
        place(),
        prop::sample::select(vec!["", "", "", "/", "//x", "/x", "/./x"]),
    )
        .prop_map(|(place, tail)| place + tail)
}

proptest! {
    #[test]
    fn the_batch_check_answers_as_the_plain_reading(
        paths in prop::collection::vec(path(), 0..12),
        routes in prop::collection::vec(place(), 0..4),
        undecided in prop::collection::vec(place(), 0..2),
    ) {
        let engine = TestOperations::new();
        engine.register_local_root();
        let at = |text: &str| AppPathBuf::parse(text, PathFlavor::Posix).expect("a route's place");
        for under in &routes {
            let volume: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Route").with_root(under));
            engine.volumes().route(&at(under), RoutedKind::Archive, volume);
        }
        for under in &undecided {
            engine.volumes().undecided_route(&at(under), RoutedKind::Restic);
        }
        let paths: Vec<_> = paths.iter().map(|path| row(path)).collect();
        let volumes: &dyn OperationVolumes = &**engine.volumes();

        let each: Vec<_> = paths.iter().map(|path| volumes.routes_over_its_parent(path)).collect();
        prop_assert_eq!(gate_answers(volumes, &paths), each);

        let runtime = tokio::runtime::Builder::new_current_thread().build().expect("a runtime");
        let (now, plain) = runtime.block_on(async {
            (
                engine.source_on_another_volume("root", &paths).await,
                source_on_another_volume_by_name(volumes, "root", &paths).await,
            )
        });
        prop_assert_eq!(now.map(|path| path.wire().into_owned()), plain.map(|path| path.wire().into_owned()));
    }
}
