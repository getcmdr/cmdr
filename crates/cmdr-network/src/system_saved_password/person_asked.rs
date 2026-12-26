//! The proof that a person's action is behind a read of the password macOS saved.
//!
//! ❗ A leaf file: Rust lets a module's children see its private fields, so ❌ no `mod` here, and
//! ❌ no `Default`, `Deserialize`, or `From`. That leaves [`PersonAsked::just_now`] as the one way
//! to make one, which the root `clippy.toml` refuses everywhere but in the commands' own file.

/// Proof that a person's action sent the call that reads the password macOS saved: the consent
/// dialog it raises would be a surprise anywhere else. A background thread, a prefetch, an upgrade
/// sweep, or a launch path has none to pass.
pub struct PersonAsked(());

impl PersonAsked {
    /// ❗ Only in a command that a person's click or key press sends, and only for that one call.
    pub fn just_now() -> Self {
        Self(())
    }

    /// For a test whose read finds nothing to open a window for.
    #[cfg(test)]
    pub(crate) fn in_a_test() -> Self {
        Self(())
    }
}
