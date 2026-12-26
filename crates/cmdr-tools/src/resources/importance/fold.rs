//! Folding a ranking: a folder that scored close to one above it goes into that one's row.

use super::{CLEARLY_HIGHER, RankedFolder};

/// Fold near-duplicate descendants into the folder above them, over a list ranked
/// highest first. A row folds into a kept ancestor (same volume) unless it scores at
/// least [`CLEARLY_HIGHER`] above it; the ancestor's `folded` counts it (plus whatever
/// had folded into it). Rows keep their ranked order.
///
/// Some folders never absorb, so their children keep their own rows: the `under`
/// folder the caller asked about (listing its children is what asking means), and
/// `$HOME`, its ancestors, and a volume root, which would otherwise swallow
/// `Documents` and friends into one generic row. Their children's own descendants
/// still fold into them.
pub(crate) fn collapse_descendants(ranked: Vec<RankedFolder>, under: Option<&str>, home: &str) -> Vec<RankedFolder> {
    let anchor = under.map(|u| u.trim_end_matches('/'));
    let home = home.trim_end_matches('/');
    let absorbs = |folder: &RankedFolder| {
        let path = folder.path.trim_end_matches('/');
        !path.is_empty()
            && anchor.is_none_or(|a| !path.eq_ignore_ascii_case(a))
            && !(home == path || is_strictly_under(home, path))
    };
    let mut kept: Vec<RankedFolder> = Vec::new();
    for mut row in ranked {
        // A kept ancestor ranks at or above this row, so this row can't be clearly higher.
        if let Some(ancestor) = kept
            .iter_mut()
            .find(|k| k.volume_id == row.volume_id && absorbs(k) && is_strictly_under(&row.path, &k.path))
        {
            ancestor.folded += 1 + row.folded;
            continue;
        }
        // Kept descendants that ranked above this row only by a hair fold into it.
        if absorbs(&row) {
            kept.retain(|k| {
                let near_duplicate = k.volume_id == row.volume_id
                    && is_strictly_under(&k.path, &row.path)
                    && k.score < row.score + CLEARLY_HIGHER;
                if near_duplicate {
                    row.folded += 1 + k.folded;
                }
                !near_duplicate
            });
        }
        kept.push(row);
    }
    kept
}

/// Whether `path` sits strictly below `ancestor` (`/` is everything's ancestor).
fn is_strictly_under(path: &str, ancestor: &str) -> bool {
    path.strip_prefix(ancestor.trim_end_matches('/'))
        .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
}
