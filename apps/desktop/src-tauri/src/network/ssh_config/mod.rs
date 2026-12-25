//! The hosts a person named in `~/.ssh/config`, read the way `ssh` reads them.
//!
//! Someone who reaches a server as `ssh testnas` knows it by that alias, and the file already
//! carries the address, port, user, and key. [`read_ssh_hosts`] answers one [`SshHost`] per alias.
//!
//! ❌ **Read-only, and nothing here runs anything.** No `ssh -G`: it runs a `Match exec`. Nothing
//! writes to `~/.ssh`. A missing, unreadable, or outsized file reads as no hosts.
//!
//! What's followed, what's skipped, and where this differs from `ssh`: `../DETAILS.md` §
//! "SSH config aliases".

mod include;
mod parse;

use std::path::{Path, PathBuf};
use std::time::Duration;

use cmdr_fs::validation::validate_plain_leaf;

use parse::{Block, Setting};

/// The most aliases one config answers. A person's config holds dozens.
const MAX_HOSTS: usize = 1_000;
/// Past a DNS label's 63, and short enough that a name stays a name.
const MAX_ALIAS_CHARS: usize = 64;
/// How long a caller waits for the read: `~/.ssh` can sit on a home folder that's stopped answering.
const READ_DEADLINE: Duration = Duration::from_secs(3);
/// SSH's own port.
const DEFAULT_PORT: u16 = 22;

/// Where to read, and who's asking.
#[derive(Debug, Clone)]
pub(crate) struct SshConfigSource {
    /// The person's home folder: `.ssh/config` sits under it, and `~` means it.
    pub home: PathBuf,
    /// The local account name, which `ssh` signs in as when the config names no `User`.
    pub local_user: String,
}

/// One alias, resolved: what `ssh <alias>` would dial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SshHost {
    /// The name on the `Host` line.
    pub alias: String,
    /// `HostName`, else the alias itself.
    pub host: String,
    /// `Port`, else 22.
    pub port: u16,
    /// `User`, else the local account name.
    pub username: String,
    /// The first `IdentityFile` that names an absolute path once `~` and `%h` are expanded.
    pub key_file: Option<String>,
    /// What the connection goes through, when it isn't direct. Cmdr can't make such a connection.
    pub proxy: Option<SshProxy>,
}

/// What stands between this computer and the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SshProxy {
    /// `ProxyJump`: the first server it hops through, as the config names it.
    Jump {
        /// Without its user and port.
        host: String,
    },
    /// `ProxyCommand`: a program carries the connection. ❌ Never run, and never shown: a command
    /// line can hold a token.
    Command,
}

impl SshConfigSource {
    /// This computer's person. `None` with no home folder to read from.
    fn of_this_person() -> Option<Self> {
        let local_user = ["USER", "LOGNAME", "USERNAME"]
            .into_iter()
            .find_map(|name| std::env::var(name).ok().filter(|user| !user.is_empty()))
            .unwrap_or_default();
        Some(Self {
            home: dirs::home_dir()?,
            local_user,
        })
    }
}

/// The aliases right now. No answer in time reads as none, like a missing file.
///
/// ❌ Nothing here logs a name, an address, or a path: a log line can reach an AI
/// (`cmdr://logs`), and these are what `list_ssh_hosts` and `propose_server` keep from one.
pub(crate) async fn ssh_hosts_now() -> Vec<SshHost> {
    let read = async {
        Ok(tokio::task::spawn_blocking(ssh_hosts_blocking)
            .await
            .unwrap_or_default())
    };
    let answer = cmdr_fs::deadline::timeout_detached_typed(
        READ_DEADLINE,
        || "no answer in time".to_string(),
        |detail| format!("its task died: {detail}"),
        read,
    )
    .await;
    answer.unwrap_or_else(|gap: String| {
        log::warn!(target: "network::ssh_config", "The SSH config wasn't read: {gap}");
        Vec::new()
    })
}

/// [`ssh_hosts_now`] for a caller already on a blocking thread.
pub(crate) fn ssh_hosts_blocking() -> Vec<SshHost> {
    // No test reads the developer's own config: an E2E spec would pass or fail by whose machine it ran
    // on, and a captured screenshot would show their servers. `read_ssh_hosts` takes a home folder.
    if cfg!(test) || crate::test_mode::is_e2e_mode() {
        return Vec::new();
    }
    SshConfigSource::of_this_person()
        .map(|source| read_ssh_hosts(&source))
        .unwrap_or_default()
}

