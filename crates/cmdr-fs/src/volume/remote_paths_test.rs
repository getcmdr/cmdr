//! The two spellings of a remote volume's tree, and the refusals that keep the
//! app from addressing a real, wrong file on someone's server.

use super::*;
use crate::testing::test_volume_id;

const PREFIX: &str = "sftp://test_user_1@testnas.local:22";

fn rooted_at(remote_root: &str) -> RemoteRoot {
    // allowed-native-text: a server-side root in the server's own POSIX spelling, which `RemoteRoot::new` takes as a `Path`
    RemoteRoot::new(PREFIX.to_string(), Path::new(remote_root))
}

/// ❗ One spelling of a server-side directory, shared with `RemoteRoot::new`, so
/// a path compared against a root is normalized the way the root itself was.
#[test]
fn a_remote_path_normalizes_to_one_absolute_spelling() {
    assert_eq!(normalize_remote_path(Path::new("/srv/data/")), Path::new("/srv/data"));
    assert_eq!(normalize_remote_path(Path::new("srv/data")), Path::new("/srv/data"));
    assert_eq!(
        normalize_remote_path(Path::new("/srv/./data/x/..")),
        Path::new("/srv/data")
    );
    assert_eq!(normalize_remote_path(Path::new("")), Path::new("/"));
    assert_eq!(normalize_remote_path(Path::new(".")), Path::new("/"));
    assert_eq!(normalize_remote_path(Path::new("/..")), Path::new("/"));
}

#[test]
fn the_app_root_is_the_prefix_plus_the_remote_root() {
    let root = rooted_at("/srv/data");
    assert_eq!(root.app_root().wire(), "sftp://test_user_1@testnas.local:22/srv/data");
    assert_eq!(root.remote_root(), Path::new("/srv/data"));
}

/// A volume rooted at the server's own root still carries the prefix, and its
/// app root ends in the slash that makes it a path rather than an authority.
#[test]
fn a_volume_at_the_server_root_still_carries_the_prefix() {
    let root = rooted_at("/");
    assert_eq!(root.app_root().wire(), "sftp://test_user_1@testnas.local:22/");
    assert_eq!(root.remote_root(), Path::new("/"));
}

#[test]
fn the_three_spellings_of_the_root_all_mean_the_root() {
    let root = rooted_at("/srv/data");
    assert_eq!(root.to_remote_path(Path::new("")).as_deref(), Some("/srv/data"));
    assert_eq!(root.to_remote_path(Path::new(".")).as_deref(), Some("/srv/data"));
    assert_eq!(root.to_remote_path(Path::new("/")).as_deref(), Some("/srv/data"));
}

/// The two spellings the app actually uses land on one server path, and the
/// prefixed one is what comes back out.
#[test]
fn a_prefixed_and_a_relative_path_land_on_the_same_server_path() {
    let root = rooted_at("/srv/data");
    let from_prefix = root
        .to_remote_path(Path::new("sftp://test_user_1@testnas.local:22/srv/data/photos"))
        .expect("a path under this volume's own prefix is on this volume");
    let from_relative = root
        .to_remote_path(Path::new("photos"))
        .expect("a relative path hangs off the root");
    assert_eq!(from_prefix, "/srv/data/photos");
    assert_eq!(from_relative, from_prefix);
    assert_eq!(
        root.to_app_path(&from_prefix).as_deref(),
        Some(Path::new("sftp://test_user_1@testnas.local:22/srv/data/photos")),
        "`to_app_path` is the exact inverse, so a round trip is the identity"
    );
}

