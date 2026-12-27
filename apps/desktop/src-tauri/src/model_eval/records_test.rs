//! A results folder: JSON lines written as they come, so an interrupted run keeps what it finished and a rerun into the
//! same folder does only the rest.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// One try at a job, as a results file holds it.
pub(crate) trait Attempt {
    /// The job's key: two tries at one job share it.
    fn key(&self) -> String;
    /// It ended without a result, so a rerun tries again.
    fn failed(&self) -> bool;
}

/// An append-only JSON-lines file, written one record at a time so an interrupted run
/// keeps what it finished and a rerun skips it.
pub(crate) struct Lines {
    file: Mutex<std::fs::File>,
}

impl Lines {
    pub(crate) fn open(path: &Path) -> Self {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("open the results file");
        Self { file: Mutex::new(file) }
    }

    pub(crate) fn push<T: Serialize>(&self, record: &T) {
        let line = serde_json::to_string(record).expect("a record serializes");
        let mut file = self
            .file
            .lock()
            .expect("results file lock poisoned: a writer panicked mid-line");
        writeln!(file, "{line}").expect("write a result");
    }
}

pub(crate) fn read_lines<T: for<'de> Deserialize<'de>>(path: &Path) -> Vec<T> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("a results line parses"))
        .collect()
}

/// The jobs already on disk that got a result, by key.
pub(crate) fn done_keys<T: Attempt>(attempts: &[T]) -> HashSet<String> {
    let done = attempts.iter().filter(|attempt| !attempt.failed());
    done.map(Attempt::key).collect()
}

/// The last attempt per key, by key (a rerun after a failure appends a newer one). A failure never replaces a result.
pub(crate) fn latest<T: Attempt>(attempts: Vec<T>) -> Vec<T> {
    let mut by_key: BTreeMap<String, T> = BTreeMap::new();
    for attempt in attempts {
        let replace = by_key
            .get(&attempt.key())
            .is_none_or(|old| old.failed() || !attempt.failed());
        if replace {
            by_key.insert(attempt.key(), attempt);
        }
    }
    by_key.into_values().collect()
}

/// The output folder: what the env var `name` says, else `fallback` under the system temp folder.
pub(crate) fn out_dir(name: &str, fallback: &str) -> PathBuf {
    let dir = crate::native_text::env_path(name)
        // allowed-fixed-temp-dir: the results must outlive the test process (they're read, resumed, and rerun into)
        .unwrap_or_else(|| std::env::temp_dir().join(fallback));
    std::fs::create_dir_all(&dir).expect("make the output folder");
    dir
}

/// A comma-separated env list, parsed, or `default`.
pub(crate) fn env_list<T>(name: &str, parse: fn(&str) -> Option<T>, default: Vec<T>) -> Vec<T> {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => value
            .split(',')
            .map(|word| parse(word).unwrap_or_else(|| panic!("{name}: unknown entry `{word}`")))
            .collect(),
        _ => default,
    }
}

/// An env number, or `None` when it's unset or isn't one.
pub(crate) fn env_number<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok().and_then(|value| value.parse().ok())
}

mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Tried {
        job: String,
        result: Option<u32>,
    }

    impl Attempt for Tried {
        fn key(&self) -> String {
            self.job.clone()
        }

        fn failed(&self) -> bool {
            self.result.is_none()
        }
    }

    fn tried(job: &str, result: Option<u32>) -> Tried {
        Tried {
            job: job.to_string(),
            result,
        }
    }

    /// Two sittings into one folder: what failed is still owed, and a result is never lost to a later failure.
    #[test]
    fn a_folder_written_in_two_sittings_reads_as_one() {
        let dir = crate::test_support::TestDir::new("model-eval-records");
        let path = dir.join("results.jsonl");
        assert!(read_lines::<Tried>(&path).is_empty(), "a fresh folder holds nothing");

        let first = Lines::open(&path);
        first.push(&tried("a", Some(1)));
        first.push(&tried("b", None));
        drop(first);
        let so_far = read_lines::<Tried>(&path);
        assert_eq!(done_keys(&so_far), HashSet::from(["a".to_string()]));

        let second = Lines::open(&path);
        second.push(&tried("b", Some(2)));
        second.push(&tried("a", None));
        drop(second);
        let all = latest(read_lines::<Tried>(&path));
        assert_eq!(all, [tried("a", Some(1)), tried("b", Some(2))]);
    }
}
