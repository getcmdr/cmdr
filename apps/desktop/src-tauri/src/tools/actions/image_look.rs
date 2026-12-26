//! `image_facts` with image indexing OFF: Cmdr looks at the first few images now, through the
//! indexing engine (`cmdr_index::ImageLook`), and keeps nothing.
//!
//! - **Bounded**: [`LOOK_MAX`] images per call, the rest reported as a visible cut
//!   (`returned` < `total`, `truncated`), so "help me sort these" works in a call or two and a
//!   200-path call can't become a minutes-long decode run.
//! - **Cancelable**: the turn's Stop ends the batch between images and abandons the one in
//!   flight. A look that outlives [`LOOK_BUDGET`] ends the batch too: its engine thread may be
//!   stuck on a hung mount, and every later image would queue behind it.
//! - **Nothing stored**: the user hasn't opted into indexing, so nothing lands in `media.db`.
//! - **Same egress**: the rows carry the content kinds the indexed path already sends (OCR text
//!   and tags) through the same row shaping, so there's no new disclosure and no
//!   `CLOUD_AI_CONSENT_VERSION` bump.
//! - **Downloads nothing**: an image that's only in the cloud answers `unreadable` with a note saying
//!   why. The engine never opens one (`cmdr_index::media_index`'s one local read).
//! - **Gated before decoding**: every path passes the sensitive-content gate
//!   ([`path_gate_within`]) and the user's image-search exclusions before the engine opens it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::cloud_files::{BytesPlace, DeviceFiles, SystemFiles};
use cmdr_index::media_index::read::ImageFacts;
use tokio_util::sync::CancellationToken;

use super::image_facts::{
    FactsState, FileFacts, ImageFactsResult, MAX_TEXT_CHARS, fill_slot, mark_protected, not_indexed_slots,
};
use crate::security_log::ContentTool;
use crate::tools::read::inspect::Held;
use crate::tools::sensitive::{GateStop, note_refusal, path_gate_within};

/// The most images one call looks at. Sized for a "help me sort these" turn: a dozen photos
/// fit one call, and at a typical well under a second per image the call stays short.
pub(super) const LOOK_MAX: usize = 20;

/// How long one image's look may take. Generous because the first Vision call on a machine
/// loads Apple's models (measured 33.8 s cold on macOS 27.0, `.config/nextest.toml`
/// `vision-model`); warm, a look is well under a second.
const LOOK_BUDGET: Duration = Duration::from_secs(60);

/// How long the sensitive-content gate may take to resolve one path (a hung mount).
const GATE_BUDGET: Duration = Duration::from_secs(5);

/// Why a looked-at row carries nothing: the user excluded its folder from image search.
const EXCLUDED_NOTE: &str =
    "The user excluded this folder from image search, so Cmdr didn't look inside this image. Use its name instead.";

/// Why a looked-at row carries nothing: the image's bytes aren't on this computer.
const ONLINE_ONLY_NOTE: &str = "This image is only in the cloud, so Cmdr didn't look inside it: that would download it. Use its name instead, or ask the user to download it first.";

/// What the model relays about a look: it happened now, nothing was kept, and how to get more.
fn looked_note(truncated: bool) -> String {
    let base = "Image indexing is off, so Cmdr looked at these images just now and kept nothing.";
    if truncated {
        // allowed-pluralize-noun: LOOK_MAX is a constant 20, never one
        format!("{base} It looks at up to {LOOK_MAX} images per call: ask about the rest in another call.")
    } else {
        base.to_string()
    }
}

/// One image's look: what it shows, or `None` when there's nothing to tell. Blocking.
pub(super) type LookFn = Arc<dyn Fn(&Path) -> Option<ImageFacts> + Send + Sync>;

/// Look at the first [`LOOK_MAX`] of `paths` and answer the paged `Ok` shape, every row in
/// request order. Stops early on `cancel` or a look past [`LOOK_BUDGET`], answering the rows
/// it has. `held` is the ground of a caller with a grant.
pub(super) async fn look_now(
    look: LookFn,
    held: Option<Held>,
    paths: Vec<String>,
    cancel: &CancellationToken,
) -> ImageFactsResult {
    let look = match held {
        Some(held) => look_at_whats_held(held, look),
        None => look,
    };
    look_now_in(look, Arc::new(SystemFiles), paths, cancel).await
}

