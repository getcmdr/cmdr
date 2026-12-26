//! Against the real Credential Manager (a CI runner and an interactive session have a vault).
//! Its own file so CodeQL leaves its test passwords out: the macOS-target analysis reads this
//! Windows-only module without its cfgs, so an inline `#[cfg(test)]` module would count as shipped
//! code (`.github/codeql/codeql-config.yml`).

use super::*;

/// A target nobody dials, deleted on drop, so a run leaves nothing in the vault.
struct TestTarget(String);

impl TestTarget {
    fn new(tag: &str) -> Self {
        Self(format!("cmdr-test-{tag}-{}.invalid", std::process::id()))
    }
}

impl Drop for TestTarget {
    fn drop(&mut self) {
        let _ = forget(&self.0);
    }
}

#[test]
fn a_saved_sign_in_answers_its_account_and_never_its_password() {
    let target = TestTarget::new("roundtrip");
    save(&target.0, "test_user_1", "12345678").expect("Credential Manager took the sign-in");
    assert_eq!(saved_account(&target.0).as_deref(), Some("test_user_1"));
    save(&target.0, "test_user_2", "87654321").expect("a second save replaces the first");
    assert_eq!(saved_account(&target.0).as_deref(), Some("test_user_2"));
    assert_eq!(forget(&target.0), Ok(true));
    assert_eq!(saved_account(&target.0), None);
    assert_eq!(forget(&target.0), Ok(false));
}
