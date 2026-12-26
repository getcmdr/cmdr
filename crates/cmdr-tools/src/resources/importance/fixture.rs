//! A folder-importance index with rows a test chose, for the cells here and the app's.

use std::path::Path;

use cmdr_fs::testing::test_volume_id;
use cmdr_index::importance::testing::{ImportanceWriter, WeightRow, importance_db_path};
use cmdr_index::importance::{FolderSignals, PathClass, SignalSet, Weights};

/// A folder's signals for a scored row that carries a real, explainable breakdown.
pub fn scored_signals(path_class: PathClass, now: u64) -> FolderSignals {
    let mut s = FolderSignals::neutral();
    s.path_class = path_class;
    s.mtime_secs = Some(now); // fresh ⇒ recency contributes
    s.distinct_extension_count = 4;
    s.file_count = 6;
    s
}

/// Write an `importance-{volume_id}.db` under `dir` with the given `(path, signals)`
/// rows at generation 1. Each row's stored score is the scorer's own output for its
/// signals, so `explain`'s recomputed breakdown matches the stored scalar.
pub fn write_db(dir: &Path, volume_id: &str, rows: &[(&str, FolderSignals)], now: u64) {
    let db_path = importance_db_path(dir, &test_volume_id(volume_id));
    let writer = ImportanceWriter::spawn(&db_path, None).expect("spawn writer");
    let weight_rows: Vec<WeightRow> = rows
        .iter()
        .map(|(path, signals)| {
            let score = cmdr_index::importance::score(signals, &SignalSet::all(), &Weights::default(), now);
            WeightRow {
                path: path.to_string(),
                score: score.value(),
                signals_json: serde_json::to_string(signals).expect("serialize signals"),
            }
        })
        .collect();
    writer.write_weights(1, weight_rows).expect("write");
    writer.flush_blocking().expect("flush");
    writer.shutdown();
}
