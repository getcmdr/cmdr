//! The three Settings › Opening files rows (`behavior.archiveExtensions.{zip,ooxml,bundle}`)
//! folded into the backend's view of them, [`ArchiveExtensionOverrides`]: the startup seed.
//!
//! Each row stores a DELTA from its defaults: `"+ktmod"` added, `"-cbr"` removed. The
//! frontend folds the same rows the same way on every change and pushes the result
//! (`set_archive_extensions`, folded by `toOverrides` in
//! `apps/desktop/src/lib/file-explorer/pane/opening/archive-extension-lists.ts`); this fold
//! is what the backend uses before the frontend exists. ❗ The two must agree, entry
//! reading included: both tests read `archive_extension_fold_cases.json`.
//!
//! - `added_archives` / `added_documents`: the `+x` in the Archives / Docs & packs row whose
//!   `x` isn't a built-in archive suffix. The row matters: a zip with a Docs & packs name is
//!   a document, with a document's guards. One in both rows (a hand edit) is a document.
//! - `removed`: the built-ins with a `-x` in their OWN row (one of that row's defaults)
//!   and no `+x` in either of those two rows. The App bundles row never counts: a `.cbz`
//!   moved there is a folder's Enter policy, and doesn't make a file browsable.
//!
//! An entry is read forgivingly, as a hand-edited `settings.json` may hold it: spaces and
//! a leading dot are dropped, case is folded, and an entry that can't be an extension (or
//! an added `.exe`, the self-extracting tier's) is skipped.

use cmdr_fs::archive_format::{ArchiveExtensionOverrides, is_built_in_archive_extension};

/// The settings key of each archive row (App bundles' never reaches the backend).
pub(super) const ZIP_ROW_KEY: &str = "behavior.archiveExtensions.zip";
pub(super) const OOXML_ROW_KEY: &str = "behavior.archiveExtensions.ooxml";

/// The Docs & packs row's defaults; the Archives row holds every other built-in. The
/// frontend's list is the source (`OOXML_DEFAULTS`), and its test holds this one to it.
const OOXML_ROW_DEFAULTS: &[&str] = &[
    "docx", "xlsx", "pptx", "epub", "cbz", "cbr", "cb7", "cbt", "jar", "apk", "ipa", "xpi", "vsix", "whl", "dmg",
    "iso", "pkg",
];

/// The two archive rows' stored deltas, as `settings.json` holds them.
#[derive(Debug)]
pub(super) struct ArchiveExtensionRows<'a> {
    pub(super) zip: &'a [String],
    pub(super) ooxml: &'a [String],
}

/// One delta entry: `"+ktmod"` or `"-cbr"`, its extension lowercased with no dot.
enum Edit {
    Add(String),
    Remove(String),
}

/// `entry` read back, or `None` for one a hand edit broke.
fn edit(entry: &str) -> Option<Edit> {
    let trimmed = entry.trim();
    let mut chars = trimmed.chars();
    let sign = chars.next()?;
    let extension = chars.as_str().trim().trim_start_matches('.').to_lowercase();
    if !is_valid_extension(&extension) {
        return None;
    }
    match sign {
        '+' if extension == "exe" || extension.ends_with(".exe") => None,
        '+' => Some(Edit::Add(extension)),
        '-' => Some(Edit::Remove(extension)),
        _ => None,
    }
}

/// Whether `extension` can be matched against a name: not empty, no empty part, and
/// no slash, backslash, whitespace, or control character (the frontend's `isValidExtension`).
fn is_valid_extension(extension: &str) -> bool {
    !extension.is_empty()
        && !extension.starts_with('.')
        && !extension.ends_with('.')
        && !extension.contains("..")
        && !extension
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_whitespace() || c.is_control())
}

/// Whether `extension` is one of the Docs & packs row's defaults (else, when it's
/// built-in at all, of the Archives row's).
fn is_ooxml_row_default(extension: &str) -> bool {
    OOXML_ROW_DEFAULTS.contains(&extension)
}

/// The backend's view of the three rows (the module doc's fold). Sorted, each once.
pub(super) fn fold_archive_extension_rows(rows: &ArchiveExtensionRows<'_>) -> ArchiveExtensionOverrides {
    let mut plus_archives = Vec::new();
    let mut plus_documents = Vec::new();
    let mut minus = Vec::new();
    for (row, in_ooxml_row) in [(rows.zip, false), (rows.ooxml, true)] {
        for entry in row.iter().filter_map(|entry| edit(entry)) {
            match entry {
                Edit::Add(x) if in_ooxml_row => plus_documents.push(x),
                Edit::Add(x) => plus_archives.push(x),
                Edit::Remove(x) if is_built_in_archive_extension(&x) && is_ooxml_row_default(&x) == in_ooxml_row => {
                    minus.push(x);
                }
                Edit::Remove(_) => {}
            }
        }
    }
    let added = |plus: &[String], also_not_in: &[String]| -> Vec<String> {
        plus.iter()
            .filter(|x| !is_built_in_archive_extension(x) && !also_not_in.contains(x))
            .cloned()
            .collect()
    };
    // An extension in both rows (a hand edit; the frontend refuses it) is a document,
    // the kind with the guards, as `cmdr_fs`'s table reads it.
    let mut added_archives = added(&plus_archives, &plus_documents);
    let mut added_documents = added(&plus_documents, &[]);
    let mut removed: Vec<String> = minus
        .into_iter()
        .filter(|x| !plus_archives.contains(x) && !plus_documents.contains(x))
        .collect();
    for list in [&mut added_archives, &mut added_documents, &mut removed] {
        list.sort();
        list.dedup();
    }
    ArchiveExtensionOverrides {
        added_archives,
        added_documents,
        removed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FoldCase {
        name: String,
        zip: Vec<String>,
        ooxml: Vec<String>,
        // `bundle` too, which this fold never reads (module doc).
        added_archives: Vec<String>,
        added_documents: Vec<String>,
        removed: Vec<String>,
    }

    #[derive(serde::Deserialize)]
    struct FoldCases {
        cases: Vec<FoldCase>,
    }

    /// The cases the frontend's `toOverrides` test reads too, so the two folds agree.
    #[test]
    fn the_fold_answers_every_shared_case() {
        let cases: FoldCases =
            serde_json::from_str(include_str!("archive_extension_fold_cases.json")).expect("the shared fold cases");
        assert!(cases.cases.len() > 5, "the shared cases parsed to too few");
        for case in cases.cases {
            let folded = fold_archive_extension_rows(&ArchiveExtensionRows {
                zip: &case.zip,
                ooxml: &case.ooxml,
            });
            assert_eq!(
                folded,
                ArchiveExtensionOverrides {
                    added_archives: case.added_archives,
                    added_documents: case.added_documents,
                    removed: case.removed,
                },
                "{}",
                case.name
            );
        }
    }

    /// Every Docs & packs default is a built-in archive suffix, so a `-x` there can mean
    /// something.
    #[test]
    fn every_docs_and_packs_default_is_a_built_in_archive_suffix() {
        for extension in OOXML_ROW_DEFAULTS {
            assert!(is_built_in_archive_extension(extension), "{extension}");
        }
    }
}
