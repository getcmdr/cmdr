//! What this module tells the app: which state file started fresh, and that a window has something new
//! to ask for. [`RecoveryHost`] is the whole list.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// What a host hears. Each one looks up what it needs per call, so a host can hand them in before
/// there's an app to send an event through.
#[derive(Clone, Copy)]
pub struct RecoveryHost {
    /// `StateFile` started fresh, once per recovery: the app's security log.
    pub file_recovered: fn(StateFile),
    /// The queue has a recovery to take ([`super::take_queued`]).
    pub recovery_queued: fn(),
    /// [`super::unsaved::unsaved_lists`] answers something new.
    pub unsaved_lists_changed: fn(),
    /// A bug of ours to log as an error: the message.
    pub report_bug: fn(&str),
}

static HOST: OnceLock<RecoveryHost> = OnceLock::new();

/// Hands the host in, once, before anything reads a state file. The first one stays.
pub fn install(host: RecoveryHost) {
    let _ = HOST.set(host);
}

/// Tells the host, if there is one. Without one (a test that doesn't listen) nobody hears it, and
/// the queue and the pending saves keep what there is to ask for.
pub(super) fn tell(what: impl FnOnce(&RecoveryHost)) {
    if let Some(host) = HOST.get() {
        what(host);
    }
}

/// One of Cmdr's own state files in the app data dir. Also crosses IPC in the recovery notice
/// (`crate::state_recovery::StateRecovery`), where it rides the same tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum StateFile {
    /// `settings.json`.
    Settings,
    /// `shortcuts.json`.
    Shortcuts,
    /// `license.json`. The key itself lives in the secret store.
    License,
    /// `app-status.json`: each pane's folder, tabs, and layout.
    AppStatus,
    /// `operation-log.db`, which undo reads.
    OperationLog,
    /// `main.db`, Ask Cmdr's chats.
    ChatHistory,
    /// `favorites.json`.
    Favorites,
    /// The Go to path dialog's recent paths.
    GoToPathHistory,
    /// The search dialog's recent queries.
    SearchHistory,
    /// The Selection dialog's recent selections.
    SelectionHistory,
    /// Saved multi-rename presets.
    MultiRenamePresets,
    /// The multi-rename dialog's last settings.
    MultiRenameLastSettings,
    /// The multi-rename dialog's per-field history.
    MultiRenameFieldHistory,
    /// `sync-presets.json`: Synchronize folders' saved presets.
    SyncPresets,
    /// `sync-last.json`: the Synchronize folders dialog's last settings.
    SyncLastSettings,
    /// `open-with-rules.json`: which app Cmdr opens each extension in.
    OpenWithRules,
    /// `send-to-apps.json`: the apps "Open with" remembers for folders (its "Send to" list).
    SendToApps,
    /// `usage.json`, the days Cmdr was opened on.
    LaunchDays,
    /// `s3_known_places.json`: saved S3 accounts and bucket places.
    S3Places,
    /// `nfs_known_places.json`: saved NFS servers and export places.
    NfsPlaces,
    /// `known-sftp-servers.json`.
    SftpServers,
    /// `webdav_known_servers.json`.
    WebdavServers,
    /// `known-shares.json`: saved SMB shares and each server's last sign-in.
    SmbShares,
    /// `manual-servers.json`: SMB servers added by address.
    SmbServers,
    /// `known-sftp-hosts.json`: the SSH host keys the person approved.
    SftpHostKeys,
    /// `smb-link-consents.json`: the other servers the person let SMB links sign in to.
    SmbLinkConsents,
    /// `known-webdav-certificates.json`: the server certificates the person pinned.
    WebdavCertificates,
    /// `ai/ai-state.json`: whether local AI is installed, its server, and a dismissed offer.
    LocalAi,
    /// `credentials.enc`, the saved passwords and keys on a Linux without a keyring.
    Credentials,
}

#[cfg(test)]
pub(super) mod testing {
    use std::cell::RefCell;

    use super::{RecoveryHost, StateFile, install};

    thread_local! {
        static RECOVERED: RefCell<Vec<StateFile>> = const { RefCell::new(Vec::new()) };
    }

    /// What a host heard on this thread.
    pub(crate) struct Told(());

    /// Installs a host that notes each recovery per thread, so parallel tests can't hear each other.
    pub(crate) fn listen() -> Told {
        install(RecoveryHost {
            file_recovered: |file| RECOVERED.with_borrow_mut(|heard| heard.push(file)),
            recovery_queued: || {},
            unsaved_lists_changed: || {},
            report_bug: |_| {},
        });
        RECOVERED.with_borrow_mut(Vec::clear);
        Told(())
    }

    impl Told {
        pub(crate) fn recovered(&self) -> Vec<StateFile> {
            RECOVERED.with_borrow(Clone::clone)
        }
    }
}
