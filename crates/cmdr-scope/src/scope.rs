//! Rules compiled for one volume, and the verdict on a path.

use std::collections::HashMap;
use std::sync::Arc;

use regex::{Regex, RegexBuilder};
use unicode_normalization::UnicodeNormalization;

use crate::fold::{NameComparison, NameFold};
use crate::glob::{Form, Segment, Token, above_regex, in_form, name_regex, path_regex};
use crate::rule::{Action, Pattern, Place, Rule, Shape, Target};

/// What the caller knows that the text doesn't: the volume a scope is compiled for, how it compares
/// names, and what `~`, `[volume]`, and `@set` stand for.
#[derive(Debug, Clone, Copy)]
pub struct ScopeContext<'a> {
    /// How names compare on `volume`.
    pub names: NameComparison,
    /// The id of the volume whose paths this scope judges.
    pub volume: &'a str,
    /// The id of the volume `/…` and `~/…` are on.
    pub boot_volume: &'a str,
    /// The home folder as the boot volume's own path (`/Users/x`), or `None` where there's none.
    pub home: Option<&'a str>,
    /// Every volume the caller knows, connected or not. One label on several ids (a share reached
    /// at two addresses) names them all.
    pub volumes: &'a [VolumeLabel<'a>],
    /// The sets a rule can name.
    pub sets: &'a [NamedSet<'a>],
}

/// A volume's id, and the name `[…]` writes it by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeLabel<'a> {
    /// The name between the brackets.
    pub label: &'a str,
    /// The volume's id.
    pub id: &'a str,
}

/// A list Cmdr maintains, which a rule names as `@name`.
#[derive(Debug, Clone)]
pub struct NamedSet<'a> {
    /// Its name, without the `@`.
    pub name: &'a str,
    /// What it stands for. Their order means nothing: the rule that names the set decides.
    pub members: Vec<Pattern>,
}

/// Whether a path is in the scope, and what decided it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    /// Whether the path is in.
    pub included: bool,
    /// The line of the last rule that matched, or `None` when none did.
    pub line: Option<usize>,
}

/// Why rules can't be compiled. The text parsed; what it names or asks for is the trouble.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    /// A rule names a set the caller doesn't have. Never skipped: a mistyped `!@private` would let
    /// private folders in.
    #[error("unknown set @{name} on line {line}")]
    UnknownSet {
        /// The rule's line.
        line: usize,
        /// The set's name, without the `@`.
        name: String,
    },
    /// A rule starts at `~` and the caller has no home folder.
    #[error("line {line} starts at the home folder, and there is none")]
    NoHomeFolder {
        /// The rule's line.
        line: usize,
    },
    /// A glob is too big for the regex engine.
    #[error("line {line} is too complex: {reason}")]
    GlobTooComplex {
        /// The rule's line.
        line: usize,
        /// The regex crate's own words.
        reason: String,
    },
}

/// A rule's place in the scope, from 0. The highest one that matches decides.
type RuleIndex = usize;

/// What a scope holds inside one folder: whether an indexer may skip the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inside {
    /// No path in it is in, whatever is there. The only answer that allows skipping it.
    Nothing,
    /// A path in it is in, whether or not anything is there yet.
    Something,
    /// A name or a wildcard could match in it, which depends on what's there. Look inside.
    Unsure,
}

/// The last rules an exact name has: `dist/` holds for a folder and leaves a file to an earlier rule.
#[derive(Debug, Clone, Copy)]
struct NameRules {
    folder: RuleIndex,
    file: Option<RuleIndex>,
}

/// A wildcard rule.
#[derive(Debug, Clone)]
struct Glob {
    rule: RuleIndex,
    /// See [`Pattern::folders_only`].
    folders_only: bool,
    regex: Regex,
}

