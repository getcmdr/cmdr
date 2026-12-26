//! The list rules, pure: what counts as an extension, and how each change keeps the one
//! invariant every caller leans on, that no extension is in two rules, and no rule is without
//! extensions or without apps.
//! Every change either applies whole or answers an [`OpenRuleRefusal`] and changes nothing.

use super::{OpenRule, OpenRuleRefusal, RuleApp, RuleRole};

/// No filename is longer, so no extension is either (`NAME_MAX`, in bytes).
const MAX_EXTENSION_BYTES: usize = 255;

/// The extension `entry` names, in `open_with::extension_cache_key`'s form (ASCII-lowercased,
/// like the key a file is looked up by), or `None` when it isn't one.
///
/// Forgiving about how people write an extension: surrounding whitespace, one leading `.`, and a
/// leading `*.` (Total Commander's habit) all go.
pub(crate) fn normalize_extension(entry: &str) -> Option<String> {
    let trimmed = entry.trim();
    let bare = trimmed.strip_prefix('*').unwrap_or(trimmed);
    let bare = bare.strip_prefix('.').unwrap_or(bare);
    let plain = !bare.is_empty()
        && bare.len() <= MAX_EXTENSION_BYTES
        && !bare
            .chars()
            .any(|c| c == '/' || c == '.' || c.is_whitespace() || c.is_control());
    plain.then(|| bare.to_ascii_lowercase())
}

/// `extensions` normalized and deduplicated, first spelling first, or why not.
fn normalize_extensions(extensions: &[String]) -> Result<Vec<String>, OpenRuleRefusal> {
    let mut normalized: Vec<String> = Vec::with_capacity(extensions.len());
    for entry in extensions {
        let extension = normalize_extension(entry).ok_or_else(|| OpenRuleRefusal::BadExtension {
            extension: entry.clone(),
        })?;
        if !normalized.contains(&extension) {
            normalized.push(extension);
        }
    }
    if normalized.is_empty() {
        return Err(OpenRuleRefusal::NoExtensions);
    }
    Ok(normalized)
}

/// Whether two rule apps are the same app: by bundle id (case-insensitively, as LaunchServices
/// compares them) when both carry one, else by the saved path.
pub(crate) fn same_app(a: &RuleApp, b: &RuleApp) -> bool {
    match (&a.bundle_id, &b.bundle_id) {
        (Some(a_id), Some(b_id)) => a_id.eq_ignore_ascii_case(b_id),
        _ => a.path == b.path,
    }
}

/// Whether two rules name the same apps, role by role: both have [`same_app`], or neither has one.
fn same_apps(a: &OpenRule, b: &OpenRule) -> bool {
    [RuleRole::Open, RuleRole::View, RuleRole::Edit]
        .into_iter()
        .all(|role| match (a.app(role), b.app(role)) {
            (Some(a), Some(b)) => same_app(a, b),
            (None, None) => true,
            _ => false,
        })
}