/// Every alias in the person's `~/.ssh/config`, in file order, each resolved. Blocking file reads,
/// bounded in size and count.
pub(crate) fn read_ssh_hosts(source: &SshConfigSource) -> Vec<SshHost> {
    let blocks = include::read_blocks(&source.home);
    let mut hosts: Vec<SshHost> = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        for alias in block.aliases() {
            if hosts.len() == MAX_HOSTS {
                return hosts;
            }
            // `Host testnas !testnas` never matches, and neither does a block included from under a
            // `Host` that isn't this one.
            if !is_plain_alias(alias)
                || hosts.iter().any(|host| host.alias == alias)
                || !parse::applies(&blocks, index, alias)
            {
                continue;
            }
            hosts.extend(resolve(&blocks, alias, source));
        }
    }
    hosts
}

/// One visible word: no control or invisible character, no whitespace, and not long. The names
/// reach a list a person picks from and, through Ask Cmdr, an AI: a quoted sentence isn't a name.
fn is_plain_alias(alias: &str) -> bool {
    validate_plain_leaf(alias).is_ok()
        && !alias.chars().any(char::is_whitespace)
        && alias.chars().count() <= MAX_ALIAS_CHARS
}

/// What the config says about `alias`: over every block that applies, the FIRST value of each
/// setting wins. `None` when its `HostName` uses a token only `ssh` can expand, since nothing
/// here could say where it leads.
fn resolve(blocks: &[Block], alias: &str, source: &SshConfigSource) -> Option<SshHost> {
    let mut host_name = None;
    let mut port = None;
    let mut user = None;
    let mut keys = Vec::new();
    // `Some(None)` is `none`, which also settles it: a later block can't bring a proxy back.
    let mut proxy: Option<Option<SshProxy>> = None;
    let settings = blocks
        .iter()
        .enumerate()
        .filter(|(index, _)| parse::applies(blocks, *index, alias))
        .flat_map(|(_, block)| &block.settings);
    for setting in settings {
        match setting {
            Setting::HostName(value) => _ = host_name.get_or_insert(value),
            Setting::Port(value) => _ = port.get_or_insert(*value),
            Setting::User(value) => _ = user.get_or_insert(value),
            Setting::IdentityFile(value) => keys.push(value),
            // One decision between the two keywords, whichever comes first.
            Setting::Proxy(value) => _ = proxy.get_or_insert_with(|| value.clone()),
        }
    }
    let host = match host_name {
        Some(name) => expand_host_token(name, alias)?,
        None => alias.to_string(),
    };
    let key_file = keys.iter().find_map(|key| expand_key_file(key, &host, &source.home));
    Some(SshHost {
        alias: alias.to_string(),
        key_file,
        host,
        port: port.unwrap_or(DEFAULT_PORT),
        username: user.cloned().unwrap_or_else(|| source.local_user.clone()),
        proxy: proxy.flatten(),
    })
}

/// `%h` as `host` and `%%` as `%`. `None` for any other token.
fn expand_host_token(value: &str, host: &str) -> Option<String> {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        match chars.next()? {
            'h' => out.push_str(host),
            '%' => out.push('%'),
            _ => return None,
        }
    }
    Some(out)
}

/// The key file as an absolute path, or `None` for one Cmdr can't place: `none`, another token, an
/// environment variable, another account's `~user`, or a path relative to wherever `ssh` ran.
fn expand_key_file(value: &str, host: &str, home: &Path) -> Option<String> {
    if value.eq_ignore_ascii_case("none") || value.contains("${") {
        return None;
    }
    // Before the tokens, so a host named `~` can't become a home folder.
    let path = match value.strip_prefix("~/") {
        Some(rest) => home.join(expand_host_token(rest, host)?),
        None => PathBuf::from(expand_host_token(value, host)?),
    };
    path.is_absolute().then(|| path.to_str().map(str::to_string)).flatten()
}

#[cfg(test)]
mod tests;
