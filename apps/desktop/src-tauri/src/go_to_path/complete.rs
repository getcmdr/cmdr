//! Tab in the dialog's box: what a typed path completes to, from the folders really there.
//!
//! The rules are `cmdr_fs::path_completion`, shared with the browser demo. This reads the one
//! folder they need, through the volume that holds it and under the resolver's one deadline, so a
//! server's or a phone's folder completes as a local one does and a hung drive answers in time.
//! Decisions: `DETAILS.md` § Tab completes a path.

use std::cmp::Ordering;
use std::future::Future;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_fold::Folding;
use cmdr_fs::path_completion::{Candidate, TypedStart};
use cmdr_fs::twin_path;
use cmdr_fs::typed_path::{TypedBy, TypedPathHost, TypedPathRefusal};
use cmdr_fs::typed_path_host::AppHost;
use cmdr_fs::volume::VolumeError;
use tokio_util::sync::CancellationToken;

use super::{CompletionAsk, PathCompletion};

/// One question of the dialog's.
pub struct Asked {
    /// The box's text, as typed.
    pub input: String,
    /// The focused pane's folder.
    pub base_dir: String,
    pub ask: CompletionAsk,
    /// Names the question for [`Completions::stop`].
    pub question: String,
}

/// The newest question, and the folder its list came from. One for the app, which has one dialog.
#[derive(Default)]
pub struct Completions(Mutex<Held>);

#[derive(Default)]
struct Held {
    newest: Option<(String, CancellationToken)>,
    /// ❗ Only while a list is up: letters narrow it from memory, since a phone or a server would
    /// list the whole folder again for each. Tab always reads anew.
    listed: Option<Arc<FolderRead>>,
}

/// The folders in one place, as one Tab found them.
struct FolderRead {
    /// Which text it was read for, and from which pane folder.
    place: (String, String),
    folders: Vec<Candidate>,
    folding: Folding,
}

/// Why a folder has nothing to complete from.
enum Unread {
    /// There's no such folder, or it can't be read.
    Nothing,
    /// The drive didn't say in time.
    InTime,
}

impl From<VolumeError> for Unread {
    fn from(error: VolumeError) -> Self {
        match error {
            VolumeError::ConnectionTimeout(_) | VolumeError::Cancelled(_) => Self::InTime,
            _ => Self::Nothing,
        }
    }
}

impl Completions {
    /// Answers `asked` over `host`. A newer question or [`Self::stop`] ends it at once.
    ///
    /// `folding_of` says how the drive holding a folder compares names, `order` how the panes sort them.
    pub async fn answer<F>(
        &self,
        asked: Asked,
        host: &AppHost,
        folding_of: impl FnOnce(String) -> F,
        order: impl Fn(&str, &str) -> Ordering,
    ) -> PathCompletion
    where
        F: Future<Output = Folding> + Send + 'static,
    {
        let stopped = CancellationToken::new();
        let listed = {
            let mut held = self.0.lock_ignore_poison();
            if let Some((_, older)) = held.newest.replace((asked.question.clone(), stopped.clone())) {
                older.cancel();
            }
            held.listed.clone()
        };
        let Some(typed) = TypedStart::of(&asked.input, host.flavor()) else {
            return PathCompletion::Nothing;
        };
        if let Some(answer) = typed.place(asked.ask) {
            return answer;
        }
        let place = (typed.folder().to_owned(), asked.base_dir);
        let in_memory = listed.filter(|read| asked.ask == CompletionAsk::Narrow && read.place == place);
        let read = match in_memory {
            Some(read) => read,
            None => {
                let read = tokio::select! {
                    biased;
                    () = stopped.cancelled() => Err(Unread::InTime),
                    read = read_folder(place, host, folding_of, &stopped) => read,
                };
                match read {
                    Ok(read) => Arc::new(read),
                    Err(Unread::Nothing) => return PathCompletion::Nothing,
                    Err(Unread::InTime) => {
                        // What still runs has nobody listening any more.
                        stopped.cancel();
                        return PathCompletion::NoAnswer;
                    }
                }
            }
        };
        let answer = typed.complete(asked.ask, &read.folders, read.folding, order);
        let mut held = self.0.lock_ignore_poison();
        if held
            .newest
            .as_ref()
            .is_some_and(|(newest, _)| *newest == asked.question)
        {
            held.listed = matches!(answer, PathCompletion::Several { .. }).then_some(read);
        }
        answer
    }

    /// Nobody waits for `question` any more, or its list is gone. An older one than the newest is a
    /// no-op: the newest already ended it.
    pub fn stop(&self, question: &str) {
        let mut held = self.0.lock_ignore_poison();
        if held.newest.as_ref().is_some_and(|(newest, _)| newest == question) {
            if let Some((_, stopped)) = held.newest.take() {
                stopped.cancel();
            }
            held.listed = None;
        }
    }
}

/// Lists the folder `place` names, within what's left of `host`'s deadline.
async fn read_folder<F>(
    place: (String, String),
    host: &AppHost,
    folding_of: impl FnOnce(String) -> F,
    stopped: &CancellationToken,
) -> Result<FolderRead, Unread>
where
    F: Future<Output = Folding> + Send + 'static,
{
    let base = super::pane_folder(&place.1);
    let folder = match host.resolve_typed(&place.0, base.as_deref(), TypedBy::Person).await {
        Ok(typed) => typed.path,
        Err(TypedPathRefusal::Unanswered(why)) => return Err(why.into()),
        Err(_) => return Err(Unread::Nothing),
    };
    let volume = host.volume(&folder)?;
    let folding = folding_of(folder.wire().into_owned());
    let (at, cancel) = (folder.clone(), stopped.clone());
    let (entries, folding) = host
        .within(async move {
            // ❗ Not `list_directory_for_pane`: Tab must never dial a server or ask for a password.
            let listing = volume.list_directory_with_cancel(&at, None, Some(&cancel));
            let (entries, folding) = tokio::join!(listing, folding);
            Ok((entries?, folding))
        })
        .await?;
    let folders = entries.iter().filter(|entry| entry.is_directory).filter_map(|entry| {
        let path = row_under(&folder, &entry.path)?;
        let name = entry.name.shown().into_owned();
        Some(Candidate { name, path })
    });
    Ok(FolderRead {
        folders: folders.collect(),
        folding,
        place,
    })
}

/// Where the folder listed as `row` is. ❗ A phone's rows over MTP count from its storage (`/DCIM`), so
/// only the name is taken, and the pick before it that tells same-named siblings apart
/// (`cmdr_fs::twin_path`).
fn row_under(folder: &AppPath, row: &AppPath) -> Option<AppPathBuf> {
    let name = row.file_name()?;
    let Some(id) = twin_path::own_pick_app(row) else {
        return folder.join(name).ok();
    };
    let pick = twin_path::pick_segment(id);
    folder
        .join(AppName::from_app_spelling(&pick).ok()?)
        .ok()?
        .join(name)
        .ok()
}

#[cfg(test)]
#[path = "complete_test.rs"]
mod tests;