/// ❗ **A server answer outside the root has no app path.** A misbehaving server
/// (a WebDAV `href` above the collection, a `..` for a name) would otherwise
/// mint a path off this volume, which the way back then refuses. Containment is
/// checked both ways, the same way: by whole components, after `..`.
#[test]
fn a_server_path_outside_the_root_has_no_app_path() {
    let root = rooted_at("/srv/data");
    assert_eq!(
        root.to_app_path("/srv/data/photos/trip.jpg").as_deref(),
        Some(Path::new(
            "sftp://test_user_1@testnas.local:22/srv/data/photos/trip.jpg"
        ))
    );
    assert_eq!(root.to_app_path("/srv"), None, "an href above the collection");
    assert_eq!(root.to_app_path("/etc/passwd"), None, "somewhere else entirely");
    assert_eq!(
        root.to_app_path("/srv/data/.."),
        None,
        "`..` is resolved before the check"
    );
    assert_eq!(
        root.to_app_path("/srv/data-1/photos"),
        None,
        "a sibling sharing the root's string prefix"
    );
}

/// ❗ **A bare server-absolute path is refused, not anchored.**
///
/// Five app sites run a path through `cmdr_fs::volume::root_anchored` before the
/// volume sees it, and that helper JOINS anything not under the root onto it:
/// `/srv/data/x` would become `sftp://…/srv/data/srv/data/x`, strip back to a
/// real server path, and never refuse. With the prefix in place the app never
/// spells a remote path bare, so leniency here buys nothing but that hole.
#[test]
fn a_bare_server_absolute_path_is_refused() {
    let root = rooted_at("/srv/data");
    assert_eq!(root.to_remote_path(Path::new("/srv/data/photos")), None);
    assert_eq!(root.to_remote_path(Path::new("/etc/passwd")), None);
}

#[test]
fn a_prefixed_path_outside_the_root_is_refused() {
    let root = rooted_at("/srv/data");
    assert_eq!(
        root.to_remote_path(Path::new("sftp://test_user_1@testnas.local:22/etc/passwd")),
        None
    );
    assert_eq!(
        root.to_remote_path(Path::new("sftp://test_user_1@testnas.local:22/srv")),
        None
    );
}

/// Another server's path, or another account's on the same server, is not this
/// volume's however similar it looks.
#[test]
fn another_servers_prefix_is_not_this_volume() {
    let root = rooted_at("/srv/data");
    assert_eq!(
        root.to_remote_path(Path::new("sftp://test_user_1@other.local:22/srv/data/photos")),
        None
    );
    assert_eq!(
        root.to_remote_path(Path::new("sftp://test_user_2@testnas.local:22/srv/data/photos")),
        None
    );
    assert_eq!(
        root.to_remote_path(Path::new("webdav://test_user_1@testnas.local:22/srv/data/photos")),
        None
    );
}

/// The trap a raw string prefix compare falls into: a sibling whose name merely
/// starts with the root's. Stripping `/srv/data` off `/srv/data-1/photos` asks
/// the server for `-1/photos`, which is a legal name.
#[test]
fn the_root_is_matched_by_whole_components() {
    let root = rooted_at("/srv/data");
    assert_eq!(
        root.to_remote_path(Path::new("sftp://test_user_1@testnas.local:22/srv/data-1/photos")),
        None
    );
    assert_eq!(
        root.to_remote_path(Path::new("sftp://test_user_1@testnas.local:22/srv/dataX")),
        None
    );
}

/// The prefix itself is matched by whole components too, so a server whose name
/// merely starts with ours can't borrow our volume.
#[test]
fn the_prefix_is_matched_by_whole_components() {
    let root = rooted_at("/srv/data");
    assert_eq!(
        root.to_remote_path(Path::new("sftp://test_user_1@testnas.local:2222/srv/data/photos")),
        None
    );
}

/// `..` is resolved lexically BEFORE the containment check, because the server
/// would resolve `photos/../../etc` happily and the question is what the caller
/// addressed.
#[test]
fn a_relative_path_cannot_climb_out_of_the_root() {
    let root = rooted_at("/srv/data");
    assert_eq!(root.to_remote_path(Path::new("../secrets")), None);
    assert_eq!(root.to_remote_path(Path::new("photos/../../secrets")), None);
    assert_eq!(
        root.to_remote_path(Path::new("sftp://test_user_1@testnas.local:22/srv/data/../secrets")),
        None
    );
}

