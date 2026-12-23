//! A new file against servers that would let it replace one (`new_file.rs`): the
//! fake ignores `If-None-Match`, as nginx and rclone do, and here also answers a
//! `PUT` without a length 500, as nginx does.

use std::ops::ControlFlow;

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::{DirectoryCreation, InMemoryVolume, StreamLength, Volume, VolumeError, WriteMode};

use super::WebdavVolume;
use super::fake_dav::FakeDav;
use super::fake_uploads::{LengthlessPuts, Listings};
use super::testing::at;

/// nginx 1.29.8's DAV module, as far as an upload can tell.
async fn like_nginx() -> (FakeDav, WebdavVolume) {
    let server = FakeDav::start().await;
    server.lengthless_puts(LengthlessPuts::Refuses("500 Internal Server Error"));
    let (volume, _) = server.connected().await;
    (server, volume)
}

fn in_tree(volume: &WebdavVolume, name: &str) -> AppPathBuf {
    at(volume, &format!("tree/{name}"))
}

async fn stream_new(volume: &WebdavVolume, path: &AppPathBuf, bytes: &[u8]) -> Result<u64, VolumeError> {
    let source = InMemoryVolume::new("source");
    source.create_file(app_path!("/a"), bytes).await.expect("a source");
    let stream = source.open_read_stream(app_path!("/a")).await.expect("its stream");
    volume
        .write_from_stream(
            path,
            WriteMode::CreateNew,
            StreamLength::Known(bytes.len() as u64),
            stream,
            &|_| ControlFlow::Continue(()),
        )
        .await
        .map(|written| written.bytes)
}

fn is_taken(result: &Result<(), VolumeError>) -> bool {
    matches!(result, Err(VolumeError::AlreadyExists(path)) if path.ends_with("/tree/notes.txt"))
}

fn is_unguarded<T>(result: &Result<T, VolumeError>) -> bool {
    matches!(result, Err(VolumeError::NoOverwriteGuard(path)) if path.ends_with("/tree/notes.txt"))
}

#[tokio::test]
async fn a_new_empty_file_lands_on_a_server_that_wants_a_length() {
    let (server, volume) = like_nginx().await;

    volume
        .create_file(&in_tree(&volume, "new.txt"), b"")
        .await
        .expect("it lands");

    assert_eq!(server.file("new.txt"), Some(Vec::new()));
    assert_eq!(server.nodes(), ["new.txt"], "and nothing beside it");
}

#[tokio::test]
async fn a_new_file_on_a_taken_name_is_refused_and_the_old_bytes_stay() {
    let (server, volume) = like_nginx().await;
    server.put_file("notes.txt", b"the user's notes");

    for content in [b"".as_slice(), b"new"] {
        let refused = volume.create_file(&in_tree(&volume, "notes.txt"), content).await;
        assert!(is_taken(&refused), "got {refused:?}");
    }

    assert_eq!(
        server.file("notes.txt").as_deref(),
        Some(b"the user's notes".as_slice())
    );
    assert_eq!(server.nodes(), ["notes.txt"], "no temp stays behind");
    assert_eq!(server.requests("PUT"), 0, "a taken name costs no upload");
}

#[tokio::test]
async fn a_new_file_on_a_folders_name_is_refused() {
    let (server, volume) = like_nginx().await;
    server.put_node("notes.txt", true);
    server.put_file("notes.txt/inside.txt", b"kept");

    let refused = volume.create_file(&in_tree(&volume, "notes.txt"), b"").await;

    assert!(is_taken(&refused), "got {refused:?}");
    assert_eq!(server.nodes(), ["notes.txt/", "notes.txt/inside.txt"]);
}

/// What `create_numbered_file` counts on: the refusal, then the next name.
#[tokio::test]
async fn two_pastes_give_two_files() {
    let (server, volume) = like_nginx().await;

    volume
        .create_file(&in_tree(&volume, "pasted.txt"), b"one")
        .await
        .expect("the first");
    let second = volume.create_file(&in_tree(&volume, "pasted.txt"), b"two").await;
    assert!(matches!(second, Err(VolumeError::AlreadyExists(_))), "got {second:?}");
    volume
        .create_file(&in_tree(&volume, "pasted (1).txt"), b"two")
        .await
        .expect("the second");

    assert_eq!(server.file("pasted.txt").as_deref(), Some(b"one".as_slice()));
    assert_eq!(server.file("pasted (1).txt").as_deref(), Some(b"two".as_slice()));
    assert_eq!(server.nodes().len(), 2);
}

