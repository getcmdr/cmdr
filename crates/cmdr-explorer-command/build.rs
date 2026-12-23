//! Silences one MSVC linker warning on the DLL: LNK4104 wants the two COM exports kept out of an
//! import library. Nobody links against this DLL, and Rust has no way to mark an export `PRIVATE`.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        println!("cargo::rustc-link-arg-cdylib=/IGNORE:4104");
    }
}
