//! The SFTP servers this user has connected to, so the next time is one click.
//!
//! ❗ **A store of its own rather than a widened `KnownNetworkShare`.** That type
//! is shaped around SMB: it carries a `share_name` an SFTP server has no
//! equivalent of, and an `AuthOptions` that can only say guest-or-credentials —
//! which can express neither a key file nor an ssh-agent. Bending it would leave
//! two backends sharing fields that mean different things in each.
//!
//! ❌ **No secret lives here.** A password and a key passphrase go to the
//! `CredentialStore` seam (`credential_store.rs`), keyed `service = "host:port"`
//! and `scope = Some(username)`. What an entry carries is the key file's PATH,
//! which is a connection parameter rather than a secret.
//!
//! An entry is keyed by `(host, port, username)`, the same triple the volume id
//! is derived from (`cmdr_fs::volume::sftp_volume_id`), so two accounts on one
//! server are two entries and two volumes rather than one of each.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::server_list_file;
use super::server_list_file::{PersonEntry, PersonList};
use crate::state_recovery::StateFile;
use cmdr_saved_servers::server_fields::{self, OwnAddress, Relocation};

use crate::ignore_poison::IgnorePoison;

/// One SFTP server the user has connected to, and how to reach it again.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct KnownSftpServer {
    /// The server, as the user typed it.
    pub host: String,
    /// Its port. 22 everywhere but a jump box or a container.
    pub port: u16,
    /// The account to sign in as. ❗ Part of the identity: two accounts on one
    /// server see different files under the same paths.
    pub username: String,
    /// The name a person gave this server, or empty when nobody did.
    ///
    /// ❗ Not what the UI shows: [`Self::label`] is, and an empty name is what
    /// makes that `username@host`.
    pub display_name: String,
    /// The remote directory this place is rooted at. Absolute, server-side, and a
    /// CEILING: nothing on this place navigates above it.
    pub remote_root: String,
    /// Where a pane lands when the place itself is opened: an absolute,
    /// normalized server-side path at or under `remote_root`. `None` is the account's
    /// home folder (`server_fields::landing_folder`), ❌ never written here.
    ///
    /// ❗ Every writer runs it through
    /// `server_fields::sftp_start_folder_under_root` first, so a stored value
    /// never sits outside the root it belongs to, and the root itself stays when a
    /// person typed it: `None` would open home. `serde(default)` reads a server saved
    /// before the field existed as having none.
    #[serde(default)]
    pub start_folder: Option<String>,
    /// A private key file to offer. ❗ A path, not a secret: its passphrase (if
    /// it has one) lives in the secret store and dies with the session it
    /// unlocked.
    pub key_file: Option<String>,
    /// Whether the running ssh-agent may be asked.
    pub use_agent: bool,
    /// Whether Cmdr may redial this server unattended when its session drops.
    ///
    /// ❗ **Independent of whether a secret is remembered**, which is the OTHER
    /// switch and lives in the Keychain rather than here (`has_sftp_credentials`
    /// is how to read it). Their combination has a real precondition:
    /// `get_sftp_unattended_reconnect` is what says so, per volume.
    ///
    /// ❗ Defaults to on, ❌ never to off: SFTP has always reconnected on its own,
    /// and reading a missing field as `false` would switch that off under every
    /// server saved before the setting existed.
    /// ⚠️ `serde(default)` makes specta type this `autoReconnect?: boolean`, even
    /// though every entry this backend WRITES carries it. ❌ Don't let a call site
    /// infer the default from that `undefined`: `getKnownSftpServers` in
    /// `tauri-commands/sftp.ts` fills it in one place, and that is the only place
    /// the default is spelled on the frontend.
    #[serde(default = "reconnects_automatically")]
    pub auto_reconnect: bool,
    /// Whether this server's place shows in the volume switcher.
    ///
    /// ❗ **A `remember` never changes it.** That function runs on EVERY
    /// successful connect, so a pin taken from the caller would put an unpinned
    /// row back in the switcher the next time the session came back — an unpin
    /// that undoes itself. The stored value wins on replace, and the caller's
    /// value is honored only when the entry is NEW, which is what makes "a new
    /// place is pinned on its first successful connect" true without making a
    /// reconnect re-pin anything.
    ///
    /// ❗ Defaults to OFF, the opposite of `auto_reconnect` and for the same
    /// reason: read a missing field the way the behavior already shipping reads.
    /// Nothing was in the switcher before pins, so `true` would drop every saved
    /// server into it at once.
    /// ⚠️ `serde(default)` makes specta type this `pinned?: boolean`. ❌ Don't let
    /// a call site infer the default from that `undefined`: `getKnownSftpServers` in `tauri-commands/sftp.ts` fills it in one
    /// place, and that is the only place the default is spelled on the frontend.
    #[serde(default)]
    pub pinned: bool,
    /// When this server was last connected to, ISO 8601, so a picker can sort by
    /// recency.
    pub last_connected_at: String,
}

