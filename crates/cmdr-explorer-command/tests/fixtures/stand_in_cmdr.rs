//! `Cmdr.exe`'s stand-in for `dll.rs`: writes the arguments it got, one per line, to
//! `arguments.txt` beside itself, through a rename so a reader never sees half a file.

fn main() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let partial = exe.with_file_name("arguments.partial");
    std::fs::write(&partial, arguments.join("\n"))?;
    std::fs::rename(partial, exe.with_file_name("arguments.txt"))
}
