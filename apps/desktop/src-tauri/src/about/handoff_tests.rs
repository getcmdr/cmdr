//! The handoff over a card played by hand: what it keeps at each moment of a card's life, who
//! gets it, and what of it reaches the model.

use std::sync::Arc;

use cmdr_about::actions::ActionCaps;
use cmdr_about::card::{AboutPlan, PlannedSection, Section, VolumeLimit, VolumeNote};
use cmdr_about::fact::FactKind;
use cmdr_about::payload::{Identity, Importance, ImportanceBand};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::about::event::{
    AboutUpdate, Derived, ModelTrust, VerdictContents, VerdictEnding, VerdictProblem, VerdictUnavailable,
};
use crate::about::session::AboutSink;
use crate::about::tests::Recorder;

const FOLDER: &str = "/Volumes/CAM/AVF_INFO";

/// A card on screen, with the tables it's in.
struct Desk {
    open: OpenCards,
    stash: Stash,
    card: Arc<Watched>,
    token: CancellationToken,
}

impl Desk {
    /// A folder's card, planned and with nothing answered yet.
    fn planned_at(path: &str) -> Self {
        let desk = Self::opened();
        desk.card.set_place(CardPlace {
            volume_id: "cam".to_string(),
            path: path.to_string(),
            gate_reach: GateReach::NamesOnly,
        });
        let plan = AboutPlan {
            target: AboutTarget::Folder,
            sections: vec![
                PlannedSection {
                    section: Section::Nature,
                    kinds: vec![FactKind::Identity],
                },
                PlannedSection {
                    section: Section::Context,
                    kinds: vec![FactKind::Git],
                },
                PlannedSection {
                    section: Section::Use,
                    kinds: vec![FactKind::Importance],
                },
                PlannedSection {
                    section: Section::Removal,
                    kinds: Vec::new(),
                },
            ],
            volume_note: Some(VolumeNote {
                volume: ItemText::new("CAM"),
                limit: VolumeLimit::SomeFacts,
            }),
        };
        let derived = derived(&AboutCard::new(&plan));
        desk.gathers(AboutUpdate::Planned { plan, derived });
        desk
    }

    fn opened() -> Self {
        let sink: Arc<dyn AboutSink> = Arc::new(Recorder::default());
        let card = Arc::new(Watched::new(sink));
        let open = OpenCards::default();
        open.open("card-1", Arc::clone(&card));
        Self {
            open,
            stash: Stash::default(),
            card,
            token: CancellationToken::new(),
        }
    }

    fn gathers(&self, update: AboutUpdate) {
        AboutSink::send(self.card.as_ref(), update);
    }

    fn lands(&self, fact: AboutFact) {
        let derived = derived(&self.card.card());
        self.gathers(AboutUpdate::Fact { fact, derived });
    }

    fn settles(&self) {
        self.lands(identity("AVF_INFO"));
        self.lands(AboutFact::Git(Fact::unknown(UnknownWhy::NoRecord)));
        self.lands(importance());
        self.gathers(AboutUpdate::FactsSettled);
    }

    fn writes(&self, update: AboutUpdate) {
        self.card.send_verdict(&self.token, update);
    }

    fn starts_a_take(&self) {
        self.writes(AboutUpdate::VerdictPlanned {
            trust: ModelTrust::Untested,
        });
        self.writes(AboutUpdate::VerdictGiven {
            contents: VerdictContents::None,
        });
        self.writes(AboutUpdate::VerdictDelta {
            text: "A camera's ".to_string(),
        });
    }

    fn hands_off(&self) -> Option<AboutHandOff> {
        hand_off(&self.open, &self.stash, "card-1")
    }

    async fn sends(&self, id: &str) -> AboutCardPart {
        let claimed = self.stash.claim(id).expect("it's waiting");
        let part = claimed.part().await.expect("a card");
        claimed.spend();
        part
    }
}

/// A stash with one card waiting, and its id, for a test of whoever claims it.
pub(crate) fn a_waiting_card() -> (Stash, String) {
    let desk = Desk::planned_at(FOLDER);
    desk.settles();
    let id = desk.hands_off().expect("a card").handoff_id;
    (desk.stash, id)
}

