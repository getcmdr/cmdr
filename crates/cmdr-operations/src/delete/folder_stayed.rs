//! How a delete ends over a folder that wouldn't go for a reason nobody has heard yet: with
//! `WriteOperationError::FolderStayed`, once every other folder had its turn. `DETAILS.md` § "A
//! folder that stays".

use cmdr_fs::app_path::AppPath;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::{Volume, VolumeError};

use super::super::types::WriteOperationError;

/// `cause`, what refused the folder at `path`, as the delete reports it. A drive or a server that
/// left is its own message: the folder isn't what's in the way then.
pub(super) fn folder_stayed(path: String, holds_items: bool, cause: WriteOperationError) -> WriteOperationError {
    if matches!(
        cause,
        WriteOperationError::DeviceDisconnected { .. }
            | WriteOperationError::ConnectionInterrupted { .. }
            | WriteOperationError::ServerConnectionLost { .. }
    ) {
        return cause;
    }
    WriteOperationError::FolderStayed {
        path,
        holds_items,
        cause: Box::new(cause),
    }
}

/// Whether the OS refused to remove a local folder because it isn't empty.
pub(super) fn is_not_empty(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{AlreadyExists, DirectoryNotEmpty};
    // POSIX lets `rmdir` answer either.
    matches!(error.kind(), DirectoryNotEmpty | AlreadyExists)
}

/// Whether `folder`, which `volume` refused to remove with `refusal`, still holds something: by the
/// refusal's own class, else by a listing. ❌ Never by the refusal's words.
pub(super) async fn still_holds_items(volume: &dyn Volume, folder: &AppPath, refusal: &VolumeError) -> bool {
    match refusal {
        // Its own message says what's in there.
        VolumeError::HoldsUnlistedItems(_) => false,
        _ if refusal.os_class() == Some(OsErrorClass::NotEmpty) => true,
        _ => (volume.list_directory(folder, None).await).is_ok_and(|entries| !entries.is_empty()),
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use cmdr_fs::app_path;
    use cmdr_fs::ignore_poison::IgnorePoison;
    use cmdr_fs::testing::TestDir;
    use cmdr_fs::volume::InMemoryVolume;

    use super::*;
    use crate::delete::delete_volume_files_with_progress_inner;
    use crate::event_sinks::CollectorEventSink;
    use crate::testing::{TestOperations, app_path_of};
    use crate::transfer::volume::{FaultyOp, FaultyVolume};
    use crate::types::WriteOperationConfig;

    #[test]
    fn a_folder_with_something_in_it_is_told_from_one_that_is_gone() {
        let dir = TestDir::new("folder-stayed");
        std::fs::write(dir.join("a"), b"x").expect("a file");
        let refused = std::fs::remove_dir(&*dir).expect_err("it holds a file");
        assert!(is_not_empty(&refused), "{refused:?}");
        let gone = std::fs::remove_dir(dir.join("gone")).expect_err("nothing there");
        assert!(!is_not_empty(&gone));
    }

    /// A volume delete goes on past a folder that won't go, then ends with it and why.
    #[tokio::test]
    async fn a_volume_delete_names_the_folder_that_stayed_after_the_rest_went() {
        let inner = Arc::new(InMemoryVolume::new("testshare"));
        for folder in ["/letters", "/letters/kept", "/letters/other"] {
            let folder = app_path_of(folder.as_ref());
            inner.create_directory(&folder).await.expect("a folder");
        }
        let refused = VolumeError::PermissionDenied {
            path: "/letters/kept".into(),
            raw_os_error: None,
        };
        let volume = FaultyVolume::wrapping(Arc::clone(&inner))
            .failing_call_at(FaultyOp::Delete, "/letters/kept", 1, refused)
            .arc();
        let engine = TestOperations::new();
        engine
            .volumes()
            .register("testshare", Arc::clone(&volume) as Arc<dyn Volume>);
        let events = CollectorEventSink::new();
        let state = Arc::new(engine.new_operation_state(Duration::from_millis(50)));
        let ended = delete_volume_files_with_progress_inner(
            Arc::clone(&volume) as Arc<dyn Volume>,
            "testshare",
            &events,
            "folder-stayed",
            &state,
            &[app_path_of("/letters".as_ref())],
            &WriteOperationConfig::default(),
        )
        .await;

        assert!(volume.fault_fired(FaultyOp::Delete));
        let Err(WriteOperationError::FolderStayed {
            path,
            holds_items,
            cause,
        }) = &ended
        else {
            panic!("it names the folder: {ended:?}");
        };
        assert_eq!((path.as_str(), *holds_items), ("/letters/kept", false));
        assert!(
            matches!(**cause, WriteOperationError::PermissionDenied { .. }),
            "{cause:?}"
        );
        assert!(events.complete.lock_ignore_poison().is_empty(), "never done over it");
        assert!(!inner.exists(app_path!("/letters/other")).await, "the rest went");
    }
}
