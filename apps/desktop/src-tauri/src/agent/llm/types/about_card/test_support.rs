//! A handed-over card for the tests of everything that carries one.

use cmdr_about::card::{AboutFact, PlannedSection, Section};
use cmdr_about::fact::{AboutTarget, Fact, FactKind, UnknownWhy};
use cmdr_about::payload::Identity;
use cmdr_about::text::ItemText;

use super::{AboutCardPart, HandedCard, HandedItem, HandedTake, ModelTrust, VerdictContents};

/// A file named `name` with a finished take, two answered rows, and nothing pending.
pub(crate) fn handed_file(name: &str) -> AboutCardPart {
    let path = format!("/Volumes/CAM/AVF_INFO/{name}");
    AboutCardPart {
        take_left_out: false,
        facts_for_model: serde_json::json!({ "path": path, "identity": { "value": { "name": name } } }).to_string(),
        card: HandedCard {
            gathered_at: 1_780_000_000,
            utc_offset_secs: 7_200,
            item: HandedItem {
                volume_id: "cam".to_string(),
                path,
                name: ItemText::new(name),
                is_folder: false,
            },
            take: Some(HandedTake {
                text: "A small index file a Sony camera keeps.".to_string(),
                finished: true,
                trust: ModelTrust::Trusted,
                contents: Some(VerdictContents::FirstLines),
            }),
            target: Some(AboutTarget::File),
            sections: vec![
                PlannedSection {
                    section: Section::Origin,
                    kinds: vec![FactKind::Download],
                },
                PlannedSection {
                    section: Section::Nature,
                    kinds: vec![FactKind::Identity],
                },
                PlannedSection {
                    section: Section::Removal,
                    kinds: Vec::new(),
                },
            ],
            volume_note: None,
            facts: vec![
                AboutFact::Identity(Fact::Known(Identity {
                    name: ItemText::new(name),
                    name_hid: None,
                    logical_size: Some(1_024),
                    physical_size: None,
                    created: None,
                    modified: Some(1_772_400_000),
                    hard_links: Some(1),
                    symlink_target: None,
                    mode: None,
                })),
                AboutFact::Download(Fact::unknown(UnknownWhy::NoRecord)),
            ],
        },
    }
}
