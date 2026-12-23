//! A new file, at a name nothing may already hold (`create_file`, and a
//! streamed write in [`WriteMode::CreateNew`]). ❗ Nothing here may empty or
//! replace what's at that name, on any server.
//!
//! ❌ **No `PUT` goes to the name itself on `If-None-Match: *`'s word alone.**
//! nginx's DAV module and rclone ignore it, answer 204 or 201, and the old
//! content is gone. So the bytes go to a sibling only this call knows, and a
//! `MOVE` with `Overwrite: F` gives them the name, which both of those honor.
//!
//! ❗ **`Overwrite: F` is trusted once the server has shown it, folder by
//! folder**: a MOVE of one empty scratch file onto another has to be refused
//! with 412 first. A server that performs that MOVE would replace a person's file
//! the same way, so there the write is refused ([`VolumeError::NoOverwriteGuard`]).
//!
//! Where MOVE isn't to be had (an account that may only add files, a server
//! without it), a `PUT` under `If-None-Match: *` onto a scratch file is asked the
//! same, and once THAT is refused with 412, `create_file` may use it on the name. A
//! Nextcloud, which honors it, goes that way unasked: a share may let an account add
//! files and neither move nor delete them. `DETAILS.md` § "A new file never replaces
//! one".
//!
//! [`WriteMode::CreateNew`]: cmdr_fs::volume::WriteMode::CreateNew

use std::collections::HashMap;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::staging::{StagingClaim, temp_sibling_name};
use cmdr_fs::volume::VolumeError;
use cmdr_fs::volume::patching::patch_created;
use reqwest::header::{CONTENT_LENGTH, IF_NONE_MATCH};
use reqwest::{Method, StatusCode};

use super::WebdavVolume;
use super::paths::child_of;
use crate::errors::{Attempted, map_refusal, map_transport_error};
use crate::transport::{MUTATION_BUDGET, WebdavClient, method};

/// A scratch name nothing else will pick, beside `remote`, kept out of this
/// app's listings and reaps for as long as this lives. Its name plus the marker
/// every leftover sweep recognizes and a UUID, shortened to fit the server's name
/// limit (`cmdr_fs::staging::names`).
pub(super) struct Sibling {
    pub(super) remote: String,
    _held: StagingClaim,
}

impl Sibling {
    pub(super) fn of(remote: &str) -> Self {
        let (folder, name) = split(remote);
        let name = temp_sibling_name(name);
        Self {
            remote: child_of(folder, &name),
            _held: StagingClaim::new(name, None),
        }
    }
}

fn split(remote: &str) -> (&str, &str) {
    remote.rsplit_once('/').unwrap_or(("", remote))
}

/// What keeps a new file off a taken name in one folder, as the server showed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Guard {
    /// A MOVE with `Overwrite: F` is refused with 412.
    Overwrite,
    /// A `PUT` under `If-None-Match: *` is, and MOVE isn't to be had: an account that
    /// may add files and not move them, or a server without MOVE.
    IfNoneMatch,
    /// Neither, so nothing new goes there.
    Nothing,
}

/// The [`Guard`]s the server has shown, by folder: one URL space can be served by
/// several backends. Per connection, so every connect asks afresh.
#[derive(Default)]
pub(super) struct OverwriteGuards(std::sync::Mutex<HashMap<String, Guard>>);

impl OverwriteGuards {
    fn shown_in(&self, folder: &str) -> Option<Guard> {
        self.0.lock_ignore_poison().get(folder).copied()
    }

    fn note(&self, folder: &str, guard: Guard) {
        self.0.lock_ignore_poison().insert(folder.to_string(), guard);
    }

    /// What `folder` showed turned out not to hold any more: the next new file asks.
    fn forget_in(&self, folder: &str) {
        self.0.lock_ignore_poison().remove(folder);
    }

    pub(super) fn forget(&self) {
        self.0.lock_ignore_poison().clear();
    }
}