/// Somebody saves the name between the check and the MOVE: the server's own
/// refusal is what keeps their file.
#[tokio::test]
async fn a_name_taken_after_the_check_is_never_replaced() {
    let (server, volume) = like_nginx().await;
    let path = in_tree(&volume, "notes.txt");

    server.before_a_move_onto("notes.txt", b"theirs");
    let created = volume.create_file(&path, b"ours").await;
    assert!(is_taken(&created), "got {created:?}");
    assert_eq!(server.file("notes.txt").as_deref(), Some(b"theirs".as_slice()));

    volume.delete(&path).await.expect("start over");
    server.before_a_move_onto("notes.txt", b"theirs");
    let streamed = stream_new(&volume, &path, b"ours").await.map(|_| ());
    assert!(is_taken(&streamed), "got {streamed:?}");
    assert_eq!(server.file("notes.txt").as_deref(), Some(b"theirs".as_slice()));
    assert_eq!(server.nodes(), ["notes.txt"], "no temp stays behind");
}

/// ❗ On a server that ignores `Overwrite: F` the same save would be lost, so
/// nothing is created there at all, by either way in.
#[tokio::test]
async fn a_server_that_ignores_overwrite_gets_no_new_file() {
    let (server, volume) = like_nginx().await;
    server.ignore_overwrite();
    let path = in_tree(&volume, "notes.txt");

    server.before_a_move_onto("notes.txt", b"theirs");
    let created = volume.create_file(&path, b"ours").await;
    assert!(is_unguarded(&created), "got {created:?}");
    let asked = server.requests("MOVE");
    let streamed = stream_new(&volume, &path, b"ours").await;
    assert!(is_unguarded(&streamed), "got {streamed:?}");

    assert_eq!(server.nodes(), Vec::<String>::new(), "nothing made, no temp left");
    assert_eq!(server.requests("MOVE"), asked, "it asked once, and never onto the name");
}

/// A server without `MOVE`: 501 from one that doesn't know it, 405 from nginx
/// with it left out of `dav_methods`. ❗ That 405 isn't "the name is taken", which
/// a paste would answer by trying the next number, forever.
#[tokio::test]
async fn a_server_without_move_gets_no_new_file() {
    for status in ["501 Not Implemented", "405 Method Not Allowed"] {
        let (server, volume) = like_nginx().await;
        server.refuse_moves_onto("", status);
        let path = in_tree(&volume, "notes.txt");

        let created = volume.create_file(&path, b"ours").await;
        assert!(is_unguarded(&created), "{status}: got {created:?}");
        let before = server.requests("PUT");
        let streamed = stream_new(&volume, &path, b"ours").await;
        assert!(is_unguarded(&streamed), "{status}: got {streamed:?}");

        assert_eq!(server.requests("PUT"), before, "{status}: refused before the upload");
        assert_eq!(server.nodes(), Vec::<String>::new(), "{status}");
    }
}

/// A refusal that isn't about `MOVE` at all is itself, and the next file asks again.
#[tokio::test]
async fn a_forbidden_move_is_no_permission_and_isnt_remembered() {
    let (server, volume) = like_nginx().await;
    server.refuse_moves_onto("", "403 Forbidden");
    let path = in_tree(&volume, "notes.txt");
    let refused = volume.create_file(&path, b"ours").await;
    assert!(
        matches!(refused, Err(VolumeError::PermissionDenied { .. })),
        "got {refused:?}"
    );
    assert_eq!(server.nodes(), Vec::<String>::new());

    server.refuse_moves_onto("nowhere", "403 Forbidden");
    volume.create_file(&path, b"ours").await.expect("allowed by now");
}