/// A scope's rules, compiled for one volume.
///
/// Compiled for speed: exact names and plain folders are hash lookups however many there are, and
/// only a real glob is a regex.
///
/// Cheap to clone, for a caller that scans on many threads: the tables are shared, and each clone's
/// regexes get a cache pool of their own, which keeps the threads off each other's caches.
#[derive(Debug, Clone)]
pub struct Scope {
    names: NameComparison,
    /// What a path no rule matches gets.
    included_by_default: bool,
    /// Each rule's verdict, by [`RuleIndex`].
    verdicts: Arc<[Verdict]>,
    /// Exact names, keyed through [`NameComparison::key`], each with the last rules that have it.
    exact_names: Arc<HashMap<String, NameRules>>,
    /// Globs over one name, in rule order.
    name_globs: Vec<Glob>,
    /// Folder paths keyed the same way (the root is empty), each with the last rule that has it.
    folders: Arc<HashMap<String, RuleIndex>>,
    /// Globs over the whole path, in rule order.
    path_globs: Vec<Glob>,
    /// Bare path prefixes, in rule order.
    path_texts: Arc<[(RuleIndex, String)]>,
    /// The include rules of `folders`, sorted by key, so the ones in one folder are neighbors.
    included_folders: Arc<[(String, RuleIndex)]>,
    /// The last include rule that could match at any depth: a name, or a glob that floats.
    last_floating_include: Option<RuleIndex>,
    /// Each anchored include glob, with the folders it could still match something in.
    included_below: Vec<Glob>,
    unknown_volume_lines: Vec<usize>,
}

impl Scope {
    /// Compile `rules` for `ctx.volume`, keeping the ones that can match there.
    ///
    /// What's wrong with a rule is wrong on every volume, so whether this succeeds doesn't depend on
    /// which one is asked.
    pub fn compile(rules: &[Rule], ctx: &ScopeContext<'_>) -> Result<Self, CompileError> {
        let mut builder = Builder::default();
        for (index, rule) in rules.iter().enumerate() {
            match &rule.target {
                Target::Pattern(pattern) => builder.add(index, rule, pattern, ctx)?,
                Target::Set(name) => {
                    let set = ctx
                        .sets
                        .iter()
                        .find(|set| set.name == name)
                        .ok_or_else(|| CompileError::UnknownSet {
                            line: rule.line,
                            name: name.clone(),
                        })?;
                    for member in &set.members {
                        builder.add(index, rule, member, ctx)?;
                    }
                }
            }
        }
        // A later exclude of the same name or folder took its place in the table.
        let includes = |rule: RuleIndex| rules[rule].action == Action::Include;
        let mut included_folders: Vec<(String, RuleIndex)> = builder
            .folders
            .iter()
            .filter(|&(_, &rule)| includes(rule))
            .map(|(path, &rule)| (path.clone(), rule))
            .collect();
        included_folders.sort_unstable();
        let last_floating_include = builder
            .exact_names
            .values()
            .flat_map(|last| [Some(last.folder), last.file])
            .flatten()
            .filter(|&rule| includes(rule))
            .max()
            .max(builder.last_floating_include);
        Ok(Self {
            names: ctx.names,
            included_by_default: rules.first().is_some_and(|rule| rule.action == Action::Exclude),
            verdicts: rules
                .iter()
                .map(|rule| Verdict {
                    included: rule.action == Action::Include,
                    line: Some(rule.line),
                })
                .collect(),
            exact_names: Arc::new(builder.exact_names),
            name_globs: builder.name_globs,
            folders: Arc::new(builder.folders),
            path_globs: builder.path_globs,
            path_texts: builder.path_texts.into(),
            included_folders: included_folders.into(),
            last_floating_include,
            included_below: builder.included_below,
            unknown_volume_lines: builder.unknown_volume_lines,
        })
    }

    /// The lines naming a volume the caller doesn't know, ascending. They match nothing there. A
    /// line that names a set counts when a member of the set does.
    pub fn unknown_volume_lines(&self) -> &[usize] {
        &self.unknown_volume_lines
    }

