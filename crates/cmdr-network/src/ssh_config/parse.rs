//! One config file's text, as blocks. Pure: `include.rs` does the reading.

use super::SshProxy;

/// A run of settings, and when they apply.
#[derive(Debug, Default)]
pub(super) struct Block {
    pub guard: Guard,
    /// The block whose `Include` brought this one in (or that it continues after one). Both have to
    /// apply.
    pub within: Option<usize>,
    pub settings: Vec<Setting>,
}

/// Which hosts a block is for.
#[derive(Debug, Default, Clone)]
pub(super) enum Guard {
    /// Before any `Host` line, or carrying on inside `within`.
    #[default]
    Always,
    /// A `Host` line's patterns.
    Hosts(Vec<Pattern>),
    /// A `Match` block: skipped whole, since deciding one can mean running a program.
    Never,
}

#[derive(Debug, Clone)]
pub(super) struct Pattern {
    negated: bool,
    text: String,
}

/// The settings that say where an alias leads. Every other keyword is dropped.
#[derive(Debug)]
pub(super) enum Setting {
    HostName(String),
    Port(u16),
    User(String),
    IdentityFile(String),
    Proxy(Option<SshProxy>),
}

/// What one line says.
#[derive(Debug)]
pub(super) enum Line {
    Block(Guard),
    Setting(Setting),
    Include(Vec<String>),
}

impl Block {
    /// The names on its `Host` line that stand for one host: no wildcard, not negated.
    pub(super) fn aliases(&self) -> impl Iterator<Item = &str> {
        let patterns = match &self.guard {
            Guard::Hosts(patterns) => patterns.as_slice(),
            Guard::Always | Guard::Never => &[],
        };
        patterns
            .iter()
            .filter(|pattern| !pattern.negated && !pattern.text.contains(['*', '?']))
            .map(|pattern| pattern.text.as_str())
    }
}

/// Whether the block at `index` applies to `alias`, and so does every block it sits in.
pub(super) fn applies(blocks: &[Block], index: usize, alias: &str) -> bool {
    let mut next = Some(index);
    while let Some(at) = next {
        let block = &blocks[at];
        let matches = match &block.guard {
            Guard::Always => true,
            Guard::Never => false,
            Guard::Hosts(patterns) => hosts_match(patterns, alias),
        };
        if !matches {
            return false;
        }
        next = block.within;
    }
    true
}

/// `ssh`'s rule: some pattern matches, and no negated one does.
fn hosts_match(patterns: &[Pattern], alias: &str) -> bool {
    let hit = |negated: bool| {
        patterns
            .iter()
            .any(|pattern| pattern.negated == negated && wildcard_match(&pattern.text, alias))
    };
    hit(false) && !hit(true)
}

/// `*` is any run, `?` any one character. Backtracks to the last `*` only, so no pattern is slow.
pub(super) fn wildcard_match(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut p, mut t) = (0, 0);
    let mut last_star = None;
    while t < text.len() {
        match pattern.get(p) {
            Some('*') => {
                last_star = Some((p, t));
                p += 1;
            }
            Some(ch) if *ch == '?' || *ch == text[t] => {
                p += 1;
                t += 1;
            }
            _ => {
                let Some((star, taken)) = last_star else {
                    return false;
                };
                last_star = Some((star, taken + 1));
                p = star + 1;
                t = taken + 1;
            }
        }
    }
    pattern[p..].iter().all(|ch| *ch == '*')
}

/// One line, or `None` for a blank, a comment, a keyword Cmdr has no use for, and a line that
/// doesn't read.
pub(super) fn read_line(line: &str) -> Option<Line> {
    let line = line.trim();
    let end = line
        .find(|ch: char| ch.is_whitespace() || ch == '=')
        .unwrap_or(line.len());
    let (keyword, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
    let keyword = keyword.to_ascii_lowercase();
    if keyword.starts_with('#') {
        return None;
    }
    if keyword == "match" {
        return Some(Line::Block(Guard::Never));
    }
    if keyword == "host" {
        // One that doesn't read is still where the block before it ends.
        let patterns = words(rest).unwrap_or_default().into_iter().map(pattern).collect();
        return Some(Line::Block(Guard::Hosts(patterns)));
    }
    if keyword == "proxycommand" {
        // The rest of the line is the command, quotes and all. Only that there is one matters.
        let command = rest.split_whitespace().next()?;
        let proxy = (!command.eq_ignore_ascii_case("none")).then_some(SshProxy::Command);
        return Some(Line::Setting(Setting::Proxy(proxy)));
    }
    let words = words(rest)?;
    if keyword == "include" {
        return Some(Line::Include(words));
    }
    let value = words.into_iter().next().filter(|value| !value.is_empty())?;
    Some(Line::Setting(match keyword.as_str() {
        "hostname" => Setting::HostName(value),
        "port" => Setting::Port(value.parse().ok().filter(|port| *port != 0)?),
        "user" => Setting::User(value),
        "identityfile" => Setting::IdentityFile(value),
        "proxyjump" => Setting::Proxy(jump(&value)),
        _ => return None,
    }))
}

fn pattern(word: String) -> Pattern {
    match word.strip_prefix('!') {
        Some(rest) => Pattern {
            negated: true,
            text: rest.to_string(),
        },
        None => Pattern {
            negated: false,
            text: word,
        },
    }
}

/// `[user@]host[:port]` or `ssh://…`, several separated by commas and visited in order: the first
/// one's host.
fn jump(value: &str) -> Option<SshProxy> {
    if value.eq_ignore_ascii_case("none") {
        return None;
    }
    let first = value.split(',').next().unwrap_or_default();
    let first = first.strip_prefix("ssh://").unwrap_or(first).trim_end_matches('/');
    let host = first.rsplit('@').next().unwrap_or_default();
    let host = match host.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
        Some((inside, _)) => inside,
        // A bare IPv6 address holds several colons, and no port.
        None if host.matches(':').count() == 1 => host.split(':').next().unwrap_or_default(),
        None => host,
    };
    Some(SshProxy::Jump { host: host.to_string() })
}

/// The arguments of a line, split as OpenSSH does: whitespace apart, quotes group, a backslash
/// keeps a quote, a backslash, or a space, and a word starting with `#` ends the line. `None` for a
/// quote that never closes.
fn words(rest: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut chars = rest.chars().peekable();
    loop {
        while chars.next_if(|ch| ch.is_whitespace()).is_some() {}
        if matches!(chars.peek(), None | Some('#')) {
            return Some(words);
        }
        let mut word = String::new();
        let mut quote = None;
        while let Some(ch) = chars.next() {
            match (ch, quote) {
                ('\\', _) => {
                    match chars.next_if(|next| matches!(next, '"' | '\'' | '\\') || (quote.is_none() && *next == ' ')) {
                        Some(kept) => word.push(kept),
                        None => word.push('\\'),
                    }
                }
                (ch, Some(open)) if ch == open => quote = None,
                ('"' | '\'', None) => quote = Some(ch),
                (ch, None) if ch.is_whitespace() => break,
                (ch, _) => word.push(ch),
            }
        }
        if quote.is_some() {
            return None;
        }
        words.push(word);
    }
}