/// A volume at the server root reaches everything under it, still through the
/// prefix.
#[test]
fn a_volume_at_the_server_root_reaches_everything_through_the_prefix() {
    let root = rooted_at("/");
    assert_eq!(
        root.to_remote_path(Path::new("sftp://test_user_1@testnas.local:22/etc/passwd"))
            .as_deref(),
        Some("/etc/passwd")
    );
    assert_eq!(
        root.to_remote_path(Path::new("etc/passwd")).as_deref(),
        Some("/etc/passwd")
    );
    assert_eq!(root.to_remote_path(Path::new("/")).as_deref(), Some("/"));
    assert_eq!(
        root.to_app_path("/").as_deref(),
        Some(Path::new("sftp://test_user_1@testnas.local:22/")),
        "the root round-trips to the app root"
    );
}

/// `root_anchored` is what five app sites run a path through before the volume
/// sees it, and this is the shape that has to survive it: a path the pane
/// already holds passes through untouched, and a relative one lands under the
/// root.
#[test]
fn a_path_anchored_by_the_app_still_lands_where_the_pane_says() {
    let root = rooted_at("/srv/data");
    // allowed-native-text: pins the std::path helper on this very text
    let app_root = PathBuf::from(&*root.app_root().wire());
    let anchored = crate::volume::root_anchored(&app_root, Path::new("photos/trip.jpg"));
    assert_eq!(
        anchored,
        Path::new("sftp://test_user_1@testnas.local:22/srv/data/photos/trip.jpg")
    );
    assert_eq!(
        root.to_remote_path(&anchored).as_deref(),
        Some("/srv/data/photos/trip.jpg")
    );

    let already_full = Path::new("sftp://test_user_1@testnas.local:22/srv/data/photos/trip.jpg");
    assert_eq!(
        crate::volume::root_anchored(&app_root, already_full),
        already_full,
        "a path the pane already holds is anchored to itself, never doubled"
    );
}

// ── The app-path schemes ─────────────────────────────────────────────

#[test]
fn an_adb_prefix_keeps_the_serial_exactly_as_the_server_names_it() {
    // The ADB server keys on the exact serial, so a folded prefix would dial a
    // device nobody listed. The id folds its slug; the prefix never does.
    assert_eq!(adb_app_root("TESTSERIAL0001"), "adb://TESTSERIAL0001");
    assert_eq!(adb_app_root("192.168.1.5:5555"), "adb://192.168.1.5:5555");
    assert_ne!(adb_app_root("R58M1"), adb_app_root("r58m1"));
}

#[test]
fn a_phone_path_names_its_serial_exactly_as_the_prefix_spelled_it() {
    // The index routes a pane's `adb://…` path to its phone by this serial, so
    // it must read back exactly what `adb_app_root` wrote, port and case included.
    assert_eq!(adb_serial_of_path(&adb_app_root("ZY22ABC")), Some("ZY22ABC"));
    assert_eq!(adb_serial_of_path("adb://ZY22ABC/sdcard/DCIM"), Some("ZY22ABC"));
    assert_eq!(
        adb_serial_of_path("adb://192.168.1.5:5555/sdcard"),
        Some("192.168.1.5:5555")
    );
    assert_eq!(adb_serial_of_path("adb://"), None);
    assert_eq!(adb_serial_of_path("adb:///sdcard"), None);
    assert_eq!(adb_serial_of_path("mtp://dev/1"), None);
    // A bare device path is the Mac's boot disk in the app's vocabulary.
    assert_eq!(adb_serial_of_path("/sdcard/DCIM"), None);
}

#[test]
fn an_s3_app_root_names_the_account_and_folds_the_host() {
    assert_eq!(
        s3_app_root("S3.eu-west-1.amazonaws.com", 443, "AKIAEXAMPLE"),
        "s3://AKIAEXAMPLE@s3.eu-west-1.amazonaws.com:443"
    );
}