    /// Whether `path` is in the scope, and the line that decided it.
    ///
    /// `path` is the volume's own: `/`-rooted at the volume's root, `/` for the root itself. A rule
    /// matches an entry when it matches the entry or any folder above it. `is_folder` says what the
    /// entry itself is, since `dist/` passes over a file; what's above it is always a folder.
    pub fn evaluate(&self, path: &str, is_folder: bool) -> Verdict {
        self.last_rule(path.trim_end_matches('/'), is_folder).map_or(
            Verdict {
                included: self.included_by_default,
                line: None,
            },
            |rule| self.verdicts[rule],
        )
    }

    /// What the scope holds inside `folder` (a path as [`evaluate`](Self::evaluate) takes it), itself
    /// left out: whether an excluded folder can be skipped whole.
    ///
    /// Only a rule after the one that excluded the folder can bring something in it back, since the
    /// exclude covers everything in the folder too.
    pub fn inside(&self, folder: &str) -> Inside {
        let folder = folder.trim_end_matches('/');
        let decided = self.last_rule(folder, true);
        // A folder that's in passes that on, but later rules may take every name in it out.
        let is_in = decided.map_or(self.included_by_default, |rule| self.verdicts[rule].included);
        let could_match = is_in
            || self.last_floating_include > decided
            // Search's bare prefixes end in the middle of a name, and nobody asks this of them.
            || self.has_path_text_rules()
            || self
                .included_below
                .iter()
                .any(|glob| Some(glob.rule) > decided && glob.regex.is_match(folder));
        let mut answer = if could_match { Inside::Unsure } else { Inside::Nothing };

        let inside = format!("{}/", self.names.key(folder));
        let first = self.included_folders.partition_point(|(path, _)| *path < inside);
        for (path, rule) in &self.included_folders[first..] {
            if !path.starts_with(&inside) {
                break;
            }
            if Some(*rule) < decided {
                continue;
            }
            // A later rule can still take the path out, maybe only for one kind of entry.
            if self.evaluate(path, true).included {
                return Inside::Something;
            }
            // This is the path's key, which can have more letters than the name on disk (`é` is two of
            // them), and a wildcard that counts them can answer otherwise for the two.
            if !path.is_ascii() || self.evaluate(path, false).included {
                answer = Inside::Unsure;
            }
        }
        answer
    }

    /// Whether any rule matches by name alone, so a caller of [`name_rule`](Self::name_rule) can
    /// skip its walk.
    #[inline]
    pub fn has_name_rules(&self) -> bool {
        !self.exact_names.is_empty() || !self.name_globs.is_empty()
    }

    /// The verdict of the last rule that matches by name alone, on this ONE folder's name.
    ///
    /// For a caller that walks a path's folders itself and remembers each one's answer, as search
    /// does: it asks this ~15 M times for a one-letter query. It doesn't allocate for any real-world
    /// name; only a non-ASCII or over-long one pays the general fold.
    #[inline]
    pub fn name_rule(&self, name: &str) -> Option<Verdict> {
        self.last_name_rule(name, true).map(|rule| self.verdicts[rule])
    }

    /// Whether any rule is a [`Pattern::path_text`], so a caller can skip building a path it would
    /// only compare.
    #[inline]
    pub fn has_path_text_rules(&self) -> bool {
        !self.path_texts.is_empty()
    }

    /// The verdict of the last [`Pattern::path_text`] rule `path` starts with.
    pub fn path_text_rule(&self, path: &str) -> Option<Verdict> {
        self.last_path_text_rule(path).map(|rule| self.verdicts[rule])
    }