impl KnownSftpServer {
    /// What the UI calls this server: its name, or `username@host`
    /// (`server_fields::server_label`).
    pub fn label(&self) -> String {
        server_fields::server_label(&self.display_name, &self.username, &self.host)
    }

    /// Whether its name only repeats its own address: `sftp://` or `ssh://` with
    /// or without a path, or `username@host[:port]`.
    fn name_spells_own_address(&self) -> bool {
        let own = OwnAddress {
            username: &self.username,
            host: &self.host,
            port: self.port,
            schemes: &[("sftp", 22), ("ssh", 22)],
        };
        server_fields::spells_own_address(&self.display_name, &own)
    }
}

/// What `auto_reconnect` is when a stored entry doesn't name it.
fn reconnects_automatically() -> bool {
    true
}

/// The whole store, as it sits on disk.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownSftpServersStore {
    /// Every server, in the order they were first added.
    #[serde(default, deserialize_with = "crate::state_recovery::lenient_entries")]
    pub known_sftp_servers: Vec<KnownSftpServer>,
}

impl PersonList for KnownSftpServersStore {
    fn person_entries(&self) -> Vec<PersonEntry> {
        self.known_sftp_servers
            .iter()
            .map(|entry| PersonEntry {
                id: format!("{}@{}:{}", entry.username, entry.host, entry.port),
                label: Some(entry.label()),
                set: json!([
                    entry.display_name,
                    entry.remote_root,
                    entry.start_folder,
                    entry.key_file,
                    entry.use_agent,
                    entry.auto_reconnect,
                    entry.pinned
                ]),
            })
            .collect()
    }
}

/// In-memory mirror of the file, so a picker render is not a disk read.
static KNOWN: OnceLock<Mutex<KnownSftpServersStore>> = OnceLock::new();

/// Where the file lives once the app has told us its data dir.
static STORE_PATH: OnceLock<PathBuf> = OnceLock::new();

fn known() -> &'static Mutex<KnownSftpServersStore> {
    KNOWN.get_or_init(|| Mutex::new(KnownSftpServersStore::default()))
}

/// Whether two entries describe the same server and account.
///
/// The host folds case (DNS is case-insensitive) and the account does not (POSIX
/// accounts are case-sensitive, so `Test_user_1` and `test_user_1` may be two people). Same rule
/// as `cmdr_fs::volume::sftp_volume_id`, and it has to stay that way or a server
/// would get two entries and one volume.
fn same_server(entry: &KnownSftpServer, host: &str, port: u16, username: &str) -> bool {
    entry.host.eq_ignore_ascii_case(host) && entry.port == port && entry.username == username
}