#[test]
fn an_s3_path_names_the_place_of_its_bucket() {
    // ❗ The bucket is the place, so a path inside one names that bucket's id;
    // a path at the account's root names the account place.
    let in_bucket = server_of_path("s3://AKIAEXAMPLE@127.0.0.1:14480/cmdr-test/a/b.txt").expect("an S3 path");
    assert_eq!(in_bucket.kind, super::super::BackendKind::S3);
    assert_eq!(
        in_bucket.volume_id,
        test_volume_id(super::super::s3_volume_id("127.0.0.1", 14480, "AKIAEXAMPLE", Some("cmdr-test")).as_str())
    );
    for root in ["s3://AKIAEXAMPLE@127.0.0.1:14480", "s3://AKIAEXAMPLE@127.0.0.1:14480/"] {
        let account = server_of_path(root).expect("an S3 account path");
        assert_eq!(
            account.volume_id,
            test_volume_id(super::super::s3_volume_id("127.0.0.1", 14480, "AKIAEXAMPLE", None).as_str()),
            "{root}"
        );
    }
}

#[test]
fn an_nfs_app_root_carries_the_export_as_one_segment() {
    // ❗ No account in the authority (the uid is a setting, not identity), and the
    // export rides as ONE segment, so `server_of_path` can tell where it ends.
    assert_eq!(
        nfs_app_root("TESTNAS.local", 2049, "/Public"),
        "nfs://testnas.local:2049/Public"
    );
    assert_eq!(
        nfs_app_root("testnas.local", 2049, "/volume1/data/"),
        "nfs://testnas.local:2049/volume1%2Fdata"
    );
    assert_eq!(nfs_app_root("testnas.local", 2049, "/"), "nfs://testnas.local:2049/%2F");
    assert_eq!(
        nfs_app_root("testnas.local", 2049, "/100%/x"),
        "nfs://testnas.local:2049/100%25%2Fx"
    );
}

#[test]
fn an_nfs_path_names_the_place_of_its_export() {
    for (export, path) in [
        ("/Public", "nfs://testnas.local:2049/Public/photos/a.jpg"),
        ("/Public", "nfs://testnas.local:2049/Public"),
        ("/volume1/data", "nfs://testnas.local:2049/volume1%2Fdata/photos"),
        ("/", "nfs://testnas.local:2049/%2F/etc"),
        ("/100%/x", "nfs://testnas.local:2049/100%25%2Fx"),
    ] {
        let server = server_of_path(path).expect("an NFS path");
        assert_eq!(server.kind, super::super::BackendKind::Nfs, "{path}");
        assert_eq!(
            server.volume_id,
            test_volume_id(nfs_volume_id("testnas.local", 2049, export).as_str()),
            "{path}"
        );
    }
}

#[test]
fn an_nfs_path_without_an_export_or_a_port_names_nothing() {
    for path in [
        "nfs://testnas.local:2049",
        "nfs://testnas.local:2049/",
        "nfs://testnas.local/Public",
        "nfs://:2049/Public",
        // A broken escape is no spelling `nfs_app_root` mints.
        "nfs://testnas.local:2049/a%2",
        "nfs://testnas.local:2049/a%zz",
    ] {
        assert_eq!(server_of_path(path), None, "{path}");
    }
}

#[test]
fn an_nfs_app_root_and_its_volume_id_agree_through_server_of_path() {
    // Invariant 11: the path a volume mints and the id it registers under come
    // from one tuple, so routing a path finds the volume that minted it.
    for export in ["/Public", "/volume1/data", "/", "/Caf\u{e9} & co"] {
        let root = nfs_app_root("Testnas.Local", 15481, export);
        let server = server_of_path(&format!("{root}/sub/file")).expect("an NFS path");
        assert_eq!(
            server.volume_id,
            test_volume_id(nfs_volume_id("testnas.local", 15481, export).as_str()),
            "{export}"
        );
    }
}

#[test]
fn a_shown_s3_path_names_the_host_and_bucket_but_never_the_key_id() {
    // #706: the key id identifies the account, and a person reads (or a log keeps) the place
    // by its host and bucket.
    let root = s3_app_root("s3.eu-west-1.amazonaws.com", 443, "AKIAEXAMPLEKEY");
    assert_eq!(
        without_s3_key_ids(&format!("{root}/photos/2025/a.jpg")),
        "s3://s3.eu-west-1.amazonaws.com:443/photos/2025/a.jpg"
    );
    assert_eq!(without_s3_key_ids(&root), "s3://s3.eu-west-1.amazonaws.com:443");
}