/// `look` for a caller with a grant: at a temp copy of the file in the folder the grant holds, since the engine
/// opens a path for itself, and a path can lead elsewhere by then (`read/inspect/held.rs`).
fn look_at_whats_held(held: Held, look: LookFn) -> LookFn {
    Arc::new(move |native: &Path| {
        if !held.covers(native) {
            return look(native);
        }
        if SystemFiles.place_of(native) == BytesPlace::OnlineOnly {
            // Copying it would download it.
            return None;
        }
        let copy = held.temp_copy(native).ok()?;
        look(copy.path())
    })
}

/// [`look_now`] over `files`, which say why a look came back empty: only a cloud provider can make an
/// online-only file, so a test hands in its own.
async fn look_now_in(
    look: LookFn,
    files: Arc<dyn DeviceFiles>,
    paths: Vec<String>,
    cancel: &CancellationToken,
) -> ImageFactsResult {
    let total = paths.len();
    let mut rows = Vec::new();
    for mut slot in not_indexed_slots(&paths).into_iter().take(LOOK_MAX) {
        if cancel.is_cancelled() {
            break;
        }
        let keep_going = look_one(&look, &files, &mut slot, cancel).await;
        rows.push(slot);
        if !keep_going {
            break;
        }
    }
    for reason in rows.iter().filter_map(|row| row.reason) {
        note_refusal(ContentTool::ImageFacts, reason);
    }
    let fitted = super::fit_to_result_budget(rows);
    let returned = fitted.items.len();
    let truncated = returned < total;
    ImageFactsResult::Ok {
        facts: fitted.items,
        total,
        returned,
        truncated,
        coverage: Vec::new(),
        note: Some(looked_note(truncated)),
    }
}

