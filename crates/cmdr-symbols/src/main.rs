//! Writes the symbol file of an unstripped Mac executable. The release runs it right before it
//! strips the executable (`scripts/strip-mac-binary.sh`).
//!
//! ```text
//! cargo run --release --locked -p cmdr-symbols --bin cmdr-write-symbols -- <executable> <symbol file> [<sizes.json>]
//! ```
//!
//! It reads the whole file back before it reports success: every function must come out under its
//! own name, through the same code the app runs at a panic. Exits 1 if anything is off, 2 on bad
//! usage. The sizes file says how much machine code each crate is behind, for the size budget.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command-line tool: its verdict is its output"
)]

mod sizes;

use cmdr_symbols::{Functions, encode, functions_of_file, names_at};

/// Fewer functions than this means the executable was stripped already, and the app would ship
/// with a symbol file that names nothing. 0.66.0 has about 216,000.
const MIN_FUNCTIONS: usize = 10_000;

/// Developer-only code a release must not carry, by the start of its functions' names: specta's
/// description of every command, for `bindings.ts`, was 9.9 MB of the app and ran at each launch.
const DEVELOPER_ONLY: [&str; 1] = ["cmdr_lib::ipc::collect_all_types"];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (executable, out, sizes) = match args.as_slice() {
        [executable, out] => (executable, out, None),
        [executable, out, sizes] => (executable, out, Some(sizes)),
        _ => {
            eprintln!("Usage: cmdr-write-symbols <executable> <symbol file> [<sizes.json>]");
            std::process::exit(2);
        }
    };
    match write(executable, out, sizes) {
        Ok(line) => println!("{line}"),
        Err(problem) => {
            eprintln!("{executable}: {problem}");
            std::process::exit(1);
        }
    }
}

fn write(executable: &str, out: &str, sizes: Option<&String>) -> Result<String, String> {
    let binary = std::fs::read(executable).map_err(|e| format!("couldn't read it: {e}"))?;
    let read = functions_of_file(&binary)
        .ok_or("not a thin 64-bit Mach-O executable with a symbol table (a universal one needs a file per CPU)")?;
    if read.functions.len() < MIN_FUNCTIONS {
        return Err(format!(
            "only {} named functions, so it's stripped already. Write the symbol file before stripping.",
            read.functions.len()
        ));
    }
    if let Some((_, name)) = read
        .functions
        .iter()
        .find(|(_, name)| DEVELOPER_ONLY.iter().any(|start| name.starts_with(start)))
    {
        return Err(format!(
            "it holds {name}, which only a test or a debug build may have (`apps/desktop/src-tauri/src/ipc.rs`)"
        ));
    }
    let file = encode(read.uuid, read.text_end, &read.functions).map_err(|e| format!("couldn't encode: {e}"))?;
    check(&file, &read)?;
    std::fs::write(out, &file).map_err(|e| format!("couldn't write {out}: {e}"))?;
    if let Some(path) = sizes {
        std::fs::write(path, sizes::by_crate(&read)).map_err(|e| format!("couldn't write {path}: {e}"))?;
    }
    Ok(format!(
        "{out}: {} functions in {} bytes",
        read.functions.len(),
        file.len()
    ))
}

/// Every function's first and last byte must read back as that function.
fn check(file: &[u8], read: &Functions) -> Result<(), String> {
    let starts = read.functions.iter().map(|&(start, _)| start);
    let ends = starts.clone().skip(1).chain([read.text_end]);
    let offsets: Vec<u64> = starts
        .zip(ends)
        .flat_map(|(start, end)| [u64::from(start), u64::from(end.saturating_sub(1))])
        .collect();
    let names = names_at(file, read.uuid, &offsets).ok_or("the symbol file doesn't read back")?;
    for (index, (start, name)) in read.functions.iter().enumerate() {
        for found in names.iter().skip(index * 2).take(2) {
            if found.as_ref().map(|found| found.name.as_str()) != Some(name.as_str()) {
                return Err(format!("{name} at {start:#x} reads back as {found:?}"));
            }
        }
    }
    Ok(())
}
