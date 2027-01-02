//! A query's text read as one item's whole path, which ranking puts above everything else.
//!
//! Only ORDER asks this: a pasted path matches by its words like any other text
//! (`words.rs`), so this never decides what is found.

use super::name_rules::NameRules;

/// The path somebody typed, from the root down. Exists only for text that starts like a
/// path, so a query of ordinary words pays one `None` check per match.
#[derive(Debug, Clone)]
pub(crate) struct WholePath {
    /// Each name, in the normal forms a volume may store it in.
    names: Vec<TypedName>,
}

#[derive(Debug, Clone)]
struct TypedName {
    primary: String,
    other_form: Option<String>,
}

impl WholePath {
    /// `text` as a path: absolute, or below `home_dir` as `~/…`. A separator at the end says
    /// nothing. `None` when it doesn't start like one, a quoted phrase included.
    pub(crate) fn parse(text: &str, rules: &NameRules, home_dir: Option<&str>) -> Option<Self> {
        let separates = |c: char| c == '/' || (c == '\\' && rules.backslash_separates);
        let text = text.trim();
        let from_home = text
            .strip_prefix('~')
            .filter(|rest| rest.is_empty() || rest.starts_with(separates));
        let has_drive =
            rules.backslash_separates && matches!(text.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
        let (above, below) = match from_home {
            Some(rest) => (home_dir?, rest),
            None if text.starts_with(separates) || has_drive => ("", text),
            None => return None,
        };
        let names: Vec<TypedName> = above
            .split('/')
            .chain(below.split(separates))
            .filter(|name| !name.is_empty())
            .map(|name| {
                let forms = rules.pattern_forms(name);
                TypedName {
                    primary: forms.primary.into_owned(),
                    other_form: forms.other,
                }
            })
            .collect();
        (!names.is_empty()).then_some(Self { names })
    }

    /// Whether `names_up`, an item's own name and then each folder's above it, is this path.
    /// The own name goes first, so almost every item is out after one comparison.
    pub(crate) fn is<'a>(&self, names_up: impl IntoIterator<Item = &'a str>, case_insensitive: bool) -> bool {
        let mut typed = self.names.iter().rev();
        for name in names_up.into_iter().filter(|name| !name.is_empty()) {
            match typed.next() {
                Some(own) if own.is(name, case_insensitive) => {}
                _ => return false,
            }
        }
        typed.next().is_none()
    }
}

impl TypedName {
    fn is(&self, name: &str, case_insensitive: bool) -> bool {
        let same = |form: &str| {
            form == name
                || (case_insensitive
                    && (form.eq_ignore_ascii_case(name)
                        || (!name.is_ascii() && form.to_lowercase() == name.to_lowercase())))
        };
        same(&self.primary) || self.other_form.as_deref().is_some_and(same)
    }
}
