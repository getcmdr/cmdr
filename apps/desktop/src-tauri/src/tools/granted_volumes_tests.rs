//! Volumes, connections, and favorites under a grant: a caller hears of the volumes it was given and the ones it
//! can connect, and everything else reads like something nobody has.

use cmdr_agent_tools::place::VolumeKind;
use cmdr_grants::{BroadPlaces, GrantPlaces};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::favorites::store::{self, FavoriteVolume};
use crate::saved_servers::ServerTarget;
use crate::tools::grant_rig::{Given, Rig, rig, rig_with, token};
use crate::tools::{Caller, ToolCtx, ToolError, execute_tool};

/// A server on an address routed nowhere (RFC 5737), saved and never dialed.
fn a_server() -> ServerTarget {
    ServerTarget::Sftp {
        display_name: "Build box".into(),
        host: "192.0.2.81".into(),
        port: 22,
        username: "test_user_1".into(),
        remote_root: "/srv".into(),
        start_folder: None,
        key_file: None,
        use_agent: false,
        auto_reconnect: false,
    }
}

const SERVER_ROOT: &str = "sftp://test_user_1@192.0.2.81:22/srv";

/// Saves [`a_server`] and answers its volume id.
async fn save_a_server() -> String {
    crate::saved_servers::save_target(a_server()).await;
    crate::saved_servers::target_ids::place_id(a_server())
        .expect("an id")
        .into_unswept()
}

/// The saved servers' row, and nothing else.
fn servers() -> Given {
    Given {
        places: GrantPlaces::Broad {
            places: BroadPlaces {
                saved_servers: true,
                ..BroadPlaces::NONE
            },
        },
        contents: false,
    }
}

async fn call(rig: &Rig, tool: &str, params: Value) -> Value {
    rig.call(tool, params)
        .await
        .unwrap_or_else(|refused| panic!("{tool}: {refused:?}"))
}

async fn by_anyone(rig: &Rig, tool: &str, params: Value) -> Value {
    let ctx = ToolCtx::for_test(Caller::External { direct: true }, CancellationToken::new());
    execute_tool(rig.app.handle(), &ctx, tool, &params)
        .await
        .expect("an answer")
}

fn ids(map: &Value) -> Vec<&str> {
    let volumes = map["volumes"].as_array().expect("volumes");
    volumes
        .iter()
        .map(|volume| volume["id"].as_str().expect("an id"))
        .collect()
}

/// `refused` with the id it was asked about taken out, so two can be compared.
fn about_no_one(refused: ToolError, id: &str) -> String {
    format!("{refused:?}").replace(id, "<id>")
}

fn favorite(path: &str) -> String {
    let on_the_boot_disk = FavoriteVolume {
        id: "root".into(),
        name: "Test root".into(),
        root: "/".into(),
    };
    store::add(path, None, on_the_boot_disk);
    let added = store::list().into_iter().find(|favorite| favorite.path == path);
    added.expect("the favorite").id
}

/// The plan's own line: a grant of the Home row, and nothing but the disk home is on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_of_volumes_holds_only_whats_inside() {
    let _store = crate::test_support::isolate_secrets();
    let rig = rig("volumes", Given::home(&[]));
    let inside = favorite(&rig.text("Work"));
    let alone = call(&rig, "list_volumes", json!({})).await;
    let state = call(&rig, "app_state", json!({})).await;
    assert_eq!(ids(&alone), ["root"], "{alone}");
    assert_eq!(ids(&state), ["root"], "{state}");

    let server = save_a_server().await;
    favorite(&rig.text("Documents/secret"));
    std::os::unix::fs::symlink(rig.home("Documents"), rig.home("shortcut")).expect("a link");
    favorite(&rig.text("shortcut"));
    let everyone = by_anyone(&rig, "list_volumes", json!({})).await;
    assert!(
        ids(&everyone).contains(&server.as_str()),
        "there to be left out: {everyone}"
    );
    assert!(everyone.to_string().contains("Documents/secret"), "{everyone}");
    // It reads the disk's space for itself when nothing polls it, so there's a number to leave out.
    let _ = crate::space_poller::index_storage_low();
    assert!(
        by_anyone(&rig, "list_volumes", json!({}))
            .await
            .to_string()
            .contains("totalBytes")
    );
    assert_eq!(
        call(&rig, "list_volumes", json!({})).await,
        alone,
        "nothing says there's more"
    );
    assert_eq!(call(&rig, "app_state", json!({})).await, state);

    let favorites = alone["favorites"].as_array().expect("favorites");
    assert_eq!(favorites.len(), 1, "{alone}");
    assert_eq!(favorites[0]["location"]["path"], rig.text("Work"), "{inside}");
    assert!(
        !alone.to_string().contains("Bytes"),
        "how full it is counts what's outside: {alone}"
    );
}

