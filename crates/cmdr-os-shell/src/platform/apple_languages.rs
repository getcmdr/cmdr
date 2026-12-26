//! Which languages the person reads, in their order.

/// The user's UI languages, most-preferred first, straight from
/// `NSUserDefaults.AppleLanguages`. The ORDER is the user's own fallback plan,
/// so keep it: a caller walks it to find the first language it has.
pub fn apple_languages() -> Vec<String> {
    use objc2_foundation::{NSString, NSUserDefaults};

    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str("AppleLanguages");
    let Some(array) = defaults.stringArrayForKey(&key) else {
        return vec!["en".to_string()];
    };
    array.iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_languages_returns_at_least_one_entry() {
        // On any macOS host, `AppleLanguages` always has a value (the OS seeds
        // it at first login). Empty here would mean our `NSUserDefaults` read
        // misfired and we'd silently always pick the English fallback.
        let langs = apple_languages();
        assert!(!langs.is_empty(), "AppleLanguages should never be empty on macOS");
    }
}
