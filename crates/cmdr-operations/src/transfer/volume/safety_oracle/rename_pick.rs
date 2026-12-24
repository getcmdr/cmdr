//! Which names a Rename in a transfer may pick, so the plan leaves a
//! landing it can't predict unjudged (`../DETAILS.md` § "The step oracle").

use super::{leaf, parent};
use cmdr_fs::name_fold::composed;
use cmdr_fs::numbered_names::{numbered_name, split_extension, split_sequence};

/// Whether `path`, or a folder it sits under, is a ` (N)` name a Rename of
/// the clash at `root` could pick (`unique_name.rs`' candidates: a file keeps
/// its extension last, a folder numbers at the end).
pub(in super::super) fn may_be_a_rename_pick<'a>(path: &'a str, root: &'a str, is_dir: bool) -> bool {
    // A file's extension follows its last dot, unless that dot leads the name.
    let split = |name: &'a str| -> (&'a str, Option<&'a str>) {
        match name.rsplit_once('.') {
            Some((stem, ext)) if !is_dir && !stem.is_empty() => (stem, Some(ext)),
            _ => (name, None),
        }
    };
    let (stem, ext) = split(leaf(root));
    let (base, first) = split_sequence(stem);
    let folder = parent(root);
    let mut at = path;
    loop {
        if parent(at) == folder && at != root {
            let (candidate_stem, candidate_ext) = split(leaf(at));
            let (candidate_base, next) = split_sequence(candidate_stem);
            let counter = next.saturating_sub(1);
            if candidate_base == base
                && candidate_ext == ext
                && counter >= first
                && numbered_name(base, ext, counter) == leaf(at)
            {
                return true;
            }
        }
        if at == "/" || parent(at) == at {
            return false;
        }
        at = parent(at);
    }
}

/// Whether `name` is a ` (N)` name of `taken`, as a Rename picks one beside it:
/// `x (2).txt` for `x.txt` or `x (1).txt`. Inside an archive the number always
/// goes on the whole name, so `x (1) (1).txt` counts too. In any Unicode form.
pub(in super::super) fn is_numbered_of(name: &str, taken: &str, is_dir: bool) -> bool {
    let (name, taken) = (composed(name), composed(taken));
    let split = |name| if is_dir { (name, None) } else { split_extension(name) };
    let ((stem, extension), (taken_stem, taken_extension)) = (split(&name), split(&taken));
    let (base, next) = split_sequence(stem);
    let (taken_base, first) = split_sequence(taken_stem);
    base.len() < stem.len()
        && extension == taken_extension
        && (base == taken_stem || (base == taken_base && next > first))
}
