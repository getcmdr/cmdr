//! What an organization GIVES Cmdr through the same managed layer: its license (`LicenseKey`). ❗
//! Beside [`super::ManagedPolicy`], never in it, so "policy only restricts" stays true: nothing
//! here locks, refuses, or reaches the policy's view, summary, or security log entry.
//!
//! The value is a credential. It leaves this module only as [`ManagedLicenseKey`], which can't be
//! printed or serialized, and only `licensing` opens it.

use super::keys::LICENSE_KEY;
use super::source::ManagedPrefsSource;

/// What the forced layer says about the license.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProvisionedLicense {
    /// A full license key or a short code. Not checked here.
    Key(ManagedLicenseKey),
    /// `LicenseKey` is forced to something that can't be a key (blank, or not a string). The
    /// license is still the organization's to manage, so it reads as a key that doesn't work.
    Unreadable,
}

/// The managed key's text. ❌ Never give it `Display`, `Serialize`, or `specta::Type`: those are how
/// it would reach a log line, a report, or a window.
#[derive(Clone, PartialEq, Eq)]
pub struct ManagedLicenseKey(String);

impl ManagedLicenseKey {
    /// The key itself, for the signature check and the exchange. ❌ Never into a message.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for ManagedLicenseKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ManagedLicenseKey(redacted)")
    }
}

/// Reads `LicenseKey` from the forced layer. ❗ Only through [`ManagedPrefsSource`], which answers
/// forced values alone, so nothing a program writes into the person's own preferences counts.
/// Whitespace goes, since a key pasted from an email wraps. ❌ A warning never quotes the value.
pub(super) fn read_license(source: &dyn ManagedPrefsSource, warnings: &mut Vec<String>) -> Option<ProvisionedLicense> {
    let value = source.forced_value(LICENSE_KEY)?;
    let key: String = value.as_string().unwrap_or_default().split_whitespace().collect();
    if key.is_empty() {
        warnings.push(format!(
            "{LICENSE_KEY} is empty or isn't text; no license comes from it"
        ));
        return Some(ProvisionedLicense::Unreadable);
    }
    Some(ProvisionedLicense::Key(ManagedLicenseKey(key)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_policy::keys::{Parsed, parse, restricting};
    use crate::managed_policy::source::FakeSource;
    use crate::managed_policy::{ManagedPolicy, ManagedPolicyView};
    use crate::test_support::capture_logs;
    use plist::Value;

    const MADE_UP: &str = "CMDR-TEST-TEST-TEST";

    fn parse_one(value: Value) -> Parsed {
        parse(&FakeSource::with(&[(LICENSE_KEY, value)]))
    }

    #[test]
    fn a_forced_key_is_read_without_its_whitespace() {
        let parsed = parse_one(Value::String(" CMDR-TEST-\n  TEST-TEST\t".into()));
        let Some(ProvisionedLicense::Key(key)) = parsed.license else {
            panic!("a key");
        };
        assert_eq!(key.expose(), MADE_UP);
        assert!(parsed.warnings.is_empty());
        assert_eq!(parse(&FakeSource::default()).license, None);
    }

    #[test]
    fn a_license_restricts_nothing_and_shows_nowhere_in_the_policy() {
        let policy = parse_one(Value::String(MADE_UP.into())).policy;
        assert!(!policy.is_managed());
        assert!(restricting(&policy).is_empty());
        assert_eq!(
            ManagedPolicyView::from(&policy),
            ManagedPolicyView::from(&ManagedPolicy::default())
        );
    }

    /// Still managed: the person's own license doesn't step in for a profile IT got wrong. The
    /// warning says which key, never what's in it.
    #[test]
    fn a_blank_or_wrong_typed_value_is_managed_but_unreadable() {
        for value in [
            Value::String(String::new()),
            Value::String(" \n".into()),
            Value::Boolean(true),
            Value::Data(MADE_UP.as_bytes().to_vec()),
            Value::Array(vec![Value::String(MADE_UP.into())]),
        ] {
            let parsed = parse_one(value.clone());
            assert_eq!(parsed.license, Some(ProvisionedLicense::Unreadable), "{value:?}");
            let [warning] = &parsed.warnings[..] else {
                panic!("one warning for {value:?}: {:?}", parsed.warnings);
            };
            assert!(warning.contains(LICENSE_KEY));
            assert!(!warning.contains(MADE_UP));
        }
    }

    #[test]
    fn the_key_reaches_no_log_line_and_no_debug_text() {
        let (parsed, logs) = capture_logs(|| parse_one(Value::String(MADE_UP.into())));
        assert!(!format!("{parsed:?}").contains(MADE_UP));
        assert!(logs.is_empty(), "a known key isn't called unknown");
    }
}