fn derived(card: &AboutCard) -> Derived {
    Derived {
        headline: cmdr_about::headline::headline(card),
        removal: cmdr_about::removal::consequences(card),
        actions: cmdr_about::actions::actions(card, &ActionCaps::none()),
    }
}

fn identity(name: &str) -> AboutFact {
    AboutFact::Identity(Fact::Known(Identity {
        name: ItemText::new(name),
        name_hid: None,
        logical_size: None,
        physical_size: None,
        created: None,
        modified: Some(1_772_400_000),
        hard_links: None,
        symlink_target: None,
        mode: Some(0o755),
    }))
}

fn importance() -> AboutFact {
    AboutFact::Importance(Fact::Known(Importance {
        band: ImportanceBand::High,
        stale: false,
        reasons: vec!["visitActivity".to_string(), "projectMarker".to_string()],
        reasons_besides_visits: vec!["projectMarker".to_string(), "mtimeRecency".to_string()],
        visits: Some(VISITS),
    }))
}

fn why_of(view: &AboutCardView, kind: FactKind) -> Option<UnknownWhy> {
    match view.facts.iter().find(|fact| fact.kind() == kind)? {
        AboutFact::Identity(fact) => fact.unknown_why(),
        AboutFact::Git(fact) => fact.unknown_why(),
        _ => None,
    }
}

/// Before the settle: what landed stands, and a row still out says it didn't make it, ❌ never
/// "pending", which nothing would ever end.
#[test]
fn a_handoff_before_the_settle_keeps_what_landed() {
    let desk = Desk::planned_at(FOLDER);
    desk.lands(identity("AVF_INFO"));
    let view = desk.hands_off().expect("a card").card;
    assert_eq!(view.item.name, "AVF_INFO");
    assert!(view.item.is_folder);
    assert_eq!(why_of(&view, FactKind::Identity), None);
    assert_eq!(why_of(&view, FactKind::Git), Some(UnknownWhy::TimedOut));
    assert_eq!(view.facts.len(), 3, "one answer per row");
    assert!(view.take.is_none());
}

/// A card that settled long ago is still on screen, and its registry entry is long gone.
#[test]
fn a_handoff_after_the_settle_works_until_the_card_closes() {
    let desk = Desk::planned_at(FOLDER);
    desk.settles();
    let before = desk.hands_off().expect("a card");
    desk.token.cancel();
    desk.open.close("card-1");
    assert!(desk.hands_off().is_none(), "a closed card has nothing to hand off");
    assert!(
        desk.stash.claim(&before.handoff_id).is_some(),
        "the handoff outlives the card it came from"
    );
}

#[test]
fn a_card_with_no_plan_hands_off_nothing() {
    let desk = Desk::opened();
    assert!(desk.hands_off().is_none());
    assert!(hand_off(&desk.open, &desk.stash, "another-card").is_none());
}

#[test]
fn a_take_is_kept_as_far_as_it_got() {
    let desk = Desk::planned_at(FOLDER);
    desk.settles();
    desk.writes(AboutUpdate::VerdictPlanned {
        trust: ModelTrust::Untested,
    });
    assert!(desk.hands_off().expect("a card").card.take.is_none(), "no word yet");

    desk.starts_a_take();
    let partial = desk.hands_off().expect("a card").card.take.expect("a take");
    assert_eq!((partial.text.as_str(), partial.finished), ("A camera's ", false));
    assert_eq!(
        (partial.trust, partial.contents),
        (ModelTrust::Untested, Some(VerdictContents::None))
    );

    desk.writes(AboutUpdate::VerdictDelta {
        text: "index.".to_string(),
    });
    let ends = |ending| desk.writes(AboutUpdate::VerdictEnd { ending, cost: None });
    let finished = || desk.hands_off().expect("a card").card.take.expect("a take").finished;
    ends(VerdictEnding::Stopped);
    assert!(!finished(), "a stopped take isn't whole");
    ends(VerdictEnding::Failed {
        problem: VerdictProblem::Other,
    });
    assert!(!finished());
    ends(VerdictEnding::Done);
    assert!(finished());

    // The card closed: nothing the model still says joins it.
    desk.token.cancel();
    desk.writes(AboutUpdate::VerdictDelta {
        text: " And more.".to_string(),
    });
    let take = desk.hands_off().expect("a card").card.take.expect("a take");
    assert_eq!(take.text, "A camera's index.");
}

