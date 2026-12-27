//! The payload `AgentPart::AboutCard` carries: the "Tell me about this" card a person took into
//! Ask Cmdr, as plain data. A leaf: the card's own module (`about/handoff.rs`) builds it, and its
//! rendering for the model lives with prompt assembly (`chat/context/about_card.rs`); both depend
//! on this module and never the other way round.
//!
//! ❗ **Stored facts outlive the code that wrote them.** Everything here that a newer or older
//! build might word differently reads back piece by piece: a fact, a row, or a token this build
//! doesn't know is dropped, ❌ never the message or its thread.

use cmdr_about::card::{AboutFact, PlannedSection, Section, VolumeNote};
use cmdr_about::fact::{AboutTarget, FactKind};
use cmdr_about::text::ItemText;
use cmdr_fs::volume::VolumeId;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// How far the card can trust the model that writes its AI take, decided once from the
/// provider and model id (`verdict::gate::model_trust`). Every model writes; the card
/// warns on the two tiers below `Trusted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ModelTrust {
    /// A model David picked as trusted for this (the eval measured Sonnet 5.5 and Opus
    /// 5.5; the rest of the list is his call). No warning.
    Trusted,
    /// This model, or one like it, was tested for this and its takes were often wrong
    /// (the Haiku family, the bundled local model). A red warning.
    OftenWrong,
    /// Nobody tested this model for this. A yellow warning.
    Untested,
}

/// What of the item's contents rides with the facts to the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum VerdictContents {
    /// The facts only: a folder (its digest is the look inside), an item on a
    /// volume Cmdr doesn't read bytes from, or a file whose contents gave nothing.
    None,
    /// The first lines of a text file.
    FirstLines,
    /// A PDF's title and first page.
    FirstPage,
    /// The names of an archive's first entries.
    EntryNames,
    /// A spreadsheet's sheet names and the first rows of one sheet.
    SheetRows,
    /// A photo's camera details, ❌ never its location.
    CameraDetails,
    /// The item is somewhere Cmdr keeps contents home (credentials, a browser
    /// profile, mail): name-level facts only, and nothing from inside.
    Protected,
}

/// The card as an Ask Cmdr message carries it: what the rail draws, and the one string of its
/// facts the model reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AboutCardPart {
    /// What the person took along, for the rail and the search index.
    pub card: HandedCard,
    /// The facts as the model reads them: `about::model::for_agent`'s projection as JSON, written
    /// once at send. A string, so every replay sends the same bytes whatever the projection's
    /// types become.
    pub facts_for_model: String,
    /// The sensitive gate held the item back at send, so the model isn't given the take: it was
    /// written from more than the name-level facts that went. The rail still shows it.
    #[serde(default)]
    pub take_left_out: bool,
}

/// A card as it stood when the person pressed "Continue in Ask Cmdr".
///
/// ❌ Nothing here says how often the person opened the folder: no agent gets that
/// (`docs/security.md` § Folder-importance visit signal).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandedCard {
    /// When Cmdr gathered the facts, in unix seconds.
    pub gathered_at: i64,
    /// This machine's UTC offset then, so the model reads the same local time on every replay.
    pub utc_offset_secs: i32,
    pub item: HandedItem,
    /// The AI take. `None`: the card had none (AI off, refused, or nothing written yet).
    #[serde(default, deserialize_with = "readable")]
    pub take: Option<HandedTake>,
    /// What the card is about. `None`: a build this one doesn't know wrote it.
    #[serde(default, deserialize_with = "readable")]
    pub target: Option<AboutTarget>,
    /// The card's rows, by section, in display order.
    #[serde(default, deserialize_with = "readable_sections")]
    pub sections: Vec<PlannedSection>,
    #[serde(default, deserialize_with = "readable")]
    pub volume_note: Option<VolumeNote>,
    /// One answer per row, none of them still pending.
    #[serde(default, deserialize_with = "each_readable")]
    pub facts: Vec<AboutFact>,
}

/// The item the card is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandedItem {
    #[serde(with = "cmdr_fs::volume::stored_volume_id")]
    pub volume_id: VolumeId,
    /// Exactly as the volume has it: for navigating there and for `about_item`.
    pub path: String,
    pub name: ItemText,
    pub is_folder: bool,
}