/// Loads the store from the app's data dir into memory.
///
/// Call once at startup. A missing file is an empty store, and one that doesn't
/// read is set aside first, so the next save can't land over it
/// (`server_list_file::read`).
///
/// Names that only repeat their server's own address are cleared first
/// ([`clear_address_shaped_names`]), and the file is written back only when one
/// was.
pub fn load_known_sftp_servers<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    let Some((mut store, path)) = server_list_file::load(app, "known-sftp-servers.json", StateFile::SftpServers) else {
        return;
    };
    let cleared = clear_address_shaped_names(&mut store);
    *known().lock_ignore_poison() = store;
    let _ = STORE_PATH.set(path);
    if cleared > 0 {
        log::info!(target: "volume", "unnamed {cleared} saved SFTP server(s) whose name only repeated their address");
        save();
    }
}

/// Unnames every entry whose name only repeats its own address, answering how
/// many it cleared.
///
/// ❗ An address in the name field is what the add form stored for a server
/// nobody named, and a name that looks exactly like the address invites editing
/// the wrong field. Runs on every load, and finds nothing after the first.
fn clear_address_shaped_names(store: &mut KnownSftpServersStore) -> usize {
    let mut cleared = 0;
    for entry in &mut store.known_sftp_servers {
        if entry.name_spells_own_address() {
            entry.display_name.clear();
            cleared += 1;
        }
    }
    cleared
}

/// Writes the in-memory store back, durably.
fn save() {
    let Some(path) = STORE_PATH.get() else {
        // Before `load_known_sftp_servers` there's nowhere to write. A test
        // binary lands here, and it still wants the in-memory half to work.
        return;
    };
    let store = known().lock_ignore_poison().clone();
    // A save that doesn't land reaches the person through the unsaved-list notice.
    let _ = server_list_file::save(path, server_list_file::SavedList::SftpServers, &store);
}

/// Every server the user has connected to.
pub fn all() -> Vec<KnownSftpServer> {
    known().lock_ignore_poison().known_sftp_servers.clone()
}

/// The entry for `(host, port, username)`, by the identity [`remember`] files
/// under.
pub fn find(host: &str, port: u16, username: &str) -> Option<KnownSftpServer> {
    known()
        .lock_ignore_poison()
        .known_sftp_servers
        .iter()
        .find(|entry| same_server(entry, host, port, username))
        .cloned()
}

/// Adds `server`, or replaces the entry for the same `(host, port, username)`.
///
/// ❗ **`server.pinned` is honored only when the entry is NEW.** On a replace the
/// STORED pin wins, because this runs on every successful connect: a pin taken
/// from the caller would put an unpinned row back in the switcher the next time
/// the session came back, which is an unpin that undoes itself. Changing a pin is
/// its own writer's job. An empty `last_connected_at` is a save that connected
/// nothing, so on a replace the stored time stays.
pub fn remember(mut server: KnownSftpServer) {
    {
        let mut store = known().lock_ignore_poison();
        match store
            .known_sftp_servers
            .iter_mut()
            .find(|entry| same_server(entry, &server.host, server.port, &server.username))
        {
            // Replacing rather than appending: a second entry for one triple
            // would show the same server twice in a picker, and the two would
            // drift as only one of them got updated.
            Some(existing) => {
                server.pinned = existing.pinned;
                if server.last_connected_at.is_empty() {
                    server.last_connected_at = std::mem::take(&mut existing.last_connected_at);
                }
                *existing = server;
            }
            None => store.known_sftp_servers.push(server),
        }
    }
    save();
}

