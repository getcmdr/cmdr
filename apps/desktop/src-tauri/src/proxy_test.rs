use cmdr_http::RefusedProxy;

use super::*;

#[test]
fn a_launch_has_one_notice_however_many_connections_are_refused() {
    let mut notice = Notice::NotNeeded;
    assert_eq!(notice.take(), None, "nothing refused, nothing to say");
    assert!(notice.note(RefusedProxy::Variable("HTTPS_PROXY")));
    // Another request, another variable, and the settings: all the same launch.
    assert!(!notice.note(RefusedProxy::Variable("HTTPS_PROXY")));
    assert!(!notice.note(RefusedProxy::Variable("HTTP_PROXY")));
    assert!(!notice.note(RefusedProxy::SystemSettings));
    assert_eq!(
        notice.take(),
        Some(RefusedProxySource::Variable {
            name: "HTTPS_PROXY".into()
        }),
        "the first one is the one to name"
    );
    assert_eq!(notice.take(), None, "a reloaded window doesn't show it again");
    assert!(!notice.note(RefusedProxy::SystemSettings));
    assert_eq!(notice.take(), None, "and neither does a later refusal");
}

#[test]
fn a_window_that_asks_early_still_hears_about_a_later_refusal() {
    let mut notice = Notice::NotNeeded;
    assert_eq!(notice.take(), None);
    assert!(notice.note(RefusedProxy::SystemSettings));
    assert_eq!(notice.take(), Some(RefusedProxySource::SystemSettings));
}

/// ❗ All that crosses to the window: where the proxy is set. A value has no field to ride in.
#[test]
fn the_window_gets_the_place_and_nothing_else() {
    for name in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        let source = RefusedProxySource::from(RefusedProxy::Variable(name));
        let wire = serde_json::to_value(source).expect("serializes");
        assert_eq!(wire, serde_json::json!({ "kind": "variable", "name": name }));
    }
    let wire = serde_json::to_value(RefusedProxySource::from(RefusedProxy::SystemSettings)).expect("serializes");
    assert_eq!(wire, serde_json::json!({ "kind": "systemSettings" }));
}