/// A saved server is there to be connected, so an agent that may use one has to find its id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_server_shows_to_an_agent_that_was_given_the_servers() {
    let _store = crate::test_support::isolate_secrets();
    let server = save_a_server().await;
    let rig = rig_with(
        "volumes-servers",
        |_| servers(),
        |mounts| {
            mounts.away(&server, VolumeKind::Sftp, SERVER_ROOT);
        },
    );
    for tool in ["list_volumes", "app_state"] {
        let listed = call(&rig, tool, json!({})).await;
        assert_eq!(ids(&listed), [server.as_str()], "{tool}: {listed}");
        assert_eq!(listed["volumes"][0]["connectionState"], "saved");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_outside_connects_like_one_nobody_has() {
    let _store = crate::test_support::isolate_secrets();
    let server = save_a_server().await;
    let rig = rig_with(
        "connect",
        |_| Given::home(&[]),
        |mounts| {
            mounts.away(&server, VolumeKind::Sftp, SERVER_ROOT);
            mounts.known("smb-nas", VolumeKind::Smb, "nas");
        },
    );
    let dials = crate::network::connect_wiring::dials_filed();
    for tool in ["connect_volume", "upgrade_smb_to_direct"] {
        let mut answers = Vec::new();
        for id in [server.as_str(), "smb-nas", "nobody"] {
            let refused = rig.refusal(tool, json!({ "volumeId": id })).await;
            assert_eq!(token(&refused), "outsideGrant", "{tool} {id}");
            answers.push(about_no_one(refused, id));
        }
        assert!(answers.windows(2).all(|pair| pair[0] == pair[1]), "{answers:#?}");
    }
    assert_eq!(
        crate::network::connect_wiring::dials_filed(),
        dials,
        "nothing was dialed"
    );
}

/// The other half: a volume the grant covers, away or here, gets the tool's own answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_the_grant_covers_gets_the_tools_own_answer() {
    let _store = crate::test_support::isolate_secrets();
    // Known to the grant and to nothing that could dial it.
    let rig = rig_with(
        "connect-own",
        |_| servers(),
        |mounts| {
            mounts.away("sftp-gone", VolumeKind::Sftp, SERVER_ROOT);
            mounts.server("sftp-here", VolumeKind::Sftp, "sftp://test_user_1@testnas.local:22/");
        },
    );
    for id in ["sftp-gone", "sftp-here"] {
        let answer = call(&rig, "connect_volume", json!({ "volumeId": id })).await;
        assert_eq!(answer["outcome"], "notSaved", "{id}: {answer}");
        let answer = rig.refusal("upgrade_smb_to_direct", json!({ "volumeId": id })).await;
        assert!(
            answer.data.is_none(),
            "{id} is no share, which isn't the grant's no: {answer:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_favorite_outside_reads_like_one_that_never_was() {
    let _store = crate::test_support::isolate_secrets();
    let rig = rig("favorites", Given::home(&[]));
    let outside = favorite(&rig.text("Documents"));
    let before = store::list();
    for params in [
        json!({ "action": "remove", "id": "<id>" }),
        json!({ "action": "rename", "id": "<id>", "name": "Mine" }),
        json!({ "action": "reorder", "orderedIds": ["<id>"] }),
    ] {
        let mut answers = Vec::new();
        for id in [outside.as_str(), "nobody"] {
            let params = serde_json::from_str(&params.to_string().replace("<id>", id)).expect("json");
            let refused = rig.refusal("favorites", params).await;
            assert_eq!(token(&refused), "outsideGrant", "{id}");
            answers.push(about_no_one(refused, id));
        }
        assert_eq!(answers[0], answers[1]);
    }
    let documents = json!({ "action": "add", "path": rig.text("Documents/more") });
    assert_eq!(token(&rig.refusal("favorites", documents).await), "outsideGrant");
    assert_eq!(store::list(), before, "nothing changed");
}

/// What a caller does to its own leaves everybody else's where it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_keeps_its_own_favorites_and_moves_no_other() {
    let _store = crate::test_support::isolate_secrets();
    let rig = rig("favorites-own", Given::home(&[]));
    for favorite in store::list() {
        store::remove(&favorite.id);
    }
    let first = favorite(&rig.text("Work"));
    let outside = favorite(&rig.text("Documents"));
    call(
        &rig,
        "favorites",
        json!({ "action": "add", "path": rig.text("Work/reports") }),
    )
    .await;
    let order = || {
        store::list()
            .into_iter()
            .map(|favorite| favorite.id)
            .collect::<Vec<_>>()
    };
    let second = order().pop().expect("the one just added");
    assert_eq!(order(), [first.clone(), outside.clone(), second.clone()]);

    let swapped = json!({ "action": "reorder", "orderedIds": [&second, &first] });
    call(&rig, "favorites", swapped).await;
    assert_eq!(
        order(),
        [second.clone(), outside.clone(), first.clone()],
        "the one between stays"
    );
    for wrong in [json!([&second]), json!([&second, &second])] {
        let partial = json!({ "action": "reorder", "orderedIds": wrong });
        let refused = rig.refusal("favorites", partial).await;
        assert!(refused.message.contains("each favorite"), "{refused:?}");
    }
    call(&rig, "favorites", json!({ "action": "remove", "id": &second })).await;
    assert_eq!(order(), [outside, first]);
}