impl WebdavVolume {
    /// A file holding `content`, on a name nothing holds.
    pub(super) async fn create_file_impl(&self, path: &AppPath, content: &[u8]) -> Result<(), VolumeError> {
        let remote = self.to_remote_path(path)?;
        let client = self.clone_client().await?;
        let put = |target: &str| {
            client
                .request(Method::PUT, client.url_for(target, false))
                .timeout(MUTATION_BUDGET)
        };
        // ❗ A Nextcloud's answer is known (`nextcloud_test.rs` pins it), so it gets no
        // look and no question.
        let guard = if self.keeps_dates() {
            Guard::IfNoneMatch
        } else {
            self.look_and_ask(&client, &remote).await?
        };
        match guard {
            Guard::IfNoneMatch => {
                let request = put(&remote).header(IF_NONE_MATCH, "*").body(content.to_vec());
                self.send(&client, request, &remote, Attempted::TakingAName).await?;
            }
            Guard::Overwrite => {
                let temp = Sibling::of(&remote);
                let request = put(&temp.remote)
                    // ❗ Named even when it's 0, which `reqwest` leaves out: nginx answers
                    // a `PUT` without one 500.
                    .header(CONTENT_LENGTH, content.len())
                    .body(content.to_vec());
                if let Err(e) = self.send(&client, request, &remote, Attempted::Reaching).await {
                    self.remove_best_effort(&temp.remote).await;
                    return Err(e);
                }
                self.land_new(&client, &temp, &remote).await?;
            }
            Guard::Nothing => return Err(VolumeError::NoOverwriteGuard(remote)),
        }
        patch_created(self, path).await;
        Ok(())
    }

    /// `Ok` when `remote` is free and [`Self::land_new`] can't replace what lands
    /// there from now on. ❗ Before the bytes go up, so neither a taken name nor a
    /// server that can't promise costs an upload.
    ///
    /// ❌ [`Guard::IfNoneMatch`] isn't enough for a streamed file: one cut off half-way
    /// leaves a partial at the name, with nothing to say whose it is.
    pub(super) async fn expect_free(&self, client: &WebdavClient, remote: &str) -> Result<(), VolumeError> {
        match self.look_and_ask(client, remote).await? {
            Guard::Overwrite => Ok(()),
            Guard::IfNoneMatch | Guard::Nothing => Err(VolumeError::NoOverwriteGuard(remote.to_string())),
        }
    }

    /// What will keep `remote`, a name nothing holds right now, from being replaced.
    async fn look_and_ask(&self, client: &WebdavClient, remote: &str) -> Result<Guard, VolumeError> {
        match self.stat(client, remote).await {
            Err(VolumeError::NotFound(_)) => {}
            Ok(_) => return Err(VolumeError::AlreadyExists(remote.to_string())),
            Err(e) => return Err(e),
        }
        // A Nextcloud's is known (`nextcloud_test.rs`), and its trash would keep
        // both scratch files.
        if self.keeps_dates() {
            return Ok(Guard::Overwrite);
        }
        self.guard_in_folder_of(client, remote).await
    }

    /// Whether a MOVE under `Overwrite: F` is known to leave a taken name alone in
    /// `remote`'s folder. ❌ Never asks: a plain "not shown yet" is `false`.
    pub(super) fn is_known_to_refuse_a_taken_name(&self, remote: &str) -> bool {
        let (folder, _) = split(remote);
        self.keeps_dates() || self.inner.overwrite_guards.shown_in(folder) == Some(Guard::Overwrite)
    }

