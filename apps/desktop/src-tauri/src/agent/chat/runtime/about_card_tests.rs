//! A thread that opens with a "Tell me about this" card: what its first message sends, stores,
//! and indexes, and what a first turn that stored nothing leaves for the next send.

use super::test_support::*;
use super::unsent_cards::UnsentCards;
use super::*;
use crate::agent::chat::spend_pause::{SpendPause, current_limit, wall_clock};
use crate::agent::llm::types::about_card::test_support::handed_file;
use crate::main_db;
use crate::test_support::TestDir;

fn answer() -> Program {
    Program::Answer {
        chunks: vec!["It lists the clips.".to_string()],
        usage: AgentUsage::default(),
    }
}

/// One send the way [`ChatRuntime::send_message`] runs it, without an app.
async fn send(conn: &Connection, cards: &UnsentCards, id: i64, text: &str, program: Program) -> Vec<Vec<AgentMessage>> {
    let llm = ProgrammableLlm::new(vec![program]);
    let (tx, _rx) = unbounded_channel();
    let about = cards.for_turn(conn, id);
    let mut turn = params(id, Some(text));
    if let Some(card) = &about {
        turn.user = Some(UserTurn::TextAbout { text, card });
    }
    run_turn(&llm, &OkDispatcher, conn, &[], &turn, &tx, &CancellationToken::new()).await;
    cards.settle(conn, id);
    llm.calls_seen()
}

fn cards_in(messages: &[AgentMessage]) -> usize {
    let parts = messages.iter().flat_map(|message| &message.parts);
    parts.filter(|part| matches!(part, AgentPart::AboutCard(_))).count()
}

/// The card leads the first message, before the envelope and the words, and replays as sent.
#[tokio::test]
async fn the_card_opens_the_first_message_and_replays_unchanged() {
    let conn = migrated_conn();
    let id = conversation(&conn);
    let cards = UnsentCards::default();
    cards.hold(id, handed_file("AVF_INFO"));

    let first = send(&conn, &cards, id, "What is it for?", answer()).await;
    assert!(
        matches!(
            first[0][0].parts.as_slice(),
            [AgentPart::AboutCard(_), AgentPart::Envelope(_), AgentPart::Text(_)]
        ),
        "{:?}",
        first[0]
    );
    let second = send(&conn, &cards, id, "Can I delete it?", answer()).await;
    assert_eq!(second[0][0], first[0][0], "the prompt cache holds from the first byte");
    assert_eq!(cards_in(&second[0]), 1, "a later message carries no second copy");
}

/// ❗ A first turn that stored nothing keeps the card for the next send into its thread: ❌ never
/// a silent send without it.
#[tokio::test]
async fn a_first_turn_that_stored_nothing_leaves_the_card_for_the_retry() {
    let conn = migrated_conn();
    let id = conversation(&conn);
    let cards = UnsentCards::default();
    cards.hold(id, handed_file("AVF_INFO"));

    let refused = Program::FailsToOpen(AgentLlmError::Unavailable);
    send(&conn, &cards, id, "What is it for?", refused).await;
    let retried = send(&conn, &cards, id, "What is it for?", answer()).await;
    assert_eq!(cards_in(&retried[0]), 1);
    assert!(cards.for_turn(&conn, id).is_none(), "stored now, so it's let go");
}

#[test]
fn waiting_cards_stay_bounded() {
    let conn = migrated_conn();
    let cards = UnsentCards::default();
    for id in 0..20 {
        cards.hold(id, handed_file("AVF_INFO"));
    }
    assert!(cards.for_turn(&conn, 0).is_none());
    assert!(cards.for_turn(&conn, 19).is_some());
}

/// A runtime over a real `main.db`, with one thread that was handed a card.
struct Rail {
    app: tauri::App<tauri::test::MockRuntime>,
    runtime: ChatRuntime,
    db: PathBuf,
    id: i64,
    _dir: TestDir,
}

impl Rail {
    fn with_a_card() -> Self {
        let dir = TestDir::new("ask-cmdr-unsent-card");
        let db = dir.as_ref().join("main.db");
        let id = conversation(&main_db::open_write_connection(&db).expect("the store"));
        let runtime = ChatRuntime::new(db.clone());
        runtime.hold_card(id, handed_file("AVF_INFO"));
        Self {
            app: tauri::test::mock_app(),
            runtime,
            db,
            id,
            _dir: dir,
        }
    }

    async fn sends(&self, text: &str) -> Result<Vec<AgentMessage>, AgentStoreError> {
        let llm = ProgrammableLlm::new(vec![answer()]);
        let (tx, _rx) = unbounded_channel();
        let registration = cancel::register_cancel(self.id, cancel::stops_seen());
        let pause = SpendPause {
            limit: current_limit(),
            slot: registration.pause_slot(),
            clock: wall_clock(),
        };
        self.runtime
            .send_message(
                self.app.handle(),
                &llm,
                ProviderTag::Local,
                "fake-model".to_string(),
                TEST_PROMPT_BUDGET,
                TEST_PROMPT_BUDGET,
                crate::agent::llm::CallSettings::default(),
                pause,
                self.id,
                text.to_string(),
                envelope(),
                offset(),
                tx,
                registration.token(),
                registration.run(),
            )
            .await?;
        Ok(llm.calls_seen().remove(0))
    }