#[test]
fn a_take_from_earlier_is_whole_and_a_refused_one_is_none() {
    let desk = Desk::planned_at(FOLDER);
    desk.writes(AboutUpdate::VerdictPlanned {
        trust: ModelTrust::Trusted,
    });
    desk.writes(AboutUpdate::VerdictFromEarlier {
        contents: VerdictContents::None,
        text: "A camera's index.".to_string(),
    });
    let take = desk.hands_off().expect("a card").card.take.expect("a take");
    assert!(take.finished && take.text == "A camera's index.");

    let refused = Desk::planned_at(FOLDER);
    refused.writes(AboutUpdate::VerdictUnavailable {
        why: VerdictUnavailable::AiOff,
    });
    assert!(refused.hands_off().expect("a card").card.take.is_none());
}

#[test]
fn a_take_past_the_cap_is_cut_and_says_so() {
    let desk = Desk::planned_at(FOLDER);
    desk.starts_a_take();
    desk.writes(AboutUpdate::VerdictDelta {
        text: "é".repeat(MAX_TAKE_CHARS * 2),
    });
    desk.writes(AboutUpdate::VerdictEnd {
        ending: VerdictEnding::Done,
        cost: None,
    });
    let take = desk.hands_off().expect("a card").card.take.expect("a take");
    assert_eq!(take.text.chars().count(), MAX_TAKE_CHARS + 1);
    assert!(take.text.ends_with('…') && !take.finished);
}

#[test]
fn a_volume_that_stopped_answering_still_says_so() {
    let desk = Desk::planned_at(FOLDER);
    desk.gathers(AboutUpdate::VolumeStoppedAnswering);
    let note = desk.hands_off().expect("a card").card.plan.volume_note;
    assert_eq!(note.map(|note| note.limit), Some(VolumeLimit::Unreachable));
}

/// ❗ A refused send drops its claim and the card is still there; an accepted one spends it.
#[tokio::test]
async fn a_refused_send_keeps_the_card_and_an_accepted_one_spends_it() {
    let desk = Desk::planned_at(FOLDER);
    let id = desk.hands_off().expect("a card").handoff_id;
    {
        let claimed = desk.stash.claim(&id).expect("waiting");
        assert!(claimed.part().await.is_some());
        assert!(desk.stash.claim(&id).is_none(), "two sends can't share one card");
    }
    desk.sends(&id).await;
    assert!(desk.stash.claim(&id).is_none(), "spent");
}

#[test]
fn abandoned_handoffs_push_out_the_oldest() {
    let desk = Desk::planned_at(FOLDER);
    let ids: Vec<String> = (0..=MAX_STASHED)
        .map(|_| desk.hands_off().expect("a card").handoff_id)
        .collect();
    assert!(desk.stash.claim(&ids[0]).is_none());
    assert!(ids[1..].iter().all(|id| desk.stash.claim(id).is_some()));
}

/// Too long for a date or a time to hold: the prompt says when its facts were gathered.
const VISITS: u64 = 7_654_321;

/// The person's own card names their visits; nothing that's sent, stored, or drawn in the chat does.
#[tokio::test]
async fn no_visits_reach_the_prompt_the_row_or_the_rail() {
    let desk = Desk::planned_at("/Users/test_user_1/code");
    desk.settles();
    let handed = desk.hands_off().expect("a card");
    let part = desk.sends(&handed.handoff_id).await;
    let view = serde_json::to_string(&handed.card).expect("it serializes");
    let row = serde_json::to_string(&part).expect("it serializes");
    for (place, text) in [("rail", view), ("row", row), ("prompt", part.render())] {
        assert!(
            !text.contains("visitActivity") && !text.contains(&VISITS.to_string()),
            "{place}: {text}"
        );
        assert!(
            text.contains("mtimeRecency"),
            "the other reasons stay in the {place}: {text}"
        );
    }
}

#[tokio::test]
async fn a_protected_item_sends_name_level_facts() {
    let desk = Desk::planned_at("/Users/test_user_1/.ssh");
    desk.settles();
    let id = desk.hands_off().expect("a card").handoff_id;
    let part = desk.sends(&id).await;
    let sent: Value = serde_json::from_str(&part.facts_for_model).expect("JSON");
    assert_eq!(sent["contentsStayHome"], "credentials");
    assert_eq!(sent["identity"]["value"]["name"], "AVF_INFO");
    assert_eq!(sent["importance"], json!({ "state": "unknown", "value": "protected" }));
}

