//! Which images a pass leaves out because their bytes are only in the cloud (`online_only.rs` decides).
//! A leaf: the enrich core and the pool read it, and neither needs to know how it was decided.

use std::collections::HashMap;

use crate::media_index::paths::parent_dir;

/// The images of one pass that it leaves out, by their position in the pass's list.
#[derive(Default)]
pub(crate) struct LeftOut {
    /// One flag per image, or empty when none is left out.
    flags: Vec<bool>,
}

impl LeftOut {
    /// Whether the image at `index` is left out.
    pub(crate) fn contains(&self, index: usize) -> bool {
        self.flags.get(index).copied().unwrap_or(false)
    }

    /// What the pass does work on: everything in `images` that isn't left out.
    pub(crate) fn rest<'a, T>(&'a self, images: &'a [T]) -> impl Iterator<Item = &'a T> {
        images
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.contains(*index))
            .map(|(_, image)| image)
    }

    /// Leaves out the image at `index` of the pass's `of` images.
    pub(super) fn insert(&mut self, index: usize, of: usize) {
        if self.flags.is_empty() {
            self.flags = vec![false; of];
        }
        self.flags[index] = true;
    }
}

/// Counts one more photo in its folder, allocating the folder's name on its first.
pub(super) fn count_in_folder(per_folder: &mut HashMap<String, u64>, path: &str) {
    let dir = parent_dir(path);
    match per_folder.get_mut(dir) {
        Some(count) => *count += 1,
        None => {
            per_folder.insert(dir.to_string(), 1);
        }
    }
}
