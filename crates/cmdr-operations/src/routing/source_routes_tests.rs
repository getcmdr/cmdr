//! Which source is the odd one out, over routes a fake registry holds. The gate in front, over the
//! app's real routes: `operations_host/source_routes_tests.rs` there.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPathBuf, PathFlavor};
use cmdr_fs::volume::{InMemoryVolume, RoutedKind};

use crate::testing::TestOperations;

#[tokio::test]
async fn the_first_source_on_another_volume_is_found_wherever_it_stands() {
    let engine = TestOperations::new();
    engine.register_local_root();
    let at = |text: &str| AppPathBuf::parse(text, PathFlavor::Posix).expect("a test path");
    for zip in ["/d/a.zip", "/d/b.zip"] {
        let volume = Arc::new(InMemoryVolume::new("Zip").with_root(zip));
        engine.volumes().route(&at(zip), RoutedKind::Archive, volume);
    }
    let cases: [(&[&str], Option<&str>); 8] = [
        (&[], None),
        // The zip file itself is the drive's.
        (&["/d/x", "/d/a.zip", "/e/x"], None),
        (&["/d/a.zip/x", "/d/a.zip/in/y"], None),
        (&["/d/x", "/d/y", "/d/a.zip/x", "/d/z"], Some("/d/a.zip/x")),
        (&["/d/x", "/d/y", "/d/a.zip/x"], Some("/d/a.zip/x")),
        (&["/d/a.zip/x", "/d/a.zip/y", "/d/x"], Some("/d/x")),
        (&["/d/a.zip/x", "/d/b.zip/x"], Some("/d/b.zip/x")),
        (&["/d/a.zip/x", "/d/a.zipper/x"], Some("/d/a.zipper/x")),
    ];
    for (texts, odd_one) in cases {
        let paths: Vec<_> = texts.iter().map(|text| at(text)).collect();
        let found = engine.source_on_another_volume("root", &paths).await;
        assert_eq!(found, odd_one.map(at), "{texts:?}");
    }
}
