//! A scope's rules: what one line says, before it's compiled for a volume.

use crate::glob::{Segment, Token, raw_tokens};

/// One rule: the line it came from, what it does, and what it matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// The line this rule was written on, from 1. A caller that builds rules itself numbers them.
    pub line: usize,
    /// Whether a match is in or out.
    pub action: Action,
    /// What the rule matches.
    pub target: Target,
}

/// What a rule does to the paths it matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// They're in.
    Include,
    /// They're out (a leading `!`).
    Exclude,
}

/// What a rule matches: a pattern of its own, or a set Cmdr maintains.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A name, a folder, or a glob.
    Pattern(Pattern),
    /// A named set without its `@`, for example `boring`.
    Set(String),
}

/// A name, a folder, or a glob. It matches an entry and everything under it.
///
/// Written as text and read by [`parse`](crate::parse()), or built from a raw name by a caller that
/// has one: the constructors read no escapes and no `!`, `#`, or `@`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    pub(crate) shape: Shape,
    /// Written with a `/` at the end (`dist/`): it names folders alone, and what's in them.
    pub(crate) folders_only: bool,
}

impl Pattern {
    /// `shape`, for files and folders alike.
    fn any_kind(shape: Shape) -> Self {
        Self {
            shape,
            folders_only: false,
        }
    }

    /// The entry with exactly this name, in any folder on any volume.
    pub fn name(name: impl Into<String>) -> Self {
        Self::any_kind(Shape::Name(name.into()))
    }

    /// Every entry whose name matches `glob` as typed: `*` is any run of characters and `?` any one.
    ///
    /// Unlike a wildcard line, it meets a name only in the Unicode form it was typed in, which is
    /// search's `!` rule.
    pub fn name_glob(glob: &str) -> Self {
        Self::any_kind(Shape::NameGlob {
            tokens: raw_tokens(glob).collect(),
            either_form: false,
        })
    }

    /// Every path whose text starts with `text`, exactly as the caller spells its paths: always
    /// case-sensitive, wildcards literal, and with no regard for where a name ends (`/tmp/a` matches
    /// `/tmp/abc`).
    ///
    /// Search's `!/some/path` rule. ❌ No line parses into one: a folder line matches whole names.
    pub fn path_text(text: impl Into<String>) -> Self {
        Self::any_kind(Shape::PathText(text.into()))
    }
}

/// What a pattern compiles into. Each kind has its own lookup in `scope.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shape {
    /// An exact name anywhere.
    Name(String),
    /// A glob over one name, anywhere. `either_form`: on a volume that stores either Unicode form
    /// of a name, meet both.
    NameGlob { tokens: Vec<Token>, either_form: bool },
    /// One folder or file: `path` is `/`-rooted at `place`, or empty for `place` itself.
    Folder { place: Place, path: String },
    /// A glob over whole paths. With no `place` it floats: it may start at any depth, on any volume.
    PathGlob {
        place: Option<Place>,
        segments: Vec<Segment>,
    },
    /// See [`Pattern::path_text`].
    PathText(String),
}

/// Where an anchored pattern starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Place {
    /// `/…`: the boot volume's root.
    Boot,
    /// `~/…`: the home folder, on the boot volume.
    Home,
    /// `[label]/…`: that volume's root.
    Volume(String),
}