/// Answer one slot. `false` when the batch must stop: Stop, or an engine that didn't answer.
async fn look_one(
    look: &LookFn,
    files: &Arc<dyn DeviceFiles>,
    slot: &mut FileFacts,
    cancel: &CancellationToken,
) -> bool {
    let path = slot.path.clone();
    let gate = tokio::task::spawn_blocking(move || path_gate_within(&path, GATE_BUDGET)).await;
    match gate {
        Ok(Ok(())) => {}
        Ok(Err(GateStop::Protected(reason))) => {
            mark_protected(slot, reason);
            return true;
        }
        // A path the gate can't place, or a mount that didn't answer: fail closed, no read.
        Ok(Err(GateStop::TimedOut | GateStop::Unresolved)) | Err(_) => {
            slot.state = FactsState::Unreadable;
            return true;
        }
    }
    // The file the app path names on this machine: what the engine opens and the exclusions
    // match. A scheme path (a phone, a server) has none, so there's nothing to look at.
    let Some(native) = cmdr_fs::app_path::app_text::native_plain(&slot.path) else {
        slot.state = FactsState::Unreadable;
        return true;
    };
    if native
        .to_str()
        .is_some_and(cmdr_index::media_index::network::config::is_excluded)
    {
        slot.state = FactsState::Excluded;
        slot.note = Some(EXCLUDED_NOTE);
        return true;
    }

    let look = Arc::clone(look);
    let files = Arc::clone(files);
    let task = tokio::task::spawn_blocking(move || {
        look(&native).ok_or_else(|| files.place_of(&native) == BytesPlace::OnlineOnly)
    });
    let answer = tokio::select! {
        () = cancel.cancelled() => return false,
        answer = tokio::time::timeout(LOOK_BUDGET, task) => answer,
    };
    match answer {
        Ok(Ok(Ok(found))) => {
            fill_slot(slot, found, FactsState::Analyzed, MAX_TEXT_CHARS);
            true
        }
        Ok(Ok(Err(is_online_only))) => {
            slot.state = FactsState::Unreadable;
            slot.note = is_online_only.then_some(ONLINE_ONLY_NOTE);
            true
        }
        Ok(Err(_panicked)) => {
            slot.state = FactsState::Unreadable;
            true
        }
        Err(_elapsed) => {
            log::warn!(target: "agent", "an on-demand image look ran past {LOOK_BUDGET:?}; ending the batch");
            slot.state = FactsState::Unreadable;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_index::media_index::read::ImageTag;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn facts(path: &Path, text: Option<&str>, tags: &[&str]) -> ImageFacts {
        ImageFacts {
            path: path.to_string_lossy().into_owned(),
            indexed: true,
            ocr_text: text.map(str::to_string),
            tags: tags
                .iter()
                .map(|label| ImageTag {
                    label: label.to_string(),
                    score: 0.8,
                })
                .collect(),
        }
    }

    /// A look that answers text for `.jpg` paths and nothing for anything else, counting calls.
    fn scripted(calls: Arc<AtomicUsize>) -> LookFn {
        Arc::new(move |path: &Path| {
            calls.fetch_add(1, Ordering::SeqCst);
            path.extension()
                .is_some_and(|ext| ext == "jpg")
                .then(|| facts(path, Some("TOTAL 42"), &["document"]))
        })
    }

    /// A local file on this host as app text: `/tmp/<rel>` on macOS and Linux, `C:/tmp/<rel>` on
    /// Windows, where `/tmp/...` names no local file, so nothing would be looked at. Windows app
    /// text takes `/`: `C:\tmp\...` is native, which `app_text::parse` refuses.
    fn local(rel: &str) -> String {
        if cfg!(windows) {
            format!("C:/tmp/{rel}")
        } else {
            format!("/tmp/{rel}")
        }
    }

    fn unpack(result: ImageFactsResult) -> (Vec<FileFacts>, usize, usize, bool, Option<String>) {
        let ImageFactsResult::Ok {
            facts,
            total,
            returned,
            truncated,
            note,
            ..
        } = result
        else {
            panic!("expected an ok result");
        };
        (facts, total, returned, truncated, note)
    }

    #[tokio::test]
    async fn a_dozen_photos_are_looked_at_in_one_call() {
        let paths: Vec<String> = (0..12).map(|i| local(&format!("sort-me/photo-{i}.jpg"))).collect();
        let calls = Arc::new(AtomicUsize::new(0));
        let (facts, total, returned, truncated, note) =
            unpack(look_now(scripted(Arc::clone(&calls)), None, paths, &CancellationToken::new()).await);

        assert_eq!((total, returned, truncated), (12, 12, false));
        assert!(facts.iter().all(|row| row.state == FactsState::Analyzed));
        assert_eq!(facts[0].text.as_deref(), Some("TOTAL 42"));
        assert_eq!(facts[0].tags[0].label, "document");
        assert_eq!(facts[0].volume, None, "nothing came from an index");
        assert!(note.expect("a note").contains("kept nothing"));
        assert_eq!(calls.load(Ordering::SeqCst), 12);
    }

    #[tokio::test]
    async fn past_the_cap_the_rest_are_a_visible_cut_and_never_looked_at() {
        let paths: Vec<String> = (0..LOOK_MAX + 5).map(|i| local(&format!("many/p-{i}.jpg"))).collect();
        let calls = Arc::new(AtomicUsize::new(0));
        let (facts, total, returned, truncated, note) =
            unpack(look_now(scripted(Arc::clone(&calls)), None, paths, &CancellationToken::new()).await);

        assert_eq!((total, returned, truncated), (LOOK_MAX + 5, LOOK_MAX, true));
        assert_eq!(
            facts.last().map(|row| row.path.as_str()),
            Some(local("many/p-19.jpg").as_str())
        );
        assert_eq!(calls.load(Ordering::SeqCst), LOOK_MAX, "no decode past the cap");
        assert!(note.expect("a note").contains("ask about the rest"));
    }

    #[tokio::test]
    async fn an_image_the_engine_cant_read_answers_unreadable() {
        let paths = vec![local("x/notes.txt"), local("x/a.jpg")];
        let (facts, ..) = unpack(look_now(scripted(Arc::default()), None, paths, &CancellationToken::new()).await);
        assert_eq!(facts[0].state, FactsState::Unreadable);
        assert_eq!(facts[0].text, None);
        assert_eq!(facts[1].state, FactsState::Analyzed);
    }

    /// The engine opens no image that's only in the cloud, and the row says why it's empty.
    #[tokio::test]
    async fn an_image_only_in_the_cloud_says_so() {
        struct Cloud;
        impl DeviceFiles for Cloud {
            fn place_of(&self, path: &Path) -> BytesPlace {
                if path.extension().is_some_and(|ext| ext == "heic") {
                    BytesPlace::OnlineOnly
                } else {
                    BytesPlace::OnDevice
                }
            }
            fn open(&self, path: &Path) -> std::io::Result<Box<dyn cmdr_fs::cloud_files::DeviceFile>> {
                panic!("asking opened {}", path.display())
            }
        }
        let paths = vec![local("x/cloud.heic"), local("x/broken.png"), local("x/a.jpg")];
        let looked = look_now_in(
            scripted(Arc::default()),
            Arc::new(Cloud),
            paths,
            &CancellationToken::new(),
        )
        .await;
        let (facts, ..) = unpack(looked);
        assert_eq!(facts[0].state, FactsState::Unreadable);
        assert_eq!(facts[0].note, Some(ONLINE_ONLY_NOTE));
        assert_eq!(facts[1].state, FactsState::Unreadable);
        assert_eq!(facts[1].note, None, "a broken file isn't in the cloud");
        assert_eq!(facts[2].state, FactsState::Analyzed);
    }

    /// The sensitive-content gate runs BEFORE the engine opens anything.
    #[tokio::test]
    async fn a_protected_path_is_refused_without_a_look() {
        let calls = Arc::new(AtomicUsize::new(0));
        let paths = vec!["/Users/test_user_1/.ssh/key.jpg".to_string()];
        let (facts, ..) = unpack(look_now(scripted(Arc::clone(&calls)), None, paths, &CancellationToken::new()).await);
        assert_eq!(facts[0].state, FactsState::Protected);
        assert_eq!(facts[0].text, None);
        assert_eq!(calls.load(Ordering::SeqCst), 0, "a protected file is never decoded");
    }

    /// ❗ The engine opens a path for itself, so under a grant it's handed one of Cmdr's own, and nothing at all once
    /// the picture's folder leads out.
    #[cfg(unix)] // swaps a folder for a link
    #[tokio::test]
    async fn a_look_under_a_grant_is_at_a_copy_and_never_at_whats_outside() {
        use crate::tools::grant_rig::{Given, rig};

        let rig = rig("look-held", Given::home(&[]).with_contents());
        for (folder, text) in [("Work/photos", "mine"), ("Documents/photos", "secret")] {
            std::fs::create_dir_all(rig.home(folder)).expect("a folder");
            std::fs::write(rig.home(folder).join("a.jpg"), text).expect("a file");
        }
        let place = rig.home("Work/photos/a.jpg");
        let own = place.clone();
        let look: LookFn = Arc::new(move |path: &Path| {
            assert_ne!(path, own, "the engine gets a path nobody else can swap");
            Some(facts(path, Some(&std::fs::read_to_string(path).expect("a copy")), &[]))
        });
        let asked = async || {
            let held = Some(Held::of(rig.scope()));
            let paths = vec![rig.text("Work/photos/a.jpg")];
            unpack(look_now(Arc::clone(&look), held, paths, &CancellationToken::new()).await).0
        };
        assert_eq!(asked().await[0].text.as_deref(), Some("mine"));

        std::fs::rename(rig.home("Work/photos"), rig.home("Work/moved")).expect("moved away");
        std::os::unix::fs::symlink(rig.home("Documents/photos"), rig.home("Work/photos")).expect("a link");
        let led_out = asked().await;
        assert_eq!((led_out[0].state, &led_out[0].text), (FactsState::Unreadable, &None));
    }

    #[tokio::test]
    async fn recognized_text_holding_a_private_key_refuses_the_row() {
        let look: LookFn = Arc::new(|path: &Path| Some(facts(path, Some("-----BEGIN OPENSSH PRIVATE KEY-----"), &[])));
        let paths = vec![local("shots/shot.png")];
        let (facts, ..) = unpack(look_now(look, None, paths, &CancellationToken::new()).await);
        assert_eq!(facts[0].state, FactsState::Protected);
        assert_eq!(facts[0].text, None);
    }

    #[tokio::test]
    async fn stop_ends_the_batch_before_the_next_image() {
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        // The first look presses Stop, as a user would mid-batch.
        let look: LookFn = Arc::new(move |path: &Path| {
            counted.fetch_add(1, Ordering::SeqCst);
            stop.cancel();
            Some(facts(path, None, &[]))
        });
        let paths: Vec<String> = (0..5).map(|i| local(&format!("stop/p-{i}.jpg"))).collect();
        let (_, total, returned, truncated, _) = unpack(look_now(look, None, paths, &cancel).await);

        assert_eq!(calls.load(Ordering::SeqCst), 1, "nothing after Stop is looked at");
        assert_eq!(total, 5);
        assert!(returned <= 1);
        assert!(truncated);
    }

    #[test]
    fn the_new_states_serialize_as_camel_case_tokens() {
        let mut rows = not_indexed_slots(&["/a.jpg".to_string()]);
        rows[0].state = FactsState::Analyzed;
        assert_eq!(serde_json::to_value(&rows[0]).unwrap()["state"], "analyzed");
        rows[0].state = FactsState::Unreadable;
        assert_eq!(serde_json::to_value(&rows[0]).unwrap()["state"], "unreadable");
        rows[0].state = FactsState::Excluded;
        assert_eq!(serde_json::to_value(&rows[0]).unwrap()["state"], "excluded");
    }
}