/// ❗ An account that may add files and neither move nor delete them, on a server
/// that isn't a Nextcloud: New file works there, never onto a taken name, and only
/// the first one leaves its two empty scratch files, which nobody here can remove.
#[tokio::test]
async fn an_account_that_may_only_add_gets_its_new_files() {
    let (server, volume) = like_nginx().await;
    server.lengthless_puts(LengthlessPuts::Stores);
    server.honor_if_none_match();
    server.only_add("403 Forbidden");
    server.put_file("notes.txt", b"the user's notes");

    volume
        .create_file(&in_tree(&volume, "a.txt"), b"a")
        .await
        .expect("the first");
    let after_the_first = server.nodes().len();
    let taken = volume.create_file(&in_tree(&volume, "notes.txt"), b"ours").await;
    assert!(is_taken(&taken), "got {taken:?}");
    volume
        .create_file(&in_tree(&volume, "b.txt"), b"")
        .await
        .expect("the second");

    assert_eq!(server.file("a.txt").as_deref(), Some(b"a".as_slice()));
    assert_eq!(
        server.file("notes.txt").as_deref(),
        Some(b"the user's notes".as_slice())
    );
    assert_eq!(after_the_first, 4, "a.txt, notes.txt, and the two scratch files");
    assert_eq!(server.nodes().len(), 5, "b.txt, and no more scratch files");
}

/// A server without `MOVE` that honors `If-None-Match: *` still takes a new file. A
/// streamed one it doesn't get: a partial there would sit at the person's name.
#[tokio::test]
async fn a_server_without_move_that_honors_if_none_match_gets_new_files() {
    let (server, volume) = like_nginx().await;
    server.lengthless_puts(LengthlessPuts::Stores);
    server.honor_if_none_match();
    server.refuse_moves_onto("", "501 Not Implemented");

    volume
        .create_file(&in_tree(&volume, "new.txt"), b"ours")
        .await
        .expect("one conditional PUT");
    let streamed = stream_new(&volume, &in_tree(&volume, "notes.txt"), b"ours").await;

    assert!(is_unguarded(&streamed), "got {streamed:?}");
    assert_eq!(server.nodes(), ["new.txt"], "no temp stays behind");
}

/// ❗ Rights taken away after the folder was asked: the answer isn't trusted past the
/// first refusal, so one temp stays, ❌ not one per try.
#[tokio::test]
async fn a_folder_whose_rights_change_is_asked_again() {
    let (server, volume) = like_nginx().await;
    server.honor_if_none_match();
    volume
        .create_file(&in_tree(&volume, "a.txt"), b"a")
        .await
        .expect("the folder answers");
    server.only_add("403 Forbidden");

    let refused = volume.create_file(&in_tree(&volume, "b.txt"), b"b").await;
    assert!(
        matches!(refused, Err(VolumeError::PermissionDenied { .. })),
        "got {refused:?}"
    );
    volume
        .create_file(&in_tree(&volume, "b.txt"), b"b")
        .await
        .expect("asked again, and added");
}

/// ❗ The same loss by a rename, a move, or a copy's landing: a server that ignores
/// `Overwrite: F` would replace the file, or the whole folder, at a taken name.
#[tokio::test]
async fn a_rename_onto_a_taken_name_is_refused_where_overwrite_is_ignored() {
    let (server, volume) = like_nginx().await;
    server.ignore_overwrite();
    server.put_file("ours.txt", b"ours");
    server.put_file("notes.txt", b"theirs");
    server.put_node("our folder", true);
    server.put_node("album", true);
    server.put_file("album/a.jpg", b"theirs");

    for (from, to) in [
        ("ours.txt", "notes.txt"),
        ("ours.txt", "album"),
        ("our folder", "album"),
    ] {
        let renamed = volume
            .rename(&in_tree(&volume, from), &in_tree(&volume, to), false)
            .await;
        assert!(
            matches!(renamed, Err(VolumeError::AlreadyExists(_))),
            "{from} onto {to}: got {renamed:?}"
        );
    }
    volume
        .rename(&in_tree(&volume, "ours.txt"), &in_tree(&volume, "free.txt"), false)
        .await
        .expect("a free name");

    assert_eq!(server.file("notes.txt").as_deref(), Some(b"theirs".as_slice()));
    assert_eq!(server.file("album/a.jpg").as_deref(), Some(b"theirs".as_slice()));
    assert_eq!(server.file("free.txt").as_deref(), Some(b"ours".as_slice()));
}

