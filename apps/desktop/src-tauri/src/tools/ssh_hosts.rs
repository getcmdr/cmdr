//! `list_ssh_hosts`: the names in the user's `~/.ssh/config`, so Ask Cmdr can propose the server
//! they call "my build box" (`propose_server`'s `sshHost`).
//!
//! `Access::AskCmdrOnly`: an outside client isn't told it exists, and it refuses on a turn the user
//! didn't start. ❗ **Names, and nothing else.** ❌ Never an address, a port, a username, a key path,
//! or that a name goes through a proxy: not here, not in a refusal, not in a log line. The names
//! alone are what the cloud AI disclosure says goes out (`ai.cloudConsent.askCmdr.item.sshNames`).

use crate::tools::from_app::from_app;
use serde_json::{Value, json};

use super::{ToolResult, fit_to_result_budget};
use cmdr_saved_servers::SshHost;

/// The most names one answer holds. A person's config has dozens.
const MAX_NAMES: usize = 200;

pub fn list_ssh_hosts_schema() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

/// The registry path. The names are already plain, short, and visible (the app's `network::ssh_config`).
pub async fn execute_list_ssh_hosts(_params: &Value) -> ToolResult {
    Ok(names_answer(&(from_app().servers.ssh_hosts)().await))
}

fn names_answer(hosts: &[SshHost]) -> Value {
    let names: Vec<&str> = hosts.iter().take(MAX_NAMES).map(|host| host.alias.as_str()).collect();
    let fitted = fit_to_result_budget(names);
    json!({
        "names": fitted.items,
        "returned": fitted.items.len(),
        "total": hosts.len(),
        "truncated": fitted.items.len() < hosts.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_saved_servers::SshProxy;

    fn host(alias: &str) -> SshHost {
        SshHost {
            alias: alias.into(),
            host: "192.0.2.77".into(),
            port: 2277,
            username: "test_user_77".into(),
            key_file: Some("/keys/id_77".into()),
            proxy: Some(SshProxy::Jump {
                host: "bastion77.example.com".into(),
            }),
        }
    }

    /// ❗ The whole answer, key by key: a field added to a host can't ride along.
    #[test]
    fn the_answer_is_the_names_and_their_count() {
        assert_eq!(
            names_answer(&[host("testnas"), host("testbox")]),
            json!({ "names": ["testnas", "testbox"], "returned": 2, "total": 2, "truncated": false })
        );
    }

    #[test]
    fn a_long_list_is_cut_and_says_so() {
        let hosts: Vec<SshHost> = (0..300).map(|n| host(&format!("box{n}"))).collect();
        let answer = names_answer(&hosts);
        assert_eq!(answer["returned"], 200);
        assert_eq!(answer["total"], 300);
        assert_eq!(answer["truncated"], true);
    }
}