    /// The last rule that matches the entry at `path` (with no `/` at the end) or a folder above it.
    fn last_rule(&self, path: &str, is_folder: bool) -> Option<RuleIndex> {
        let (above, own_name) = path.rsplit_once('/').unwrap_or_default();
        let by_name = above
            .split('/')
            .filter(|name| !name.is_empty())
            .filter_map(|name| self.last_name_rule(name, true))
            .max()
            .max(if own_name.is_empty() {
                None
            } else {
                self.last_name_rule(own_name, is_folder)
            });
        let mut last = by_name
            .max(self.last_folder_rule(path))
            .max(self.last_path_text_rule(path));
        last = last_match(&self.path_globs, path, is_folder, last);
        if !is_folder && self.path_globs.iter().any(|glob| glob.folders_only) {
            // A folders-only glob covers a file through the folder it's in.
            last = last_match(&self.path_globs, above, true, last);
        }
        last
    }

    #[inline]
    fn last_name_rule(&self, name: &str, is_folder: bool) -> Option<RuleIndex> {
        let exact = if self.exact_names.is_empty() {
            None
        } else {
            self.names
                .with_key(name, |key| self.exact_names.get(key).copied())
                .and_then(|last| if is_folder { Some(last.folder) } else { last.file })
        };
        last_match(&self.name_globs, name, is_folder, exact)
    }

    fn last_folder_rule(&self, path: &str) -> Option<RuleIndex> {
        if self.folders.is_empty() {
            return None;
        }
        let key = self.names.key(path);
        // Every folder above the entry (the root is the empty text before the first `/`), then itself.
        key.match_indices('/')
            .map(|(end, _)| &key[..end])
            .chain([key.as_ref()])
            .filter_map(|folder| self.folders.get(folder).copied())
            .max()
    }

    fn last_path_text_rule(&self, path: &str) -> Option<RuleIndex> {
        self.path_texts
            .iter()
            .rev()
            .find(|(_, text)| path.starts_with(text.as_str()))
            .map(|&(rule, _)| rule)
    }
}

/// The last rule among `known` and the globs that match `text`. A glob that couldn't change the
/// answer isn't run.
///
/// A plain loop, since most scopes have no glob and this still runs per name: as an iterator chain it
/// stayed a call.
#[inline]
fn last_match(globs: &[Glob], text: &str, is_folder: bool, known: Option<RuleIndex>) -> Option<RuleIndex> {
    for glob in globs.iter().rev() {
        if known >= Some(glob.rule) {
            break;
        }
        if (is_folder || !glob.folders_only) && glob.regex.is_match(text) {
            return Some(glob.rule);
        }
    }
    known
}

/// The tables a [`Scope`] is made of, while rules are being added in order.
#[derive(Default)]
struct Builder {
    exact_names: HashMap<String, NameRules>,
    name_globs: Vec<Glob>,
    folders: HashMap<String, RuleIndex>,
    path_globs: Vec<Glob>,
    path_texts: Vec<(RuleIndex, String)>,
    last_floating_include: Option<RuleIndex>,
    included_below: Vec<Glob>,
    unknown_volume_lines: Vec<usize>,
}

