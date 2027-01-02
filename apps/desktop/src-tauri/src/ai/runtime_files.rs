//! What the llama-server runtime is made of: the names its files go by, and the ones it can't do without.

/// Binary filename for the llama-server executable.
pub(super) const LLAMA_SERVER_BINARY: &str = "llama-server";

/// A library llama-server can't start without, under the name it loads it by: the bundle holds each
/// library under that name alone (`download-llama-server.go`). Installs from when it held three
/// names per library have this one too.
pub(super) const REQUIRED_DYLIB: &str = "libllama.0.dylib";

/// Whether `name` is a runtime file's, directly in its folder, in any case: most Mac drives open
/// `libllama.0.DYLIB` under its usual name, so it has to be checked like it. Keeps a stray file in the bundle, the
/// pin, or a record from ever landing on a model, the AI state, or outside the folder.
pub(super) fn is_runtime_file(name: &str) -> bool {
    name.eq_ignore_ascii_case(LLAMA_SERVER_BINARY) || (is_dylib(name) && !name.contains(['/', '\\']))
}

pub(super) fn is_dylib(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".dylib")
}
