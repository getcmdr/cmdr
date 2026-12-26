//! A host a person named in `~/.ssh/config`. The app reads the file (`network/ssh_config/`).

/// One alias, resolved: what `ssh <alias>` would dial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshHost {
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
pub enum SshProxy {
    /// `ProxyJump`: the first server it hops through, as the config names it.
    Jump {
        /// Without its user and port.
        host: String,
    },
    /// `ProxyCommand`: a program carries the connection. ❌ Never run, and never shown: a command
    /// line can hold a token.
    Command,
}
