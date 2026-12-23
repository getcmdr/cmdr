//! What a clash's prompt says about comparing its two files: where they are, how
//! far the comparison has got, and what it found. A leaf, so the events, the
//! conflict slot, and the comparison all speak it without importing each other.

use serde::{Deserialize, Serialize};

use super::{ConflictId, TransferRole};

/// The volumes a clash's two files are on, by id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct CompareVolumes {
    pub source: String,
    pub destination: String,
}

/// What comparing a clash's two files found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub enum ConflictCompareVerdict {
    /// Every byte matched. Where Cmdr could tell, so do the tags and other
    /// metadata; where it couldn't, nothing is claimed about them.
    Same,
    /// Every byte matched, and the Finder tags are all that differs.
    SameExceptTags,
    /// Every byte matched, and metadata other than the tags differs (a comment,
    /// a custom icon, an app's own attribute). The tags may differ too.
    SameExceptMetadata,
    /// A byte or the length differs.
    Differs,
    /// This side couldn't be read, so nothing is known about the bytes. ❌
    /// Never read as "differs".
    Unreadable { side: TransferRole },
}

/// `write-conflict-compare-progress`: how far comparing a clash's two files has
/// got. Throttled, so the last one may not reach `total_bytes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteConflictCompareProgressEvent {
    pub operation_id: String,
    pub conflict_id: ConflictId,
    /// Bytes compared so far, counted once for both files.
    pub bytes_compared: u64,
    /// The size both files share.
    pub total_bytes: u64,
}

/// `write-conflict-compared`: comparing a clash's two files ended. Exactly one
/// per comparison, and none for one the clash's end stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct WriteConflictComparedEvent {
    pub operation_id: String,
    pub conflict_id: ConflictId,
    pub verdict: ConflictCompareVerdict,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words the frontend matches on (`bindings.ts`).
    #[test]
    fn the_wire_words_are_the_frontends() {
        let compared = |verdict| {
            serde_json::to_value(WriteConflictComparedEvent {
                operation_id: "op-1".to_string(),
                conflict_id: ConflictId(3),
                verdict,
            })
            .expect("serializes")
        };
        for (verdict, wire) in [
            (ConflictCompareVerdict::Same, serde_json::json!({ "type": "same" })),
            (
                ConflictCompareVerdict::SameExceptTags,
                serde_json::json!({ "type": "sameExceptTags" }),
            ),
            (
                ConflictCompareVerdict::SameExceptMetadata,
                serde_json::json!({ "type": "sameExceptMetadata" }),
            ),
            (
                ConflictCompareVerdict::Differs,
                serde_json::json!({ "type": "differs" }),
            ),
            (
                ConflictCompareVerdict::Unreadable {
                    side: TransferRole::Source,
                },
                serde_json::json!({ "type": "unreadable", "side": "source" }),
            ),
            (
                ConflictCompareVerdict::Unreadable {
                    side: TransferRole::Destination,
                },
                serde_json::json!({ "type": "unreadable", "side": "destination" }),
            ),
        ] {
            assert_eq!(
                compared(verdict),
                serde_json::json!({ "operationId": "op-1", "conflictId": 3, "verdict": wire })
            );
        }
        assert_eq!(
            serde_json::to_value(WriteConflictCompareProgressEvent {
                operation_id: "op-1".to_string(),
                conflict_id: ConflictId(3),
                bytes_compared: 5,
                total_bytes: 9,
            })
            .expect("serializes"),
            serde_json::json!({ "operationId": "op-1", "conflictId": 3, "bytesCompared": 5, "totalBytes": 9 })
        );
    }
}