impl Builder {
    /// Add one pattern of `rule`, which is at `index` in the scope.
    fn add(
        &mut self,
        index: RuleIndex,
        rule: &Rule,
        pattern: &Pattern,
        ctx: &ScopeContext<'_>,
    ) -> Result<(), CompileError> {
        let line = rule.line;
        let includes = rule.action == Action::Include;
        let folders_only = pattern.folders_only;
        let glob = |source: &str| {
            compile_regex(source, line, ctx.names).map(|regex| Glob {
                rule: index,
                folders_only,
                regex,
            })
        };
        match &pattern.shape {
            Shape::Name(name) => {
                let file = |before: Option<RuleIndex>| if folders_only { before } else { Some(index) };
                self.exact_names
                    .entry(ctx.names.key(name).into_owned())
                    .and_modify(|last| {
                        *last = NameRules {
                            folder: index,
                            file: file(last.file),
                        };
                    })
                    .or_insert(NameRules {
                        folder: index,
                        file: file(None),
                    });
            }
            Shape::NameGlob { tokens, either_form } => {
                let forms: &[Form] = if *either_form {
                    forms(ctx.names)
                } else {
                    &[Form::AsTyped]
                };
                for source in distinct(forms, |form| name_regex(in_form(tokens, form).into_iter())) {
                    self.name_globs.push(glob(&source)?);
                }
                if includes {
                    self.last_floating_include = Some(index);
                }
            }
            Shape::Folder { place, path } => {
                if let Some(root) = self.root_of(place, line, ctx)? {
                    let path = format!("{root}{path}");
                    self.folders.insert(ctx.names.key(&path).into_owned(), index);
                }
            }
            Shape::PathGlob { place, segments } => {
                let root = match place {
                    Some(place) => self.root_of(place, line, ctx)?,
                    None => Some(""),
                };
                // Compiled even for another volume, so a glob that can't be is refused on every one.
                let mut whole = path_segments(root.unwrap_or_default());
                whole.extend_from_slice(segments);
                for source in distinct(forms(ctx.names), |form| path_regex(&whole, place.is_none(), form)) {
                    let glob = glob(&source)?;
                    if root.is_some() {
                        self.path_globs.push(glob);
                    }
                }
                if includes && root.is_some() {
                    if place.is_none() {
                        self.last_floating_include = Some(index);
                    } else {
                        for source in distinct(forms(ctx.names), |form| above_regex(&whole, form)) {
                            self.included_below.push(glob(&source)?);
                        }
                    }
                }
            }
            Shape::PathText(text) => self.path_texts.push((index, text.clone())),
        }
        Ok(())
    }

    /// The path `place` is at on the context's volume, without a trailing `/`, or `None` when it's
    /// on another one.
    fn root_of<'a>(
        &mut self,
        place: &Place,
        line: usize,
        ctx: &ScopeContext<'a>,
    ) -> Result<Option<&'a str>, CompileError> {
        let on_boot = ctx.volume == ctx.boot_volume;
        Ok(match place {
            Place::Boot => on_boot.then_some(""),
            Place::Home => {
                let home = ctx.home.ok_or(CompileError::NoHomeFolder { line })?;
                on_boot.then_some(home.trim_end_matches('/'))
            }
            Place::Volume(label) => {
                // Two Unicode forms of a label look the same, so a rule typed in one means both.
                let mut known = ctx
                    .volumes
                    .iter()
                    .filter(|volume| volume.label.nfc().eq(label.nfc()))
                    .peekable();
                if known.peek().is_none() && self.unknown_volume_lines.last() != Some(&line) {
                    self.unknown_volume_lines.push(line);
                }
                known.any(|volume| volume.id == ctx.volume).then_some("")
            }
        })
    }
}

/// The Unicode forms a written wildcard is compiled in: APFS keeps whichever form a name was written
/// in and reads both as one name, so a wildcard meets both. The candidate is matched as it is, so no
/// name is normalized per question.
fn forms(names: NameComparison) -> &'static [Form] {
    if names.case_insensitive && names.fold == NameFold::NfdLowercase {
        &[Form::Nfd, Form::Nfc]
    } else {
        &[Form::AsTyped]
    }
}

/// `source` in each of `forms`, once each: most text has only one spelling.
fn distinct(forms: &[Form], source: impl Fn(Form) -> String) -> Vec<String> {
    let mut sources: Vec<String> = forms.iter().map(|&form| source(form)).collect();
    sources.dedup();
    sources
}

/// The pieces of a literal `/`-rooted path.
fn path_segments(path: &str) -> Vec<Segment> {
    path.split('/')
        .filter(|name| !name.is_empty())
        .map(|name| Segment::Name(name.chars().map(Token::Literal).collect()))
        .collect()
}

fn compile_regex(source: &str, line: usize, names: NameComparison) -> Result<Regex, CompileError> {
    RegexBuilder::new(source)
        .case_insensitive(names.case_insensitive)
        .build()
        .map_err(|e| CompileError::GlobTooComplex {
            line,
            reason: e.to_string(),
        })
}

#[cfg(test)]
mod tests;