/// The card's AI take, in whatever state it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandedTake {
    /// Plain text a model wrote. ❌ Never Markdown or markup.
    pub text: String,
    /// Whether the model got to its end. `false`: stopped, cut off, or still writing.
    pub finished: bool,
    #[serde(default = "untested", deserialize_with = "trust_or_untested")]
    pub trust: ModelTrust,
    /// What of the item the take was given. `None`: a build this one doesn't know wrote it.
    #[serde(default, deserialize_with = "readable")]
    pub contents: Option<VerdictContents>,
}

impl AboutCardPart {
    /// The message's share of the search index: where the item is, and what the take said.
    pub(crate) fn search_text(&self) -> String {
        let take = self.card.take.as_ref().map_or("", |take| take.text.as_str());
        format!("{} {take}", self.card.item.path).trim_end().to_string()
    }
}

fn untested() -> ModelTrust {
    ModelTrust::Untested
}

/// A tier this build doesn't know warns, like any model nobody tested.
fn trust_or_untested<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ModelTrust, D::Error> {
    Ok(readable(deserializer)?.unwrap_or_else(untested))
}

/// The value, or `None` when this build can't read it.
fn readable<'de, D: Deserializer<'de>, T: DeserializeOwned>(deserializer: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).ok())
}

/// Every element this build can read, the others dropped.
fn each_readable<'de, D: Deserializer<'de>, T: DeserializeOwned>(deserializer: D) -> Result<Vec<T>, D::Error> {
    Ok(readable_items(Value::deserialize(deserializer)?))
}

/// The sections this build knows, each with the rows it knows.
fn readable_sections<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<PlannedSection>, D::Error> {
    #[derive(Deserialize)]
    struct Stored {
        section: Section,
        kinds: Value,
    }
    Ok(readable_items::<Stored>(Value::deserialize(deserializer)?)
        .into_iter()
        .map(|stored| PlannedSection {
            section: stored.section,
            kinds: readable_items::<FactKind>(stored.kinds),
        })
        .collect())
}

fn readable_items<T: DeserializeOwned>(list: Value) -> Vec<T> {
    match list {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests {
    use super::test_support::handed_file;
    use super::*;
    use serde_json::json;

    #[test]
    fn a_stored_card_reads_back_as_it_was_written() {
        let part = handed_file("AVF_INFO");
        let stored = serde_json::to_string(&part).expect("it serializes");
        assert_eq!(serde_json::from_str::<AboutCardPart>(&stored).expect("it reads"), part);
    }

    /// ❗ A row a newer build wrote loses only what this one can't read.
    #[test]
    fn what_this_build_cant_read_is_dropped_alone() {
        let part = handed_file("AVF_INFO");
        let mut stored = serde_json::to_value(&part).expect("it serializes");
        let card = &mut stored["card"];
        let facts = card["facts"].as_array_mut().expect("the facts");
        facts.push(json!({ "kind": "horoscope", "fact": { "state": "known", "value": {} } }));
        facts.push(json!({ "kind": "lastOpened", "fact": { "state": "unknown", "value": { "why": "aNewReason" } } }));
        let sections = card["sections"].as_array_mut().expect("the sections");
        sections.push(json!({ "section": "stars", "kinds": ["horoscope"] }));
        sections[0]["kinds"]
            .as_array_mut()
            .expect("its rows")
            .push(json!("horoscope"));
        card["target"] = json!("hologram");
        card["volume_note"] = json!({ "volume": "Naspolya", "limit": "aNewLimit" });
        card["take"]["trust"] = json!("aNewTier");
        card["take"]["contents"] = json!("aNewLook");

        let read: AboutCardPart = serde_json::from_value(stored).expect("the message still reads");
        assert_eq!(read.card.facts, part.card.facts);
        assert_eq!(read.card.sections, part.card.sections);
        assert_eq!((read.card.target, read.card.volume_note), (None, None));
        let take = read.card.take.expect("the take stands");
        assert_eq!((take.trust, take.contents), (ModelTrust::Untested, None));
        assert_eq!(read.facts_for_model, part.facts_for_model);
    }

    #[test]
    fn the_index_gets_the_path_and_the_take() {
        let mut part = handed_file("AVF_INFO");
        assert_eq!(
            part.search_text(),
            "/Volumes/CAM/AVF_INFO/AVF_INFO A small index file a Sony camera keeps."
        );
        part.card.take = None;
        assert_eq!(part.search_text(), "/Volumes/CAM/AVF_INFO/AVF_INFO");
    }
}