fn index_of(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// Saves `rule` at the end (`index` `None`) or over the rule at `index`, normalizing its
/// extensions. Refused when an extension is bad, none are left, the rule names no app, or an
/// extension belongs to another rule.
pub fn save_rule(rules: &mut Vec<OpenRule>, index: Option<u32>, rule: OpenRule) -> Result<(), OpenRuleRefusal> {
    let replacing = match index {
        Some(i) => {
            let i = usize::try_from(i).map_err(|_| OpenRuleRefusal::IndexOutOfRange)?;
            if i >= rules.len() {
                return Err(OpenRuleRefusal::IndexOutOfRange);
            }
            Some(i)
        }
        None => None,
    };
    let extensions = normalize_extensions(&rule.extensions)?;
    if rule.has_no_app() {
        return Err(OpenRuleRefusal::NoApp);
    }
    for extension in &extensions {
        if let Some((other, _)) = rules
            .iter()
            .enumerate()
            .find(|(i, other)| Some(*i) != replacing && other.extensions.contains(extension))
        {
            return Err(OpenRuleRefusal::ExtensionTaken {
                extension: extension.clone(),
                rule_index: index_of(other),
            });
        }
    }
    let rule = OpenRule { extensions, ..rule };
    match replacing {
        Some(i) => rules[i] = rule,
        None => rules.push(rule),
    }
    Ok(())
}

/// Removes the rule at `index`.
pub fn remove_rule(rules: &mut Vec<OpenRule>, index: u32) -> Result<(), OpenRuleRefusal> {
    let i = usize::try_from(index).map_err(|_| OpenRuleRefusal::IndexOutOfRange)?;
    if i >= rules.len() {
        return Err(OpenRuleRefusal::IndexOutOfRange);
    }
    rules.remove(i);
    Ok(())
}

/// The menu's "Cmdr rule for .ext files" (`Some(app)`) and "Remove the rule"
/// (`None`).
///
/// Both change the extension's Open app and nothing else: it leaves whichever rule had it, taking
/// that rule's View and Edit apps along, and every other extension there keeps what it had. With
/// any app left, it joins the rule naming the same three ([`same_app`] each), whose Open app takes
/// the fresher `app` (a moved bundle's new path), or gets a one-extension rule at the end. A rule
/// left with no extensions goes. Removing an Open app the extension doesn't have changes nothing.
pub fn set_for_extension(
    rules: &mut Vec<OpenRule>,
    extension: &str,
    app: Option<RuleApp>,
) -> Result<(), OpenRuleRefusal> {
    let extension = normalize_extension(extension).ok_or_else(|| OpenRuleRefusal::BadExtension {
        extension: extension.to_string(),
    })?;
    let current = rules.iter().find(|rule| rule.extensions.contains(&extension));
    if app.is_none() && current.is_none_or(|rule| rule.open.is_none()) {
        return Ok(());
    }
    let own = OpenRule {
        extensions: vec![extension.clone()],
        open: app,
        view: current.and_then(|rule| rule.view.clone()),
        edit: current.and_then(|rule| rule.edit.clone()),
    };
    for rule in rules.iter_mut() {
        rule.extensions.retain(|e| *e != extension);
    }
    if !own.has_no_app() {
        match rules.iter_mut().find(|rule| same_apps(rule, &own)) {
            Some(rule) => {
                rule.extensions.push(extension);
                rule.open = own.open;
            }
            None => rules.push(own),
        }
    }
    rules.retain(|rule| !rule.extensions.is_empty());
    Ok(())
}

/// The key a file's rule is looked up by: its name's last-dot tail, ASCII-lowercased (the
/// same as `open_with::extension_cache_key`), or `None` for a name with no dot past its first
/// character (`Makefile`, `.bashrc`). Read off the path text the open was handed, so nothing
/// crosses to a native path for it.
pub(crate) fn extension_key(path_text: &str) -> Option<String> {
    let name = path_text.rsplit('/').next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    (!stem.is_empty()).then(|| extension.to_ascii_lowercase())
}

/// The app the rules name for a file with this extension key ([`extension_key`]) and `role`, if
/// any. The one lookup: a rule without an app for the role answers as no rule, so nothing that
/// opens a file trips over a rule meant only for F4.
pub fn app_for_extension<'a>(rules: &'a [OpenRule], extension_key: &str, role: RuleRole) -> Option<&'a RuleApp> {
    rules
        .iter()
        .find(|rule| rule.extensions.iter().any(|e| e == extension_key))?
        .app(role)
}

/// Rules as read from a file someone may have edited by hand, made to hold the invariant: a rule
/// with no app goes (first, so its extensions stay free for a later rule), bad entries are
/// dropped, an extension an earlier rule already has is dropped from the later one, and a rule
/// left empty goes. Answers how many entries or rules it dropped, for the log.
pub(crate) fn tidy_loaded(rules: Vec<OpenRule>) -> (Vec<OpenRule>, usize) {
    let mut dropped = 0;
    let mut seen: Vec<String> = Vec::new();
    let mut tidy = Vec::with_capacity(rules.len());
    for rule in rules {
        if rule.has_no_app() {
            dropped += 1;
            continue;
        }
        let mut extensions = Vec::with_capacity(rule.extensions.len());
        for entry in &rule.extensions {
            match normalize_extension(entry) {
                Some(extension) if !seen.contains(&extension) => {
                    seen.push(extension.clone());
                    extensions.push(extension);
                }
                _ => dropped += 1,
            }
        }
        if extensions.is_empty() {
            dropped += 1;
            continue;
        }
        tidy.push(OpenRule { extensions, ..rule });
    }
    (tidy, dropped)
}
