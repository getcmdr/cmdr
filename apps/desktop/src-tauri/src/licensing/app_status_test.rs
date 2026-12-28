use super::*;

/// The title's words live in the catalog now, so these three pin the part
/// this function still owns: WHICH key each licence status maps to. They also
/// hold the locale lock and pin English, because `menu_t` reads a
/// process-wide catalog that another test writes — unpinned, they'd assert
/// English on a contributor's Hungarian Mac and fail.
#[test]
fn test_get_window_title_personal() {
    let _guard = crate::intl::native_strings::lock_active_locale_for_tests();
    crate::intl::set_language_preference(Some("en".to_string()));
    let status = AppStatus::Personal {
        show_commercial_reminder: false,
    };
    assert_eq!(get_window_title(&status), "Cmdr – Personal use only");
}

#[test]
fn test_get_window_title_personal_with_reminder() {
    let _guard = crate::intl::native_strings::lock_active_locale_for_tests();
    crate::intl::set_language_preference(Some("en".to_string()));
    let status = AppStatus::Personal {
        show_commercial_reminder: true,
    };
    assert_eq!(get_window_title(&status), "Cmdr – Personal use only");
}

#[test]
fn test_get_window_title_commercial() {
    let status = AppStatus::Commercial {
        license_type: LicenseType::CommercialSubscription,
        organization_name: Some("Test Corp".to_string()),
        expires_at: Some("2027-01-01".to_string()),
    };
    assert_eq!(get_window_title(&status), "Cmdr");
}

#[test]
fn test_get_window_title_commercial_perpetual() {
    let status = AppStatus::Commercial {
        license_type: LicenseType::CommercialPerpetual,
        organization_name: None,
        expires_at: None,
    };
    assert_eq!(get_window_title(&status), "Cmdr");
}

#[test]
fn test_get_window_title_expired() {
    let _guard = crate::intl::native_strings::lock_active_locale_for_tests();
    crate::intl::set_language_preference(Some("en".to_string()));
    let status = AppStatus::Expired {
        organization_name: Some("Old Corp".to_string()),
        expired_at: "2026-01-01".to_string(),
        show_modal: true,
    };
    assert_eq!(get_window_title(&status), "Cmdr – Personal use only");
}

#[test]
fn test_license_type_serialization() {
    assert_eq!(
        serde_json::to_string(&LicenseType::CommercialSubscription).unwrap(),
        "\"commercial_subscription\""
    );
    assert_eq!(
        serde_json::to_string(&LicenseType::CommercialPerpetual).unwrap(),
        "\"commercial_perpetual\""
    );
}

#[test]
fn test_app_status_personal_serialization() {
    let status = AppStatus::Personal {
        show_commercial_reminder: true,
    };
    let json = serde_json::to_string(&status).unwrap();
    assert!(json.contains("\"type\":\"personal\""));
    assert!(json.contains("\"showCommercialReminder\":true"));
}

#[test]
fn test_app_status_commercial_serialization() {
    let status = AppStatus::Commercial {
        license_type: LicenseType::CommercialSubscription,
        organization_name: Some("Acme".to_string()),
        expires_at: Some("2027-01-01".to_string()),
    };
    let json = serde_json::to_string(&status).unwrap();
    assert!(json.contains("\"type\":\"commercial\""));
    // Fields are camelCase due to serde rename_all
    assert!(json.contains("Acme"));
    assert!(json.contains("commercial_subscription")); // LicenseType is snake_case
}

#[test]
fn test_app_status_expired_serialization() {
    let status = AppStatus::Expired {
        organization_name: None,
        expired_at: "2026-01-01".to_string(),
        show_modal: true,
    };
    let json = serde_json::to_string(&status).unwrap();
    assert!(json.contains("\"type\":\"expired\""));
    // Fields are camelCase due to serde rename_all on AppStatus
    assert!(json.contains("2026-01-01"));
    assert!(json.contains("true")); // showModal value
}

#[test]
fn test_cached_license_status_round_trip() {
    let cached = CachedLicenseStatus {
        status: "active".to_string(),
        license_type: Some(LicenseType::CommercialSubscription),
        organization_name: Some("Test Inc".to_string()),
        expires_at: Some("2027-06-15".to_string()),
        cached_at: 1704067200,
    };

    let json = serde_json::to_string(&cached).unwrap();
    let deserialized: CachedLicenseStatus = serde_json::from_str(&json).unwrap();

    assert_eq!(deserialized.status, "active");
    assert_eq!(deserialized.license_type, Some(LicenseType::CommercialSubscription));
    assert_eq!(deserialized.organization_name, Some("Test Inc".to_string()));
    assert_eq!(deserialized.expires_at, Some("2027-06-15".to_string()));
    assert_eq!(deserialized.cached_at, 1704067200);
}

#[test]
fn test_failed_validation_recently() {
    // Never failed
    assert!(!failed_validation_recently(0, 1_000_000));
    // Failed just now
    assert!(failed_validation_recently(1_000_000, 1_000_000));
    // Failed inside the cooldown window
    assert!(failed_validation_recently(
        1_000_000,
        1_000_000 + FAILED_VALIDATION_RETRY_COOLDOWN_SECS - 1
    ));
    // Failed exactly at the cooldown boundary: retry allowed
    assert!(!failed_validation_recently(
        1_000_000,
        1_000_000 + FAILED_VALIDATION_RETRY_COOLDOWN_SECS
    ));
}

#[test]
fn test_commercial_reminder_interval_is_30_days() {
    // Verify the constant is 30 days in seconds
    assert_eq!(COMMERCIAL_REMINDER_INTERVAL_SECS, 30 * 24 * 60 * 60);
}

#[test]
fn test_expired_status_structure() {
    // Test that expired status has correct structure
    let status = AppStatus::Expired {
        organization_name: Some("Expired Corp".to_string()),
        expired_at: "2026-01-01T00:00:00Z".to_string(),
        show_modal: true,
    };
    assert!(matches!(status, AppStatus::Expired { show_modal: true, .. }));

    let status_no_modal = AppStatus::Expired {
        organization_name: Some("Expired Corp".to_string()),
        expired_at: "2026-01-01T00:00:00Z".to_string(),
        show_modal: false,
    };
    assert!(matches!(status_no_modal, AppStatus::Expired { show_modal: false, .. }));
}

#[test]
fn test_commercial_status_structure() {
    // Test commercial subscription
    let subscription = AppStatus::Commercial {
        license_type: LicenseType::CommercialSubscription,
        organization_name: Some("Test Corporation".to_string()),
        expires_at: Some("2027-01-10T00:00:00Z".to_string()),
    };
    if let AppStatus::Commercial { organization_name, .. } = subscription {
        assert_eq!(organization_name, Some("Test Corporation".to_string()));
    }

    // Test commercial perpetual
    let perpetual = AppStatus::Commercial {
        license_type: LicenseType::CommercialPerpetual,
        organization_name: Some("Perpetual Inc.".to_string()),
        expires_at: None,
    };
    if let AppStatus::Commercial { expires_at, .. } = perpetual {
        assert_eq!(expires_at, None);
    }
}
