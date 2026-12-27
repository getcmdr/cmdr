//! What the remote zip-edit suites (`remote_tests.rs`, `remote_reap_tests.rs`) build and read
//! back: a zip on a remote-parent stand-in, one added entry, and a running state.

use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::super::super::state::WriteOperationState;
use super::super::super::testing::TestOperations;
use cmdr_archive::mutator::{AddEntry, AddSource, MutationHooks};
use cmdr_fs::volume::{InMemoryVolume, Volume};

/// A no-op `MutationHooks`: the mutator never pauses/cancels in these tests, so
/// every trait method keeps its default.
pub(super) struct NoHooks;
impl MutationHooks for NoHooks {}

/// Builds a real zip from `(name, contents)` pairs via the `zip` crate.
pub(super) fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default();
        for (name, contents) in entries {
            writer.start_file(*name, options).expect("start file");
            writer.write_all(contents).expect("write entry");
        }
        writer.finish().expect("finish zip");
    }
    cursor.into_inner()
}

/// Streams the remote `.zip` back out of the parent and parses it into a
/// `name -> contents` map. Panics if the archive can't be opened (a corrupt swap
/// fails loudly here).
pub(super) async fn read_remote_zip(parent: &dyn Volume, path: &Path) -> HashMap<String, Vec<u8>> {
    let mut stream = parent
        .open_read_stream(&crate::testing::app_path_of(path))
        .await
        .expect("open remote archive");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend_from_slice(&chunk.expect("read chunk"));
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("remote archive parses");
    let mut out = HashMap::new();
    for i in 0..archive.len() {
        use std::io::Read;
        let mut entry = archive.by_index(i).expect("entry");
        let name = entry.name().expect("a decodable name").into_owned();
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf).expect("entry bytes");
        out.insert(name, buf);
    }
    out
}

/// Names of every entry in the archive's parent directory (to assert no leftover
/// `.cmdr-tmp-*` temp remains after a swap).
pub(super) async fn sibling_names(parent: &dyn Volume, archive_path: &Path) -> Vec<String> {
    let dir = archive_path.parent().expect("archive has a parent dir");
    parent
        .list_directory(&crate::testing::app_path_of(dir), None)
        .await
        .expect("list parent dir")
        .into_iter()
        .map(|e| e.name.wire().into_owned())
        .collect()
}

pub(super) fn add_entry(inner: &str, bytes: &[u8]) -> AddEntry {
    AddEntry {
        inner_path: inner.to_string(),
        source: AddSource::Bytes(bytes.to_vec()),
    }
}

/// Seeds a NON-local `InMemoryVolume` (the remote-parent stand-in) holding
/// `archive_path` with `zip_bytes`. Its containing dir is created so listing it
/// works.
pub(super) async fn remote_parent_with_zip(archive_path: &Path, zip_bytes: &[u8]) -> Arc<InMemoryVolume> {
    let parent = InMemoryVolume::new("Remote");
    if let Some(dir) = archive_path.parent() {
        parent
            .create_directory(&crate::testing::app_path_of(dir))
            .await
            .expect("seed parent dir");
    }
    parent
        .create_file(&crate::testing::app_path_of(archive_path), zip_bytes)
        .await
        .expect("seed remote zip");
    Arc::new(parent)
}

/// A running state on an engine of its own.
pub(super) fn running_state() -> Arc<WriteOperationState> {
    Arc::new(TestOperations::new().new_operation_state(Duration::from_millis(50)))
}