#[test]
fn every_s3_path_in_a_line_loses_its_key_id_and_nothing_else_changes() {
    // Marked log spans, quotes, and another scheme's account all stay as they are.
    let line = "copy \u{FDD2}s3://GK00c0de@127.0.0.1:14480/b/x\u{FDEF} -> \"s3://AKIA2@h:443/c/\" (sftp://test_user_1@nas:22/x)";
    assert_eq!(
        without_s3_key_ids(line),
        "copy \u{FDD2}s3://127.0.0.1:14480/b/x\u{FDEF} -> \"s3://h:443/c/\" (sftp://test_user_1@nas:22/x)"
    );
}

#[test]
fn text_without_an_s3_account_comes_back_untouched() {
    for text in [
        "/Users/test_user_1/file.txt",
        // The AWS CLI's spelling carries no account.
        "s3://bucket/key@2x.png",
        "mail test_user_1@example.com about s3://bucket",
        "xs3://key@host:1/b",
    ] {
        assert!(
            matches!(without_s3_key_ids(text), Cow::Borrowed(t) if t == text),
            "{text}"
        );
    }
}

/// Both halves of an app's refusal copy (a pane and a transfer) ask this, so they
/// can't disagree about who said no. Purely the scheme: a local path, even one that
/// spells a scheme inside it, has no refuser.
#[test]
fn a_refusal_names_the_backend_the_path_is_on() {
    for (path, refuser) in [
        ("adb://R58M123/data", RemoteRefuser::Phone),
        ("adb://R58M123", RemoteRefuser::Phone),
        ("mtp://pixel/65537/DCIM", RemoteRefuser::Phone),
        ("sftp://test_user_1@testnas.local:22/etc", RemoteRefuser::Server),
        ("webdav://test_user_1@testnas.local:443/a", RemoteRefuser::Server),
        ("nfs://testnas.local:2049/%2Fexport/a", RemoteRefuser::Server),
        ("s3://AKIATEST@s3.example.com:443/photos/a", RemoteRefuser::ObjectStore),
    ] {
        assert_eq!(refuser_of_path(path), Some(refuser), "{path}");
    }
    for path in [
        "/Users/me/a",
        "/Volumes/testshare/adb://x",
        "smb://nas/share",
        "adb://",
        "mtp://",
    ] {
        assert_eq!(refuser_of_path(path), None, "{path}");
    }
}

// ── The typed twins ─────────────────────────────────────────────────

fn app(text: &str) -> &AppPath {
    AppPath::from_normalized(text).unwrap_or_else(|why| panic!("{text:?}: {why}"))
}

/// The typed root is the `std::path` root's place, canonical: a server-rooted volume ends in
/// the scheme root's `/`, and an NFS export's trailing `/` goes.
#[test]
fn the_typed_root_names_the_same_place_as_the_std_path_one() {
    assert_eq!(
        rooted_at("/srv/data").app().map(AppPath::as_str),
        Ok("sftp://test_user_1@testnas.local:22/srv/data")
    );
    assert_eq!(
        rooted_at("/").app().map(AppPath::as_str),
        Ok("sftp://test_user_1@testnas.local:22/")
    );
    let export = RemoteRoot::new(nfs_app_root("testnas.local", 2049, "/Public"), Path::new("/"));
    assert_eq!(export.app().map(AppPath::as_str), Ok("nfs://testnas.local:2049/Public"));
    let phone = RemoteRoot::new(adb_app_root("192.168.1.5:5555"), Path::new("/sdcard"));
    assert_eq!(phone.app().map(AppPath::as_str), Ok("adb://192.168.1.5:5555/sdcard"));
}

