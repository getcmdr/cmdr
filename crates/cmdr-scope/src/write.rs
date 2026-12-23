//! A folder's path, written as the line that means it.

use crate::rule::Action;
use crate::scope::ScopeContext;

/// Why no line can name a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UnwritableFolder {
    /// The path isn't a volume's own: `/`-rooted, with no empty, `.`, or `..` part, and no NUL.
    #[error("the path isn't one a volume can hold")]
    NotAVolumePath,
    /// The volume isn't the boot one, and the context has no name to write between the brackets.
    #[error("the volume has no name to write")]
    UnnamedVolume,
}

/// The line that means the folder at `path` on `ctx.volume`, and what's in it, and nothing else.
///
/// `path` is the volume's own, as [`Scope::evaluate`](crate::Scope::evaluate) takes it. What the grammar
/// gives a meaning is escaped, and nothing more, since people read these lines. A folder in the home
/// folder is written from `~`, and one on another volume from its `[name]`.
///
/// ⚠️ A name shared by several volumes means them all, which covers a share at each of its addresses.
/// Telling two drives of one name apart is the caller's to do in `ctx.volumes`.
pub fn folder_line(action: Action, path: &str, ctx: &ScopeContext<'_>) -> Result<String, UnwritableFolder> {
    let below = path.strip_prefix('/').ok_or(UnwritableFolder::NotAVolumePath)?;
    let below = match below.strip_suffix('/') {
        Some("") | None => below,
        Some(below) => below,
    };
    let names_a_place = |part: &str| !matches!(part, "" | "." | "..") && !part.contains('\0');
    if !below.is_empty() && !below.split('/').all(names_a_place) {
        return Err(UnwritableFolder::NotAVolumePath);
    }

    let mut line = String::from(match action {
        Action::Include => "",
        Action::Exclude => "!",
    });
    if ctx.volume == ctx.boot_volume {
        match ctx.home.and_then(|home| below_home(below, home)) {
            Some(below_home) => {
                line.push_str("~/");
                push_path(&mut line, below_home);
            }
            None => {
                line.push('/');
                push_path(&mut line, below);
            }
        }
        return Ok(line);
    }
    let label = ctx
        .volumes
        .iter()
        .find(|volume| volume.id == ctx.volume)
        .map(|volume| volume.label)
        .filter(|label| !label.trim().is_empty())
        .ok_or(UnwritableFolder::UnnamedVolume)?;
    line.push('[');
    for c in label.chars() {
        push_char(&mut line, c, matches!(c, '\\' | ']'));
    }
    line.push_str("]/");
    push_path(&mut line, below);
    Ok(line)
}

/// `below` (a path without its leading `/`) from the home folder down, or `None` when it's elsewhere.
fn below_home<'a>(below: &'a str, home: &str) -> Option<&'a str> {
    let home = home.trim_matches('/');
    if home.is_empty() {
        return None;
    }
    match below.strip_prefix(home)? {
        "" => Some(""),
        rest => rest.strip_prefix('/'),
    }
}

/// Write a path that follows a `/`, so nothing in it is at the start of the line.
fn push_path(line: &mut String, path: &str) {
    let mut chars = path.chars().peekable();
    let mut after_blank = false;
    while let Some(c) = chars.next() {
        let escaped = match c {
            '\\' | '*' | '?' => true,
            // A blank before it makes it a comment.
            '#' => after_blank,
            // The end of a line is trimmed, up to a blank that's escaped.
            c => c.is_whitespace() && chars.peek().is_none(),
        };
        push_char(line, c, escaped);
        after_blank = c.is_whitespace();
    }
}

fn push_char(line: &mut String, c: char, escaped: bool) {
    match c {
        // A line can't hold one of these as it is.
        '\n' | '\r' => line.push_str(&c.escape_unicode().to_string()),
        _ => {
            if escaped {
                line.push('\\');
            }
            line.push(c);
        }
    }
}

#[cfg(test)]
mod tests;