/// Moves the entry at `(host, port, username)` to `server`'s address, in place.
///
/// ❗ The same server, so it keeps its STORED pin and `last_connected_at`; every
/// other field is the edit's, like any save. Refused, writing nothing, when
/// another entry already holds the new address: merging two saved servers would
/// drop one's settings without anyone seeing which. `network/server_move.rs` owns
/// what else a move takes along.
pub fn relocate(host: &str, port: u16, username: &str, mut server: KnownSftpServer) -> Relocation<KnownSftpServer> {
    let relocation = {
        let mut store = known().lock_ignore_poison();
        let Some(at) = store
            .known_sftp_servers
            .iter()
            .position(|entry| same_server(entry, host, port, username))
        else {
            return Relocation::NotFound;
        };
        let holder = store
            .known_sftp_servers
            .iter()
            .enumerate()
            .find(|(i, entry)| *i != at && same_server(entry, &server.host, server.port, &server.username));
        if let Some((_, holder)) = holder {
            return Relocation::Taken(holder.clone());
        }
        let previous = store.known_sftp_servers[at].clone();
        server.pinned = previous.pinned;
        server.last_connected_at = previous.last_connected_at.clone();
        store.known_sftp_servers[at] = server;
        Relocation::Moved { previous }
    };
    save();
    relocation
}

/// Moves the pin on `(host, port, username)`, answering whether an entry was
/// there.
///
/// ❗ **Its own writer, ❌ never a read-modify-`remember`.** `remember` preserves
/// the STORED pin on a replace (so a reconnect can't re-pin a server the user
/// unpinned), which makes it the one function that cannot change a pin. This
/// mutates the entry in place under the lock: rebuilding the vec would drop
/// whatever another thread appended between the read and the write.
pub fn set_pinned(host: &str, port: u16, username: &str, pinned: bool) -> bool {
    let moved = {
        let mut store = known().lock_ignore_poison();
        match store
            .known_sftp_servers
            .iter_mut()
            .find(|entry| same_server(entry, host, port, username))
        {
            Some(entry) => {
                entry.pinned = pinned;
                true
            }
            None => false,
        }
    };
    if moved {
        save();
    }
    moved
}

/// Moves the "reconnect automatically" switch on `(host, port, username)`,
/// answering whether an entry was there.
///
/// ❗ **Its own writer, for the same reason as [`set_pinned`]**: a row menu flips
/// one field, and a read-modify-`remember` would write back every other field as
/// it stood at the read, undoing an edit the sheet saved in between. The live
/// volume's copy is the wiring's job (`sftp_volume_wiring::apply_auto_reconnect`).
pub fn set_auto_reconnect(host: &str, port: u16, username: &str, on: bool) -> bool {
    let moved = {
        let mut store = known().lock_ignore_poison();
        match store
            .known_sftp_servers
            .iter_mut()
            .find(|entry| same_server(entry, host, port, username))
        {
            Some(entry) => {
                entry.auto_reconnect = on;
                true
            }
            None => false,
        }
    };
    if moved {
        save();
    }
    moved
}

/// Records which keys `(host, port, username)` signs in with, answering whether an
/// entry was there: what a sign-in picked, once it connected.
///
/// ❗ Its own writer, for the same reason as [`set_auto_reconnect`].
pub fn set_keys(host: &str, port: u16, username: &str, key_file: Option<String>, use_agent: bool) -> bool {
    let moved = {
        let mut store = known().lock_ignore_poison();
        match store
            .known_sftp_servers
            .iter_mut()
            .find(|entry| same_server(entry, host, port, username))
        {
            Some(entry) => {
                entry.key_file = key_file;
                entry.use_agent = use_agent;
                true
            }
            None => false,
        }
    };
    if moved {
        save();
    }
    moved
}

/// Drops the entry for `(host, port, username)`, answering whether one was there.
///
/// ❌ Leaves the secret store and the trusted host key alone: forgetting a server
/// from a list is not the same request as revoking its credential or its
/// identity, and the commands for those two are separate on purpose.
pub fn forget(host: &str, port: u16, username: &str) -> bool {
    let removed = {
        let mut store = known().lock_ignore_poison();
        let before = store.known_sftp_servers.len();
        store
            .known_sftp_servers
            .retain(|entry| !same_server(entry, host, port, username));
        store.known_sftp_servers.len() != before
    };
    if removed {
        save();
    }
    removed
}

#[cfg(test)]
#[path = "sftp_known_servers_test.rs"]
mod sftp_known_servers_test;