    /// Gives the uploaded `temp` the name `remote`, unless something holds it by
    /// now. ❗ A refusal takes only the temp away.
    pub(super) async fn land_new(
        &self,
        client: &WebdavClient,
        temp: &Sibling,
        remote: &str,
    ) -> Result<(), VolumeError> {
        let request = move_without_replacing(client, &temp.remote, remote);
        let Err(e) = self.send(client, request, remote, Attempted::MovingToAFreeName).await else {
            return Ok(());
        };
        self.remove_best_effort(&temp.remote).await;
        if !matches!(e, VolumeError::AlreadyExists(_)) {
            // It could move files here, and now it can't (or can't say).
            self.inner.overwrite_guards.forget_in(split(remote).0);
        }
        Err(match e {
            VolumeError::NotSupported => VolumeError::NoOverwriteGuard(remote.to_string()),
            e => e,
        })
    }

    /// What keeps a taken name safe in `remote`'s folder, asked with two empty scratch
    /// files the first time.
    ///
    /// ❗ Only a 412 is a yes. Anything that isn't about the question (no permission,
    /// no room, a lost connection) is that failure, and says nothing for next time.
    async fn guard_in_folder_of(&self, client: &WebdavClient, remote: &str) -> Result<Guard, VolumeError> {
        let (folder, _) = split(remote);
        if let Some(guard) = self.inner.overwrite_guards.shown_in(folder) {
            return Ok(guard);
        }
        let (from, onto) = (Sibling::of(remote), Sibling::of(remote));
        let asked = self.ask_for_a_guard(client, &from, &onto, remote).await;
        tokio::join!(
            self.remove_best_effort(&from.remote),
            self.remove_best_effort(&onto.remote)
        );
        let guard = asked?;
        if guard == Guard::Nothing {
            log::warn!(
                target: "volume",
                "WebdavVolume: the server can't promise to leave a taken name alone in {folder}, so no new file goes there",
                folder = LogPrivate::dir_path(folder)
            );
        }
        self.inner.overwrite_guards.note(folder, guard);
        Ok(guard)
    }

    async fn ask_for_a_guard(
        &self,
        client: &WebdavClient,
        from: &Sibling,
        onto: &Sibling,
        remote: &str,
    ) -> Result<Guard, VolumeError> {
        let put_empty = |scratch: &Sibling| {
            client
                .request(Method::PUT, client.url_for(&scratch.remote, false))
                .header(CONTENT_LENGTH, 0)
                .timeout(MUTATION_BUDGET)
        };
        // ❗ Both to their end, so the caller's clean-up never races one of them.
        let (put_from, put_onto) = tokio::join!(
            self.send(client, put_empty(from), remote, Attempted::Reaching),
            self.send(client, put_empty(onto), remote, Attempted::Reaching)
        );
        put_from?;
        put_onto?;
        let status_of = async |request| {
            client
                .send(request)
                .await
                .map_err(|e| map_transport_error(&e, self.volume_id(), remote))
        };
        let moved = status_of(move_without_replacing(client, &from.remote, &onto.remote)).await?;
        match moved.status() {
            StatusCode::PRECONDITION_FAILED => Ok(Guard::Overwrite),
            status if status.is_success() => Ok(Guard::Nothing),
            // No MOVE for this account, or none at all: the other header, on the same
            // two files.
            StatusCode::FORBIDDEN | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED => {
                let again = status_of(put_empty(onto).header(IF_NONE_MATCH, "*")).await?;
                match again.status() {
                    StatusCode::PRECONDITION_FAILED => Ok(Guard::IfNoneMatch),
                    _ if moved.status() == StatusCode::FORBIDDEN => {
                        Err(map_refusal(&moved, remote, Attempted::MovingToAFreeName))
                    }
                    _ => Ok(Guard::Nothing),
                }
            }
            _ => Err(map_refusal(&moved, remote, Attempted::MovingToAFreeName)),
        }
    }
}

/// A MOVE of the file `from` that a server honoring `Overwrite` refuses with 412
/// when something holds `to`.
fn move_without_replacing(client: &WebdavClient, from: &str, to: &str) -> reqwest::RequestBuilder {
    client
        .request(method("MOVE"), client.url_for(from, false))
        .header("Destination", client.url_for(to, false).as_str())
        .header("Overwrite", "F")
        .timeout(MUTATION_BUDGET)
}
