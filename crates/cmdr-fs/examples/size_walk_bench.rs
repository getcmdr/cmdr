//! Times the size walk (`dir_read::walk_sizes`, what a copy scan and "calculate size" total a
//! local folder with) against the same walk reading each file on its own, so the numbers in
//! `docs/notes/windows-port/size-walk-bulk-listing-2026-12.md` stay re-runnable. Dev-only.
//!
//! ```sh
//! cargo run --release -p cmdr-fs --example size_walk_bench -- <folder> [runs]
//! cargo run --release -p cmdr-fs --example size_walk_bench -- gen <new-folder>
//! ```
//!
//! The first run of each walk warms the cache and isn't counted; the rest alternate. It prints
//! each walk's median and its totals, so a size the folder's records hold differently shows.
//! `gen` writes 100,000 files of 15 bytes in 100 folders.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a measurement harness prints its measurements"
)]

use std::path::Path;
use std::time::Duration;

use cmdr_fs::dir_read::{Walk, walk, walk_sizes};
use cmdr_fs::file_identity::SeenNodes;
use cmdr_fs::rt;

/// How one of the compared walks starts.
type Start = fn(&Path) -> Walk;

#[derive(Debug, Default, PartialEq, Eq)]
struct Totals {
    files: usize,
    folders: usize,
    bytes: u64,
    /// Each node once, however many names it has.
    on_disk: u64,
    unreadable: usize,
}

fn total(walk: Walk) -> (Totals, Duration) {
    let start = rt::now();
    let mut totals = Totals::default();
    let mut seen = SeenNodes::default();
    for entry in walk {
        let Ok(entry) = entry else {
            totals.unreadable += 1;
            continue;
        };
        if entry.file_type().is_dir() {
            totals.folders += 1;
        } else if entry.file_type().is_file() {
            let Ok(sized) = entry.sized() else {
                totals.unreadable += 1;
                continue;
            };
            totals.files += 1;
            totals.bytes += sized.len();
            if entry.is_first_sighting(&sized, &mut seen) {
                totals.on_disk += sized.len();
            }
        }
    }
    (totals, rt::since(start))
}

fn generate(root: &Path) -> std::io::Result<()> {
    std::fs::create_dir(root)?;
    for folder in 0..100 {
        let folder = root.join(format!("folder-{folder:03}"));
        std::fs::create_dir(&folder)?;
        for file in 0..1_000 {
            std::fs::write(folder.join(format!("file-{file:04}.txt")), b"fifteen bytes.\n")?;
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["gen", root] => generate(Path::new(root)).expect("write the fixture"),
        [root] => compare(Path::new(root), 5),
        [root, runs] => compare(Path::new(root), runs.parse().expect("a number of runs")),
        _ => {
            eprintln!("usage: size_walk_bench <folder> [runs] | size_walk_bench gen <new-folder>");
            std::process::exit(2);
        }
    }
}

fn compare(root: &Path, runs: usize) {
    let walks: [(&str, Start); 2] = [
        ("one read per file", |root| walk(root)),
        ("size walk", |root| walk_sizes(root)),
    ];
    let mut times = [Vec::new(), Vec::new()];
    let mut totals = [Totals::default(), Totals::default()];
    for run in 0..=runs.max(1) {
        for (at, (name, start)) in walks.iter().enumerate() {
            let (found, took) = total(start(root));
            println!("run {run}, {name}: {took:?}");
            totals[at] = found;
            if run > 0 {
                times[at].push(took);
            }
        }
    }
    for (at, (name, _)) in walks.iter().enumerate() {
        times[at].sort();
        println!("{name}: median {:?}, {:?}", times[at][times[at].len() / 2], totals[at]);
    }
    if totals[0] != totals[1] {
        println!("the two disagree: a file held open for writing, or a hard link written through another name");
    }
}