/// ❗ The take was written from what the gate holds back at send, so it stays home with it, and
/// the block says so. The rail and the row keep it.
#[tokio::test]
async fn a_protected_item_keeps_its_take_out_of_the_prompt() {
    let gives = |path: &'static str, contents| async move {
        let desk = Desk::planned_at(path);
        desk.starts_a_take();
        desk.writes(AboutUpdate::VerdictGiven { contents });
        let handed = desk.hands_off().expect("a card");
        let part = desk.sends(&handed.handoff_id).await;
        assert_eq!(part.card.take.as_ref().expect("the row keeps it").text, "A camera's ");
        assert!(handed.card.take.is_some(), "the rail keeps it");
        part.render()
    };
    for contents in [VerdictContents::FirstLines, VerdictContents::None] {
        let prompt = gives("/Users/test_user_1/.ssh", contents).await;
        assert!(!prompt.contains("A camera's"), "{contents:?}: {prompt}");
        assert!(prompt.contains("AI take: left out"), "{prompt}");
    }
    // Written under the same gate, from the same name-level facts.
    let already_limited = gives("/Users/test_user_1/.ssh", VerdictContents::Protected).await;
    assert!(already_limited.contains("A camera's") && !already_limited.contains("left out"));
    assert!(gives(FOLDER, VerdictContents::FirstLines).await.contains("A camera's"));
}

/// Whole rows go, biggest first, and are named; what the item is stays.
#[test]
fn a_projection_past_its_cap_drops_whole_rows_and_names_them() {
    let facts = json!({
        "path": "/Volumes/CAM", "identity": { "state": "pending" },
        "appData": "x".repeat(900), "folderDigest": "y".repeat(700), "git": "z".repeat(100),
    });
    let text = bounded(facts.clone(), 400);
    assert!(text.len() <= 400);
    let kept: Value = serde_json::from_str(&text).expect("still JSON");
    assert_eq!(kept["rowsLeftOut"], json!(["appData", "folderDigest"]));
    assert_eq!((&kept["path"], &kept["git"]), (&facts["path"], &facts["git"]));
    assert_eq!(bounded(facts.clone(), 4_000), facts.to_string());
}

/// The real `start` and its commands: an open card hands off after it settled (its registry
/// entry is done by then), and once closed it doesn't.
#[tokio::test]
async fn an_open_card_hands_off_until_its_cancel() {
    use crate::about::commands::{about_cancel, about_hand_off, start};
    crate::test_support::ensure_scratch_root_volume();
    let dir = crate::test_support::TestDir::new("about-hand-off");
    let folder = dir.as_ref().join("notes");
    std::fs::create_dir(&folder).expect("make the fixture");
    let path = crate::test_support::native_app_path(&folder).wire().into_owned();
    let sent = Arc::new(Mutex::new(String::new()));
    let kept = Arc::clone(&sent);
    let channel = tauri::ipc::Channel::new(move |body| {
        if let tauri::ipc::InvokeResponseBody::Json(json) = body {
            kept.lock_ignore_poison().push_str(&json);
        }
        Ok(())
    });
    let id = || "about-test-hand-off".to_string();
    assert!(about_hand_off(id()).is_none(), "no such card yet");
    start(
        crate::about::event::AboutRequest {
            request_id: id(),
            path: path.clone(),
            volume_id: None,
            is_directory: Some(true),
        },
        channel,
        || Err(VerdictUnavailable::AiOff),
        || true,
    );
    crate::test_support::wait_until_async(crate::about::tests::LONG, "the card to settle", || {
        sent.lock_ignore_poison().contains("\"type\":\"factsSettled\"")
    })
    .await;
    let handed = about_hand_off(id()).expect("the card is open");
    assert_eq!(
        (handed.card.item.name.as_str(), handed.card.item.is_folder),
        ("notes", true)
    );
    assert_eq!(handed.card.item.path, path);
    about_cancel(id());
    assert!(about_hand_off(id()).is_none(), "closed");
}
