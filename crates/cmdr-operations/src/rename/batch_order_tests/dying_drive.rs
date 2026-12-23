//! A drive on which the app dies, or which goes away, at a rename the test picks.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{ConnectionState, InMemoryVolume, VolumeError};

/// What the drive does at its last rename.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The app dies: nothing answers any more.
    Dies,
    /// The drive is gone: every call is refused until it's back.
    Leaves,
}

#[derive(Debug, Clone, Copy)]
struct Plan {
    /// How many renames are left, the last one included.
    left: usize,
    /// Whether the last one is still made.
    made: bool,
    end: End,
}

pub(super) struct DyingDrive {
    inner: Arc<InMemoryVolume>,
    plan: Mutex<Option<Plan>>,
    gone: Mutex<bool>,
    died: tokio::sync::Notify,
    /// Run as the app dies, before anyone hears of it.
    last_words: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl DyingDrive {
    pub(super) fn over(inner: &Arc<InMemoryVolume>) -> Self {
        Self {
            inner: Arc::clone(inner),
            plan: Mutex::default(),
            gone: Mutex::default(),
            died: tokio::sync::Notify::new(),
            last_words: Mutex::default(),
        }
    }

    /// The app dies at the `at`th rename from now, which is `made` first or not.
    pub(super) fn dies_at(&self, at: usize, made: bool) {
        self.ends_at(at, made, End::Dies);
    }

    /// The drive goes away at the `at`th rename from now, which is `made` first or not. Its
    /// answer is lost either way.
    pub(super) fn leaves_at(&self, at: usize, made: bool) {
        self.ends_at(at, made, End::Leaves);
    }

    fn ends_at(&self, left: usize, made: bool, end: End) {
        *self.plan.lock_ignore_poison() = Some(Plan { left, made, end });
    }

    /// Runs `last_words` the moment the app dies, before anything else can.
    pub(super) fn on_death(&self, last_words: impl FnOnce() + Send + 'static) {
        *self.last_words.lock_ignore_poison() = Some(Box::new(last_words));
    }

    /// Nothing dies on it any more, and it's here again.
    pub(super) fn lives_on(&self) {
        *self.plan.lock_ignore_poison() = None;
        *self.gone.lock_ignore_poison() = false;
    }

    pub(super) async fn died(&self) {
        self.died.notified().await;
    }

    /// Whether it went away.
    pub(super) fn is_gone(&self) -> bool {
        *self.gone.lock_ignore_poison()
    }

    /// The plan, once this rename is the last.
    fn last(&self) -> Option<Plan> {
        let mut plan = self.plan.lock_ignore_poison();
        let plan = plan.as_mut()?;
        plan.left = plan.left.saturating_sub(1);
        (plan.left == 0).then_some(*plan)
    }
}

fn no_answer() -> VolumeError {
    VolumeError::DeviceDisconnected("gone".into())
}

crate::forward_volume_methods!(impl Volume for DyingDrive, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn connection_state(&self) -> Option<ConnectionState> {
        self.is_gone().then_some(ConnectionState::Disconnected)
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            match self.is_gone() {
                true => Err(no_answer()),
                false => self.inner.get_metadata(path).await,
            }
        })
    }

    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if self.is_gone() {
                return Err(no_answer());
            }
            let Some(plan) = self.last() else {
                return self.inner.rename(from, to, force).await;
            };
            if plan.made {
                self.inner.rename(from, to, force).await?;
            }
            if plan.end == End::Leaves {
                *self.gone.lock_ignore_poison() = true;
                return Err(no_answer());
            }
            if let Some(last_words) = self.last_words.lock_ignore_poison().take() {
                last_words();
            }
            self.died.notify_one();
            std::future::pending().await
        })
    }
});
