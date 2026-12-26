//! Extracting an archive: the person names the archive FILE and a folder, and what's in
//! it lands there as one ordinary copy.
//!
//! - `start.rs`: [`Operations::start_extract`](crate::Operations::start_extract), which
//!   finds the archive's volume and registers the copy.
//! - `plan.rs`: what the operation does once its turn comes. It reads the archive and
//!   settles which copy this is: which sources, under which name.
//! - `examine.rs`: what an extract would do, for the dialog.
//!
//! ❗ Everything about WHERE it lands is `plan.rs`'s, ❌ never the start's: two
//! same-named archives can wait in one queue, and only the second one's turn sees the
//! folder the first one made. `DETAILS.md` § "Extracting a whole archive".

mod examine;
mod plan;
mod start;

#[cfg(all(test, unix))] // On `test_support`'s disk.
mod ending_tests;
#[cfg(all(test, unix))] // On `test_support`'s disk.
mod examine_tests;
#[cfg(all(test, unix))] // On `test_support`'s disk.
mod hostile_tests;
#[cfg(all(test, unix))] // On `test_support`'s disk.
mod landing_tests;
#[cfg(all(test, unix))] // On `test_support`'s disk.
mod link_tests;
#[cfg(all(test, unix))] // On `test_support`'s disk.
mod new_folder_tests;
#[cfg(all(test, unix))] // A real folder of links and POSIX names, on `LocalPosixVolume`.
mod test_support;