/// What that look costs: one request beside the source's own, and nothing where the
/// server's refusal is known.
#[tokio::test]
async fn a_rename_looks_first_only_where_the_server_hasnt_shown_its_refusal() {
    let (server, volume) = like_nginx().await;
    server.put_file("a.txt", b"a");
    let rename = async |from: &str, to: &str| {
        let before = server.methods().len();
        volume
            .rename(&in_tree(&volume, from), &in_tree(&volume, to), false)
            .await
            .expect("a free name");
        let sent = server.methods().split_off(before);
        // What follows the MOVE is the listing patch's.
        sent.into_iter().take_while(|method| method != "MOVE").count()
    };

    assert_eq!(rename("a.txt", "b.txt").await, 2, "the source, and the name");
    assert_eq!(
        rename("b.txt", "B.txt").await,
        1,
        "a name that may be the source itself is the server's to judge"
    );
    volume
        .create_file(&in_tree(&volume, "new.txt"), b"")
        .await
        .expect("which asks about `Overwrite`");
    assert_eq!(rename("B.txt", "c.txt").await, 1, "the source alone");
}

/// A name that can't be looked up isn't free.
#[tokio::test]
async fn a_name_the_server_wont_answer_for_is_left_alone() {
    let (server, volume) = like_nginx().await;
    server.put_file("notes.txt", b"the user's notes");
    server.listings(Listings::Refused("403 Forbidden"));

    let refused = volume.create_file(&in_tree(&volume, "notes.txt"), b"").await;

    assert!(
        matches!(refused, Err(VolumeError::PermissionDenied { .. })),
        "got {refused:?}"
    );
    assert_eq!(server.requests("PUT"), 0);
    assert_eq!(
        server.file("notes.txt").as_deref(),
        Some(b"the user's notes".as_slice())
    );
}

/// The question about `Overwrite` is asked once per folder and connection.
#[tokio::test]
async fn the_second_new_file_in_a_folder_costs_one_look_one_put_and_one_move() {
    let (server, volume) = like_nginx().await;
    volume
        .create_file(&in_tree(&volume, "a.txt"), b"a")
        .await
        .expect("the first");
    let before = server.methods().len();

    volume
        .create_file(&in_tree(&volume, "b.txt"), b"b")
        .await
        .expect("the second");

    // The last is the listing patch's own look.
    assert_eq!(
        server.methods().split_off(before),
        ["PROPFIND", "PUT", "MOVE", "PROPFIND"]
    );
    server.put_node("sub", true);
    let before = server.requests("MOVE");
    volume
        .create_file(&in_tree(&volume, "sub/c.txt"), b"c")
        .await
        .expect("another folder");
    assert_eq!(
        server.requests("MOVE") - before,
        2,
        "which may be another server behind the same address"
    );
}

/// rclone says "created" about a folder that was there all along. A copy would then
/// skip its conflict checks inside, and an undo could take the folder away.
#[tokio::test]
async fn a_folder_that_is_there_is_never_reported_as_new() {
    let (server, volume) = like_nginx().await;
    server.make_folders_twice();
    server.put_node("album", true);
    let album = in_tree(&volume, "album");

    let made = volume.create_directory(&album).await;
    assert!(matches!(made, Err(VolumeError::AlreadyExists(_))), "got {made:?}");
    let deep = volume.create_directory_all(&album).await.expect("it's there");
    assert_eq!(deep, DirectoryCreation::AlreadyExisted);
    let deeper = volume
        .create_directory_all(&in_tree(&volume, "album/a/b"))
        .await
        .expect("made");
    assert_eq!(deeper, DirectoryCreation::Created);
}

/// A Nextcloud keeps the one conditional `PUT`: a share may let this account add
/// files and neither move nor delete them.
#[tokio::test]
async fn a_nextcloud_takes_a_new_file_in_one_conditional_put() {
    let server = FakeDav::start().await;
    let volume = server.connected_as_nextcloud().await;
    let path = at(&volume, "notes.txt");
    let before = server.methods().len();

    volume.create_file(&path, b"first").await.expect("it lands");
    let again = volume.create_file(&path, b"second").await;

    assert!(matches!(again, Err(VolumeError::AlreadyExists(_))), "got {again:?}");
    assert_eq!(server.methods().split_off(before), ["PUT", "PROPFIND", "PUT"]);
    assert_eq!(
        server.stored("/remote.php/dav/files/test_user_1/notes.txt").as_deref(),
        Some(b"first".as_slice())
    );
}
