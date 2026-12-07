use super::{CrashKind, DevCrash, DevCrashParseError, parse};
use std::time::Duration;

#[test]
fn each_kind_parses_with_the_default_delay() {
    for (text, kind) in [
        ("access-violation", CrashKind::AccessViolation),
        ("segfault", CrashKind::AccessViolation),
        ("stack-overflow", CrashKind::StackOverflow),
        ("abort", CrashKind::Abort),
        ("panic", CrashKind::Panic),
    ] {
        assert_eq!(
            parse(text),
            Ok(DevCrash {
                kind,
                delay: Duration::from_secs(3)
            }),
            "{text}"
        );
    }
}

#[test]
fn a_delay_after_the_at_sign_overrides_the_default() {
    assert_eq!(
        parse(" Stack-Overflow @ 0 "),
        Ok(DevCrash {
            kind: CrashKind::StackOverflow,
            delay: Duration::ZERO
        })
    );
    assert_eq!(parse("abort@20").map(|c| c.delay), Ok(Duration::from_secs(20)));
}

#[test]
fn an_unknown_kind_or_a_bad_delay_is_refused() {
    assert!(matches!(parse("explode"), Err(DevCrashParseError::UnknownKind(_))));
    assert!(matches!(parse(""), Err(DevCrashParseError::UnknownKind(_))));
    assert!(matches!(parse("abort@soon"), Err(DevCrashParseError::BadDelay(_))));
    assert!(matches!(parse("abort@-1"), Err(DevCrashParseError::BadDelay(_))));
}