/// `to_remote` answers what `to_remote_path` answers for the same text, every refusal
/// included: one set of rules, two input types.
#[test]
fn the_typed_translation_agrees_with_the_path_one() {
    let root = rooted_at("/srv/data");
    for text in [
        "sftp://test_user_1@testnas.local:22/srv/data",
        "sftp://test_user_1@testnas.local:22/srv/data/photos",
        "sftp://test_user_1@testnas.local:22/srv",
        "sftp://test_user_1@testnas.local:22/srv/data-1/photos",
        "sftp://test_user_1@testnas.local:2222/srv/data/photos",
        "sftp://test_user_2@testnas.local:22/srv/data/photos",
        "webdav://test_user_1@testnas.local:22/srv/data/photos",
        "/srv/data/photos",
        "/",
    ] {
        assert_eq!(
            root.to_remote(app(text)),
            root.to_remote_path(Path::new(text)),
            "{text}"
        );
    }
    assert_eq!(
        root.to_app("/srv/data/photos").map(AppPathBuf::into_string),
        Ok("sftp://test_user_1@testnas.local:22/srv/data/photos".to_string())
    );
    assert_eq!(
        root.to_app("/srv/data/photos/../..").map(AppPathBuf::into_string),
        Err(RemoteAppRefusal::OffRoot)
    );
}

/// ❗ A server path is POSIX on every host: `\` and `:` are name characters, a drive-shaped
/// name is a name, and only `/` separates, so a Windows host never reads `a\b` as a
/// subfolder or `C:` as a drive. Pure, so it runs on every OS.
#[test]
fn only_a_slash_separates_a_server_path_on_every_host() {
    let root = rooted_at("/srv/data");
    let prefixed = |tail: &str| format!("{PREFIX}/srv/data/{tail}");
    for (tail, remote) in [
        ("a\\b", "/srv/data/a\\b"),
        ("C:", "/srv/data/C:"),
        ("C:\\x", "/srv/data/C:\\x"),
        ("a:b.txt", "/srv/data/a:b.txt"),
        ("..\\..\\etc", "/srv/data/..\\..\\etc"),
        ("CON", "/srv/data/CON"),
        ("trailing.", "/srv/data/trailing."),
        ("trailing ", "/srv/data/trailing "),
        ("Ünï", "/srv/data/Ünï"),
    ] {
        assert_eq!(
            root.to_remote(app(&prefixed(tail))).as_deref(),
            Some(remote),
            "{tail:?}"
        );
        assert_eq!(
            root.to_remote_path(Path::new(&prefixed(tail))).as_deref(),
            Some(remote),
            "{tail:?}"
        );
        assert_eq!(
            root.to_app(remote).map(AppPathBuf::into_string),
            Ok(prefixed(tail)),
            "{tail:?} round-trips"
        );
    }
    assert_eq!(normalize_remote_text("\\srv\\data"), "/\\srv\\data");
    assert_eq!(normalize_remote_text("C:/x/../y"), "/C:/y");
    assert_eq!(normalize_remote_path(Path::new("srv\\x")), Path::new("/srv\\x"));
}

/// #1310: a name a server lists with an escape-range code point (`x\u{10FEFF}`) reaches the
/// server as that same text, whichever door the app's value came through: the volume's own
/// [`RemoteRoot::to_app`] (a row, a patch, a link target), the wire's (`from_text` of the row's
/// `wire()`, what a command reads a row's path by), and a walk child of it, named through the
/// server's own alphabet too.
#[test]
fn a_listed_escape_range_name_reaches_the_server_as_listed_through_every_door() {
    use crate::app_path::{AppNameBuf, ListedFolder, Namer};
    let root = rooted_at("/srv/data");
    for name in [
        "x\u{10FEFF}",
        "x\u{10FE80}",
        "x\u{10E800}",
        "\u{10EFFF}\u{10FEC3}\u{10FEA9}",
    ] {
        let listed = format!("/srv/data/{name}");
        let row = format!("{PREFIX}{listed}");
        let own = root.to_app(&listed).expect("an app path");
        let sent = AppPathBuf::from_text(&own.wire()).expect("an app path");
        assert_eq!(
            root.to_remote(&sent).as_deref(),
            Some(listed.as_str()),
            "{name:?}: wire"
        );
        assert_eq!(
            root.to_remote(&sent),
            root.to_remote_path(Path::new(&row)),
            "{name:?}: the typed door sends what the `std::path` one sends"
        );
        assert_eq!(own, sent, "{name:?}: the volume's own spelling is the wire's");
        let child = ListedFolder::new(&own)
            .join(&AppNameBuf::from_native_text(name, Namer::Bytes).expect("a name"))
            .expect("a child");
        assert_eq!(
            root.to_remote(&child).as_deref(),
            Some(format!("{listed}/{name}").as_str()),
            "{name:?}: walk child"
        );
    }
}