    /// The rail's load: how many cards the page shows, and whether one is unsent. `meanwhile`
    /// runs on either side of the page's own read.
    fn loads(&self, before: impl FnOnce(), after: impl FnOnce()) -> (usize, bool) {
        let conn = main_db::open_read_connection(&self.db).expect("the store");
        let read = |conn: &Connection| {
            before();
            let page = store::list_messages(conn, self.id, 50, 0)?;
            after();
            Ok(page)
        };
        let (page, unsent) = self
            .runtime
            .read_with_unsent_card(&conn, self.id, read)
            .expect("it reads");
        let stored = page.iter().filter(|row| match &row.content {
            store::StoredContent::Message { parts, .. } => parts.iter().any(|p| matches!(p, AgentPart::AboutCard(_))),
            store::StoredContent::Event(_) => false,
        });
        (stored.count(), unsent.is_some())
    }

    /// What the first turn does on its first `End`, from its own connection.
    fn stores_the_row(&self) {
        let conn = main_db::open_write_connection(&self.db).expect("the store");
        let parts = [AgentPart::AboutCard(Box::new(handed_file("AVF_INFO")))];
        store::append_message(&conn, self.id, AgentRole::User, &parts, "", None, None, 1).expect("it stores");
    }
}

/// ❗ The first turn is held up before it takes the thread's lock, and a second message gets there
/// first: the card goes with whichever is first, once.
#[tokio::test]
async fn a_second_send_that_overtakes_the_first_carries_the_card() {
    let rail = Rail::with_a_card();
    let overtaking = rail.sends("Never mind, is it safe?").await.expect("sent");
    assert_eq!(cards_in(&overtaking), 1);
    let delayed = rail.sends("What is it for?").await.expect("sent");
    assert_eq!(cards_in(&delayed), 1, "replayed from the first message, not sent twice");
    assert_eq!(delayed[0], overtaking[0]);
}

/// A turn whose store wouldn't open leaves the card with the thread.
#[tokio::test]
async fn a_turn_that_couldnt_open_the_store_leaves_the_card() {
    let mut rail = Rail::with_a_card();
    let db = std::mem::replace(&mut rail.runtime.db_path, rail._dir.as_ref().to_path_buf());
    assert!(rail.sends("What is it for?").await.is_err());
    rail.runtime.db_path = db;
    assert_eq!(cards_in(&rail.sends("And now?").await.expect("sent")), 1);
}

/// ❗ A load shows the card exactly once, wherever the first turn's write falls in it: unsent with
/// no row on the page, or on the page and not unsent.
#[test]
fn a_load_shows_the_card_once_while_the_first_turn_stores_it() {
    let nothing = || {};
    let rail = Rail::with_a_card();
    assert_eq!(
        rail.loads(nothing, nothing),
        (0, true),
        "a thread that stored nothing still shows it"
    );
    assert_eq!(
        rail.loads(nothing, || rail.stores_the_row()),
        (0, true),
        "stored after the page was read"
    );
    assert_eq!(
        rail.loads(nothing, nothing),
        (1, false),
        "stored, though the turn hasn't let go of it"
    );

    let rail = Rail::with_a_card();
    assert_eq!(
        rail.loads(|| rail.stores_the_row(), nothing),
        (1, false),
        "stored before the page was read"
    );
}

/// Searching for the item or for what the take said finds the thread.
#[tokio::test]
async fn the_items_path_and_the_take_are_searchable() {
    let conn = migrated_conn();
    let id = conversation(&conn);
    let cards = UnsentCards::default();
    cards.hold(id, handed_file("AVF_INFO"));
    send(&conn, &cards, id, "What is it for?", answer()).await;
    for wanted in ["AVF_INFO", "Sony", "for"] {
        let hits = store::search_conversations(&conn, wanted, 10, 0).expect("search");
        assert_eq!(hits.len(), 1, "{wanted}");
    }
}

#[test]
fn a_continued_threads_title_is_the_item_then_the_question() {
    let card = handed_file("AVF_INFO");
    assert_eq!(
        thread_title(Some(&card), "\n What is it for?\nAsking for a friend"),
        "AVF_INFO: What is it for?"
    );
    assert_eq!(thread_title(None, "What is it for?"), "What is it for?");
    let long = thread_title(Some(&card), &"long ".repeat(40));
    assert!(long.starts_with("AVF_INFO: long") && long.ends_with('…'));
    assert!(long.chars().count() <= 61, "cut like any other title: {long}");
}
