//! Who can reach the server GUID probe.

/// ❗ A model's read must never dial a host: the probe and the session recorder
/// are reachable from the network wiring only. A source scan, because nothing in
/// the type system tells a tool handler from any other caller.
#[test]
fn no_tool_handler_reaches_the_probe() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    for dir in [
        "../../../../crates/cmdr-agent/src",
        "../../../../crates/cmdr-tools/src",
        "host_wiring/agent",
        "host_wiring/tools",
        "mcp",
        "location",
    ] {
        let mut stack = vec![root.join(dir)];
        while let Some(path) = stack.pop() {
            for entry in cmdr_fs::dir_read::read_dir(&path).expect("readable source dir") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let text = std::fs::read_to_string(&path).expect("readable source");
                    if [
                        "probe_server_guid",
                        "schedule_probe",
                        "adopt_live_guid",
                        "record_session_guid",
                    ]
                    .iter()
                    .any(|name| text.contains(name))
                    {
                        offenders.push(path.display().to_string());
                    }
                }
            }
        }
    }
    assert!(offenders.is_empty(), "these reach the GUID probe: {offenders:?}");
}