/// App text no listed name escapes to (a live escape: a native name that isn't text) is
/// refused, ❌ never sent as its code points' own bytes, a file literally named with the
/// escape. (A look-alike, `caf\u{10FEC3}\u{10FEA9}` for `café`, isn't canonical, so no app
/// path holds one.)
#[test]
fn app_text_no_listed_name_escapes_to_is_refused() {
    let root = rooted_at("/srv/data");
    for name in [
        crate::app_path::escape_bytes(b"caf\xe9.txt").into_owned(),
        crate::app_path::escape_units(&[0xD800]),
        "x\u{10FEFF}".to_string(),
    ] {
        let text = format!("{PREFIX}/srv/data/{name}");
        assert_eq!(root.to_remote(app(&text)), None, "{name:?}");
    }
}

/// A server answer no app path holds is a typed refusal the caller keeps the old spelling
/// for, ❌ never an entry it drops.
#[test]
fn a_server_answer_no_app_path_holds_is_a_typed_refusal() {
    let root = rooted_at("/srv/data");
    assert_eq!(
        root.to_app("/srv/data/a\0b"),
        Err(RemoteAppRefusal::NotAppText(NotAnAppPath::Nul))
    );
    assert!(root.to_app_path("/srv/data/a\0b").is_some(), "the old spelling stays");
}

/// A server path handed over as BYTES (a link target) spells each byte that isn't UTF-8 as
/// its byte escape, under the same containment check, and spells text exactly as `to_app`.
#[test]
fn a_server_path_in_bytes_spells_a_raw_byte_as_its_escape() {
    let root = rooted_at("/srv/data");
    let escaped = crate::app_path::escape_bytes(b"caf\xe9").into_owned();
    assert_eq!(
        root.to_app_bytes(b"/srv/data/caf\xe9/x").map(AppPathBuf::into_string),
        Ok(format!("{PREFIX}/srv/data/{escaped}/x"))
    );
    for text in ["/srv/data/photos", "/srv/data/x\u{10FEFF}", "/srv/data/a\\b"] {
        assert_eq!(root.to_app_bytes(text.as_bytes()), root.to_app(text), "{text:?}");
    }
    assert_eq!(root.to_app_bytes(b"/srv/other/\xe9"), Err(RemoteAppRefusal::OffRoot));
}

/// The spelled translation keeps every byte escape, refuses a unit escape (no POSIX server
/// holds one) and what `to_remote` refuses for place, and reads back to the same app path.
#[test]
fn a_spelled_server_path_keeps_its_byte_escapes_and_reads_back() {
    let root = rooted_at("/srv/data");
    let escaped = crate::app_path::escape_bytes(b"caf\xe9.txt").into_owned();
    let path = AppPathBuf::from_text(&format!("{PREFIX}/srv/data/{escaped}")).expect("an app path");
    let spelled = root.to_remote_spelled(&path).expect("on this volume");
    assert_eq!(spelled, format!("/srv/data/{escaped}"));
    assert_eq!(root.spelled_to_app(&spelled), Ok(path));
    let unit = crate::app_path::escape_units(&[0xD800]);
    assert_eq!(root.to_remote_spelled(app(&format!("{PREFIX}/srv/data/{unit}"))), None);
    assert_eq!(root.to_remote_spelled(app("/srv/data/photos")), None);
    assert_eq!(
        root.to_remote_spelled(app(&format!("{PREFIX}/srv/data/photos")))
            .as_deref(),
        Some("/srv/data/photos")
    );
}
