//! How two spellings of a name compare: the fold a name's key takes, and whether case counts.

use std::borrow::Cow;

use unicode_normalization::UnicodeNormalization;

/// Longest name the exact-name lookup folds on the stack: `NAME_MAX` on APFS and most local
/// filesystems. A longer name (possible over SMB) takes the general fold.
const STACK_FOLD_MAX: usize = 255;

/// How a name becomes the key two spellings of it share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameFold {
    /// NFD, then lowercase: how APFS compares names, and the key the macOS drive index
    /// stores (`cmdr_fs::name_fold::normalize_for_comparison`'s macOS branch).
    NfdLowercase,
    /// Lowercase, the Unicode form untouched: how NTFS compares names (case-insensitive,
    /// but two forms are two names), and the Windows drive index's key
    /// (`cmdr_fs::name_fold::normalize_for_comparison`'s Windows arm).
    Lowercase,
    /// The name as it is: a case- and form-sensitive filesystem, where two names that
    /// differ in either are two files.
    Exact,
}

impl NameFold {
    /// `name` folded into its key.
    pub fn apply<'a>(self, name: &'a str) -> Cow<'a, str> {
        match self {
            Self::NfdLowercase => Cow::Owned(name.nfd().collect::<String>().to_lowercase()),
            Self::Lowercase => Cow::Owned(name.to_lowercase()),
            Self::Exact => Cow::Borrowed(name),
        }
    }
}

/// How a scope compares names. The caller decides both halves: search passes its Case-sensitive
/// option, indexing the drive's own rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NameComparison {
    /// Whether two names that differ only in case are one.
    pub case_insensitive: bool,
    /// The volume's own fold, which a case-insensitive comparison goes through.
    pub fold: NameFold,
}

impl NameComparison {
    /// `name` (or a whole path: `/` folds to itself) in the alphabet the rules are keyed on.
    ///
    /// ⚠️ The lowercase is EXPLICIT and not left to the volume's [`NameFold`], which is deliberately
    /// [`NameFold::Exact`] on Linux: two names differing in case are two different FILES there, so
    /// the index is right not to fold its keys. This is a person's filter, not an index key: they
    /// said case doesn't count, and honoring that only on macOS would exclude under one alphabet and
    /// match under another. The normalization still comes from the volume's fold, so macOS keeps
    /// folding to NFD.
    pub(crate) fn key<'a>(&self, name: &'a str) -> Cow<'a, str> {
        if self.case_insensitive {
            Cow::Owned(self.fold.apply(name).to_lowercase())
        } else {
            Cow::Borrowed(name)
        }
    }

    /// Run `f` on `name`'s [`key`](Self::key), without allocating for any real-world name: a
    /// case-sensitive one borrows, and an ASCII one folds on the stack.
    ///
    /// ❌ Never look a name up through the volume's [`NameFold`] alone: the sets are KEYED through
    /// `key`, and off macOS that fold can be a no-op, so an unfolded name would meet a lowercased key.
    #[inline]
    pub(crate) fn with_key<R>(&self, name: &str, f: impl FnOnce(&str) -> R) -> R {
        if !self.case_insensitive {
            return f(name);
        }
        let mut buf = [0u8; STACK_FOLD_MAX];
        match ascii_folded(name, &mut buf) {
            Some(folded) => f(folded),
            None => f(&self.key(name)),
        }
    }
}

/// `name` case-folded into `buf`, if it's ASCII and fits; `None` otherwise, for the caller to take
/// the general fold.
///
/// Byte-identical to [`NameComparison::key`] for every name it accepts: NFD leaves ASCII untouched,
/// and Unicode lowercasing of ASCII is ASCII lowercasing (pinned by
/// `the_ascii_fold_agrees_with_the_general_one`).
#[inline]
fn ascii_folded<'b>(name: &str, buf: &'b mut [u8; STACK_FOLD_MAX]) -> Option<&'b str> {
    if name.len() > STACK_FOLD_MAX || !name.is_ascii() {
        return None;
    }
    let folded = &mut buf[..name.len()];
    folded.copy_from_slice(name.as_bytes());
    folded.make_ascii_lowercase();
    // ASCII in, ASCII out, so this is always valid UTF-8.
    std::str::from_utf8(folded).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOLDS: [NameFold; 3] = [NameFold::NfdLowercase, NameFold::Lowercase, NameFold::Exact];

    #[test]
    fn the_ascii_fold_agrees_with_the_general_one() {
        // A name asked on a hot path folds on the stack. It must fold to the very key the set was
        // built with, or a rule silently stops applying to ASCII names alone.
        for name in [
            "node_modules",
            "Node_Modules",
            "TARGET",
            ".Git",
            "a-B_c.123",
            "",
            "~$Tmp",
        ] {
            for fold in FOLDS {
                let comparison = NameComparison {
                    case_insensitive: true,
                    fold,
                };
                let shortcut = ascii_folded(name, &mut [0u8; STACK_FOLD_MAX]).map(str::to_string);
                assert_eq!(shortcut.as_deref(), Some(comparison.key(name).as_ref()), "{name:?}");
            }
        }
    }

    #[test]
    fn a_name_the_shortcut_declines_still_takes_the_general_fold() {
        let long = "X".repeat(STACK_FOLD_MAX + 1);
        for name in ["Caf\u{e9}", long.as_str()] {
            assert_eq!(ascii_folded(name, &mut [0u8; STACK_FOLD_MAX]), None);
            for fold in FOLDS {
                let comparison = NameComparison {
                    case_insensitive: true,
                    fold,
                };
                comparison.with_key(name, |key| assert_eq!(key, comparison.key(name)));
            }
        }
    }

    #[test]
    fn a_paths_key_is_its_names_keys_joined() {
        // A folder rule is keyed on the whole path at once. Lowercasing reads context (a final sigma),
        // so this pins that a `/` ends a word the way the end of a name does.
        for fold in FOLDS {
            let comparison = NameComparison {
                case_insensitive: true,
                fold,
            };
            let names = [
                "\u{39f}\u{394}\u{39f}\u{3a3}",
                "A\u{3a3}.",
                "Caf\u{e9}",
                "\u{3a3}",
                "PLAIN",
            ];
            let joined: Vec<_> = names.iter().map(|name| comparison.key(name).into_owned()).collect();
            assert_eq!(comparison.key(&names.join("/")), joined.join("/"));
        }
    }
}
