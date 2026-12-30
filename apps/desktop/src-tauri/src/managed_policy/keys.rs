//! The key names and the one pure parse from a source to a [`ManagedPolicy`]. The ONLY place a key
//! name is spelled in Rust. Parse rules: `DETAILS.md` § Value parsing.

use super::provisioning::{self, ProvisionedLicense};
use super::source::ManagedPrefsSource;
use super::{AgentGrantPlace, AgentPolicy, HostPattern, ManagedPolicy, UpdateCeiling};

pub const DISABLE_USAGE_STATS: &str = "DisableUsageStats";
pub const DISABLE_CRASH_AND_ERROR_REPORTS: &str = "DisableCrashAndErrorReports";
pub const DISABLE_AUTOMATIC_UPDATE_CHECKS: &str = "DisableAutomaticUpdateChecks";
pub const DISABLE_UPDATES: &str = "DisableUpdates";
pub const MAX_UPDATE_VERSION: &str = "MaxUpdateVersion";
pub const DISABLE_AI: &str = "DisableAI";
pub const DISABLE_CLOUD_AI: &str = "DisableCloudAI";
pub const ALLOWED_CLOUD_AI_HOSTS: &str = "AllowedCloudAIHosts";
pub const DISABLE_SECURITY_LOG_OPT_OUT: &str = "DisableSecurityLogOptOut";
pub const REQUIRE_SMB_ENCRYPTION: &str = "RequireSMBEncryption";
pub const DISABLE_FOLDER_VISITS: &str = "DisableFolderVisits";
pub const DISABLE_AGENT_ACCESS: &str = "DisableAgentAccess";
pub const DISABLE_AGENT_GRANTS: &str = "DisableAgentGrants";
pub const DISABLE_AGENT_GRANT_CONTENTS: &str = "DisableAgentGrantContents";
pub const ALLOWED_AGENT_GRANT_PLACES: &str = "AllowedAgentGrantPlaces";
pub const DISABLE_AGENT_GRANT_DEFAULTS: &str = "DisableAgentGrantDefaults";

/// The one key that gives Cmdr something instead of restricting it: the organization's license.
/// ❗ Not in [`ALL_KEYS`] and no part of [`ManagedPolicy`], so "policy only restricts" stays true;
/// `provisioning.rs` reads it.
pub const LICENSE_KEY: &str = "LicenseKey";

/// Every key that restricts. The drift guard compares the sample profile and `/trust` against it.
pub const ALL_KEYS: [&str; 16] = [
    DISABLE_USAGE_STATS,
    DISABLE_CRASH_AND_ERROR_REPORTS,
    DISABLE_AUTOMATIC_UPDATE_CHECKS,
    DISABLE_UPDATES,
    MAX_UPDATE_VERSION,
    DISABLE_AI,
    DISABLE_CLOUD_AI,
    ALLOWED_CLOUD_AI_HOSTS,
    DISABLE_SECURITY_LOG_OPT_OUT,
    REQUIRE_SMB_ENCRYPTION,
    DISABLE_FOLDER_VISITS,
    DISABLE_AGENT_ACCESS,
    DISABLE_AGENT_GRANTS,
    DISABLE_AGENT_GRANT_CONTENTS,
    ALLOWED_AGENT_GRANT_PLACES,
    DISABLE_AGENT_GRANT_DEFAULTS,
];

/// Keys Cmdr parses but the public mirrors (`policies.json` and so the Group Policy template, `/mdm`, and
/// `/trust`) don't list yet: admins can't deploy a key that nothing enforces. Copy ahead of code is
/// the one thing this list prevents. A key leaves it (one line here, then the mirrors, which
/// `public_docs_test.rs` demands) when the milestone that enforces it lands:
/// - `DisableAgentGrants`, `DisableAgentGrantContents`, `AllowedAgentGrantPlaces`: G6a (the grant
///   book clamps live grants by `GrantLimits`, G1) and the dialog's locked rows (G6b).
/// - `DisableAgentGrantDefaults`: G6b (the dialog's starting ticks).
#[cfg(test)]
pub const UNPUBLISHED_KEYS: [&str; 4] = [
    DISABLE_AGENT_GRANTS,
    DISABLE_AGENT_GRANT_CONTENTS,
    ALLOWED_AGENT_GRANT_PLACES,
    DISABLE_AGENT_GRANT_DEFAULTS,
];

/// Every key the public mirrors list: [`ALL_KEYS`] in order, then [`LICENSE_KEY`].
#[cfg(test)]
pub fn published_keys() -> Vec<&'static str> {
    ALL_KEYS
        .into_iter()
        .filter(|key| !UNPUBLISHED_KEYS.contains(key))
        .chain([LICENSE_KEY])
        .collect()
}

/// A parse result: the policy, the license beside it, plus one line per value we couldn't read as
/// written. The cache logs the warnings when they change, so a bad profile warns once, not on every read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub policy: ManagedPolicy,
    /// What `LicenseKey` holds. `None`: nothing manages the license.
    pub license: Option<ProvisionedLicense>,
    pub warnings: Vec<String>,
}

/// Reads every key from `source`. Never fails: a value we can't read takes that key's most
/// restrictive reading (rule 4).
pub fn parse(source: &dyn ManagedPrefsSource) -> Parsed {
    let mut warnings = Vec::new();
    let mut flag = |key: &str| {
        source
            .forced_value(key)
            .is_some_and(|value| read_bool(key, &value, &mut warnings))
    };

    let usage_stats_disabled = flag(DISABLE_USAGE_STATS);
    let reports_disabled = flag(DISABLE_CRASH_AND_ERROR_REPORTS);
    let automatic_update_checks_disabled = flag(DISABLE_AUTOMATIC_UPDATE_CHECKS);
    let mut updates_disabled = flag(DISABLE_UPDATES);
    let ai_disabled = flag(DISABLE_AI);
    let cloud_ai_disabled = flag(DISABLE_CLOUD_AI);
    let security_log_required = flag(DISABLE_SECURITY_LOG_OPT_OUT);
    let smb_encryption_required = flag(REQUIRE_SMB_ENCRYPTION);
    let folder_visits_disabled = flag(DISABLE_FOLDER_VISITS);
    let access_disabled = flag(DISABLE_AGENT_ACCESS);
    let grants_disabled = flag(DISABLE_AGENT_GRANTS);
    let grant_contents_disabled = flag(DISABLE_AGENT_GRANT_CONTENTS);
    let grant_defaults_disabled = flag(DISABLE_AGENT_GRANT_DEFAULTS);

    let update_ceiling = match source.forced_value(MAX_UPDATE_VERSION) {
        None => None,
        Some(value) => {
            let ceiling = UpdateCeiling::from_plist(&value);
            if ceiling.is_none() {
                warnings.push(format!(
                    "{MAX_UPDATE_VERSION} is {value:?}, which isn't a version like \"0.52\"; turning updates off"
                ));
                updates_disabled = true;
            }
            ceiling
        }
    };

    let allowed_cloud_ai_hosts = source
        .forced_value(ALLOWED_CLOUD_AI_HOSTS)
        .map(|value| read_hosts(&value, &mut warnings));

    let allowed_places = source
        .forced_value(ALLOWED_AGENT_GRANT_PLACES)
        .map(|value| read_places(&value, &mut warnings));

    let license = provisioning::read_license(source, &mut warnings);

    for key in source.listed_keys() {
        if key != LICENSE_KEY && !ALL_KEYS.contains(&key.as_str()) {
            // allowed-log-private: a managed-policy key an admin wrote, not the user's data
            log::debug!(target: "managed_policy", "Ignoring the unknown managed key {key:?}");
        }
    }

    Parsed {
        policy: ManagedPolicy {
            usage_stats_disabled,
            reports_disabled,
            automatic_update_checks_disabled,
            updates_disabled,
            update_ceiling,
            ai_disabled,
            cloud_ai_disabled,
            allowed_cloud_ai_hosts,
            security_log_required,
            smb_encryption_required,
            folder_visits_disabled,
            agents: AgentPolicy {
                access_disabled,
                grants_disabled,
                grant_contents_disabled,
                grant_defaults_disabled,
                allowed_places,
            },
        },
        license,
        warnings,
    }
}

/// The keys whose restriction `policy` has in force, in [`ALL_KEYS`] order: what the security event
/// log records about a policy, never the values. An unreadable `MaxUpdateVersion` reads as
/// `DisableUpdates` here, because that's what it does (rule 4).
pub fn restricting(policy: &ManagedPolicy) -> Vec<&'static str> {
    let in_force = [
        (DISABLE_USAGE_STATS, policy.usage_stats_disabled),
        (DISABLE_CRASH_AND_ERROR_REPORTS, policy.reports_disabled),
        (DISABLE_AUTOMATIC_UPDATE_CHECKS, policy.automatic_update_checks_disabled),
        (DISABLE_UPDATES, policy.updates_disabled),
        (MAX_UPDATE_VERSION, policy.update_ceiling.is_some()),
        (DISABLE_AI, policy.ai_disabled),
        (DISABLE_CLOUD_AI, policy.cloud_ai_disabled),
        (ALLOWED_CLOUD_AI_HOSTS, policy.allowed_cloud_ai_hosts.is_some()),
        (DISABLE_SECURITY_LOG_OPT_OUT, policy.security_log_required),
        (REQUIRE_SMB_ENCRYPTION, policy.smb_encryption_required),
        (DISABLE_FOLDER_VISITS, policy.folder_visits_disabled),
        (DISABLE_AGENT_ACCESS, policy.agents.access_disabled),
        (DISABLE_AGENT_GRANTS, policy.agents.grants_disabled),
        (DISABLE_AGENT_GRANT_CONTENTS, policy.agents.grant_contents_disabled),
        (ALLOWED_AGENT_GRANT_PLACES, policy.agents.allowed_places.is_some()),
        (DISABLE_AGENT_GRANT_DEFAULTS, policy.agents.grant_defaults_disabled),
    ];
    in_force.into_iter().filter(|(_, on)| *on).map(|(key, _)| key).collect()
}

/// A bool the way admins write one: `<true/>`, an integer (`0` is false), or one of the strings
/// `true`/`false`/`yes`/`no`/`1`/`0` in any case (`defaults write … Key true` without `-bool`
/// stores a string). Anything else restricts (`true`) and warns.
fn read_bool(key: &str, value: &plist::Value, warnings: &mut Vec<String>) -> bool {
    let read = match value {
        plist::Value::Boolean(b) => Some(*b),
        plist::Value::Integer(n) => Some(n.as_signed().is_none_or(|n| n != 0)),
        plist::Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Some(true),
            "false" | "no" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    };
    read.unwrap_or_else(|| {
        warnings.push(format!(
            "{key} is {value:?}, which isn't a yes or no; reading it as yes"
        ));
        true
    })
}

/// The host list: valid entries kept, malformed ones dropped with a warning. A value that isn't an
/// array reads as an empty list, which allows no host.
fn read_hosts(value: &plist::Value, warnings: &mut Vec<String>) -> Vec<HostPattern> {
    let Some(entries) = value.as_array() else {
        warnings.push(format!(
            "{ALLOWED_CLOUD_AI_HOSTS} is {value:?}, which isn't a list; allowing no cloud AI host"
        ));
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let pattern = entry.as_string().and_then(HostPattern::parse);
            if pattern.is_none() {
                warnings.push(format!(
                    "{ALLOWED_CLOUD_AI_HOSTS} entry {entry:?} isn't a host, `host:port`, `*.domain`, or URL; dropping it"
                ));
            }
            pattern
        })
        .collect()
}

/// The place list: known tokens kept, anything else dropped with a warning. A value that isn't an
/// array reads as an empty list, which allows no row (rule 4: an unreadable list restricts fully).
fn read_places(value: &plist::Value, warnings: &mut Vec<String>) -> Vec<AgentGrantPlace> {
    let Some(entries) = value.as_array() else {
        warnings.push(format!(
            "{ALLOWED_AGENT_GRANT_PLACES} is {value:?}, which isn't a list; allowing no place"
        ));
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let place = entry.as_string().and_then(AgentGrantPlace::from_token);
            if place.is_none() {
                warnings.push(format!(
                    "{ALLOWED_AGENT_GRANT_PLACES} entry {entry:?} isn't a place Cmdr knows; dropping it"
                ));
            }
            place
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_policy::source::FakeSource;
    use crate::managed_policy::{AgentGrantPlace, AiPolicy, UpdatePolicy};
    use plist::Value;

    fn parse_one(key: &str, value: Value) -> Parsed {
        parse(&FakeSource::with(&[(key, value)]))
    }

    fn string(text: &str) -> Value {
        Value::String(text.into())
    }

    fn int(n: i64) -> Value {
        Value::Integer(n.into())
    }

    fn strings(entries: &[&str]) -> Value {
        Value::Array(entries.iter().map(|e| string(e)).collect())
    }

    #[test]
    fn no_keys_is_no_restriction() {
        let parsed = parse(&FakeSource::default());
        assert_eq!(parsed.policy, ManagedPolicy::default());
        assert!(!parsed.policy.is_managed());
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn a_forced_true_restricts_and_a_forced_false_doesnt() {
        let on = parse_one(DISABLE_USAGE_STATS, Value::Boolean(true));
        assert!(on.policy.usage_stats_disabled());
        assert!(on.policy.is_managed());

        let off = parse_one(DISABLE_USAGE_STATS, Value::Boolean(false));
        assert!(!off.policy.usage_stats_disabled());
        assert!(!off.policy.is_managed(), "a forced false is no restriction");
        assert!(off.warnings.is_empty());
    }

    #[test]
    fn bools_accept_strings_and_integers() {
        for (value, expected) in [
            (string("true"), true),
            (string("YES"), true),
            (string("1"), true),
            (string(" Yes "), true),
            (string("false"), false),
            (string("No"), false),
            (string("0"), false),
            (int(0), false),
            (int(1), true),
            (int(2), true),
        ] {
            let parsed = parse_one(DISABLE_CRASH_AND_ERROR_REPORTS, value.clone());
            assert_eq!(parsed.policy.reports_disabled(), expected, "{value:?}");
            assert!(parsed.warnings.is_empty(), "{value:?} is a valid bool");
        }
    }

    #[test]
    fn an_unreadable_bool_restricts_and_warns() {
        for value in [
            string("maybe"),
            string(""),
            Value::Dictionary(plist::Dictionary::new()),
            Value::Real(0.0),
            Value::Data(Vec::new()),
        ] {
            let parsed = parse_one(DISABLE_AI, value.clone());
            assert_eq!(parsed.policy.ai(), AiPolicy::Off, "{value:?} must read as restrictive");
            assert_eq!(parsed.warnings.len(), 1, "{value:?} must warn");
        }
    }

    #[test]
    fn every_bool_key_maps_to_its_answer() {
        assert!(
            parse_one(DISABLE_USAGE_STATS, Value::Boolean(true))
                .policy
                .usage_stats_disabled()
        );
        assert!(
            parse_one(DISABLE_CRASH_AND_ERROR_REPORTS, Value::Boolean(true))
                .policy
                .reports_disabled()
        );
        assert_eq!(
            parse_one(DISABLE_AUTOMATIC_UPDATE_CHECKS, Value::Boolean(true))
                .policy
                .updates(),
            UpdatePolicy::Enabled {
                automatic_checks: false,
                ceiling: None
            }
        );
        assert_eq!(
            parse_one(DISABLE_UPDATES, Value::Boolean(true)).policy.updates(),
            UpdatePolicy::Disabled
        );
        assert_eq!(parse_one(DISABLE_AI, Value::Boolean(true)).policy.ai(), AiPolicy::Off);
        assert_eq!(
            parse_one(DISABLE_CLOUD_AI, Value::Boolean(true)).policy.ai(),
            AiPolicy::LocalOnly
        );
        assert!(
            parse_one(DISABLE_SECURITY_LOG_OPT_OUT, Value::Boolean(true))
                .policy
                .security_log_required()
        );
        assert!(
            !parse_one(DISABLE_SECURITY_LOG_OPT_OUT, Value::Boolean(false))
                .policy
                .security_log_required()
        );
        assert!(
            parse_one(REQUIRE_SMB_ENCRYPTION, Value::Boolean(true))
                .policy
                .smb_encryption_required()
        );
        let off = parse_one(REQUIRE_SMB_ENCRYPTION, Value::Boolean(false)).policy;
        assert!(!off.smb_encryption_required());
        assert!(!off.is_managed(), "a forced false is no restriction");
        assert!(
            parse_one(REQUIRE_SMB_ENCRYPTION, string("maybe"))
                .policy
                .smb_encryption_required(),
            "an unreadable value restricts (rule 4)"
        );
    }

    #[test]
    fn turning_off_folder_visits_is_a_restriction_and_a_forced_false_is_none() {
        let on = parse_one(DISABLE_FOLDER_VISITS, Value::Boolean(true)).policy;
        assert!(on.folder_visits_disabled());
        assert_eq!(restricting(&on), vec![DISABLE_FOLDER_VISITS]);
        let off = parse_one(DISABLE_FOLDER_VISITS, Value::Boolean(false)).policy;
        assert!(!off.folder_visits_disabled() && !off.is_managed());
        assert!(
            parse_one(DISABLE_FOLDER_VISITS, string("maybe"))
                .policy
                .folder_visits_disabled(),
            "an unreadable value restricts (rule 4)"
        );
    }

    #[test]
    fn every_agent_bool_key_maps_to_its_own_answer() {
        let agents = |key: &str, value: Value| parse_one(key, value).policy.agents().clone();
        assert!(agents(DISABLE_AGENT_ACCESS, Value::Boolean(true)).access_off());
        assert!(agents(DISABLE_AGENT_GRANTS, Value::Boolean(true)).grants_off());
        assert!(agents(DISABLE_AGENT_GRANT_CONTENTS, Value::Boolean(true)).contents_off());
        assert!(agents(DISABLE_AGENT_GRANT_DEFAULTS, Value::Boolean(true)).defaults_off());
        // Each key moves only its own answer.
        let only_contents = agents(DISABLE_AGENT_GRANT_CONTENTS, Value::Boolean(true));
        assert!(!only_contents.access_off() && !only_contents.grants_off() && !only_contents.defaults_off());
        // A forced false is no restriction; an unreadable value restricts and warns (rule 4).
        let off = parse_one(DISABLE_AGENT_ACCESS, Value::Boolean(false));
        assert!(!off.policy.agents().access_off());
        assert!(!off.policy.is_managed());
        for key in [
            DISABLE_AGENT_ACCESS,
            DISABLE_AGENT_GRANTS,
            DISABLE_AGENT_GRANT_CONTENTS,
            DISABLE_AGENT_GRANT_DEFAULTS,
        ] {
            let parsed = parse_one(key, string("maybe"));
            assert!(parsed.policy.is_managed(), "{key}: unreadable restricts");
            assert_eq!(parsed.warnings.len(), 1, "{key} warns"); // allowed-pluralize-noun: assertion text, not UI
        }
    }

    #[test]
    fn a_place_list_allows_only_its_known_tokens() {
        let parsed = parse_one(
            ALLOWED_AGENT_GRANT_PLACES,
            strings(&["documents", " Downloads ", "pickedFolders"]),
        );
        assert!(parsed.warnings.is_empty());
        let agents = parsed.policy.agents();
        assert_eq!(
            agents.allowed_places(),
            Some(
                &[
                    AgentGrantPlace::Documents,
                    AgentGrantPlace::Downloads,
                    AgentGrantPlace::PickedFolders
                ][..]
            )
        );
        assert!(agents.place_allowed(AgentGrantPlace::Documents));
        assert!(!agents.place_allowed(AgentGrantPlace::Home));
        assert!(ManagedPolicy::default().agents().place_allowed(AgentGrantPlace::Home));
    }

    #[test]
    fn an_unreadable_place_list_allows_no_row() {
        for value in [
            string("documents"),
            Value::Boolean(true),
            int(1),
            Value::Dictionary(plist::Dictionary::new()),
        ] {
            let parsed = parse_one(ALLOWED_AGENT_GRANT_PLACES, value.clone());
            assert_eq!(parsed.policy.agents().allowed_places(), Some(&[][..]), "{value:?}");
            assert_eq!(parsed.warnings.len(), 1, "{value:?} warns");
        }
        // An empty list, and a list whose every entry is unknown, allow nothing.
        for list in [strings(&[]), strings(&["homee", "*", ""])] {
            let parsed = parse_one(ALLOWED_AGENT_GRANT_PLACES, list.clone());
            assert_eq!(parsed.policy.agents().allowed_places(), Some(&[][..]), "{list:?}");
        }
        // One unknown entry is dropped with a warning; the readable ones stay.
        let mixed = parse_one(ALLOWED_AGENT_GRANT_PLACES, strings(&["home", "homee"]));
        assert_eq!(
            mixed.policy.agents().allowed_places(),
            Some(&[AgentGrantPlace::Home][..])
        );
        assert_eq!(mixed.warnings.len(), 1);
        // A non-string entry is dropped too.
        let odd = parse_one(ALLOWED_AGENT_GRANT_PLACES, Value::Array(vec![string("home"), int(7)]));
        assert_eq!(odd.policy.agents().allowed_places(), Some(&[AgentGrantPlace::Home][..]));
        assert_eq!(odd.warnings.len(), 1);
    }

    #[test]
    fn disabled_grants_allow_no_place_whatever_the_list_says() {
        let parsed = parse(&FakeSource::with(&[
            (DISABLE_AGENT_GRANTS, Value::Boolean(true)),
            (ALLOWED_AGENT_GRANT_PLACES, strings(&["home"])),
        ]));
        assert!(!parsed.policy.agents().place_allowed(AgentGrantPlace::Home));
    }

    #[test]
    fn every_place_token_round_trips() {
        for place in AgentGrantPlace::ALL {
            assert_eq!(AgentGrantPlace::from_token(place.token()), Some(place));
        }
    }

    #[test]
    fn restricting_names_the_agent_keys_in_catalog_order() {
        let parsed = parse(&FakeSource::with(&[
            (DISABLE_AGENT_GRANT_DEFAULTS, Value::Boolean(true)),
            (DISABLE_AGENT_ACCESS, Value::Boolean(true)),
            (ALLOWED_AGENT_GRANT_PLACES, strings(&[])),
        ]));
        assert_eq!(
            restricting(&parsed.policy),
            vec![
                DISABLE_AGENT_ACCESS,
                ALLOWED_AGENT_GRANT_PLACES,
                DISABLE_AGENT_GRANT_DEFAULTS
            ]
        );
    }

    #[test]
    fn restricting_names_only_the_keys_in_force_in_catalog_order() {
        assert!(restricting(&ManagedPolicy::default()).is_empty());
        let parsed = parse(&FakeSource::with(&[
            (DISABLE_SECURITY_LOG_OPT_OUT, Value::Boolean(true)),
            (DISABLE_USAGE_STATS, Value::Boolean(true)),
            (DISABLE_AI, Value::Boolean(false)),
            (ALLOWED_CLOUD_AI_HOSTS, strings(&["api.openai.com"])),
        ]));
        assert_eq!(
            restricting(&parsed.policy),
            vec![
                DISABLE_USAGE_STATS,
                ALLOWED_CLOUD_AI_HOSTS,
                DISABLE_SECURITY_LOG_OPT_OUT
            ]
        );
    }

    #[test]
    fn a_ceiling_parses_from_a_string_or_an_integer() {
        let cases = [
            (string("0.52"), UpdateCeiling::Minor(0, 52)),
            (string("0.52.3"), UpdateCeiling::Patch(0, 52, 3)),
            (string("1"), UpdateCeiling::Major(1)),
            (string("v0.52"), UpdateCeiling::Minor(0, 52)),
            (int(1), UpdateCeiling::Major(1)),
        ];
        for (value, ceiling) in cases {
            let parsed = parse_one(MAX_UPDATE_VERSION, value.clone());
            assert_eq!(
                parsed.policy.updates(),
                UpdatePolicy::Enabled {
                    automatic_checks: true,
                    ceiling: Some(ceiling)
                },
                "{value:?}"
            );
            assert!(parsed.warnings.is_empty());
        }
    }

    #[test]
    fn an_unreadable_ceiling_disables_updates() {
        for value in [
            string(""),
            string("latest"),
            string("0.52.3.1"),
            Value::Real(0.52),
            int(-1),
            Value::Boolean(true),
        ] {
            let parsed = parse_one(MAX_UPDATE_VERSION, value.clone());
            assert_eq!(parsed.policy.updates(), UpdatePolicy::Disabled, "{value:?}");
            assert_eq!(parsed.warnings.len(), 1, "{value:?} must warn");
        }
    }

    #[test]
    fn a_ceiling_and_no_automatic_checks_combine() {
        let parsed = parse(&FakeSource::with(&[
            (MAX_UPDATE_VERSION, string("0.52")),
            (DISABLE_AUTOMATIC_UPDATE_CHECKS, Value::Boolean(true)),
        ]));
        assert_eq!(
            parsed.policy.updates(),
            UpdatePolicy::Enabled {
                automatic_checks: false,
                ceiling: Some(UpdateCeiling::Minor(0, 52))
            }
        );
    }

    #[test]
    fn disable_updates_overrides_the_other_update_keys() {
        let parsed = parse(&FakeSource::with(&[
            (MAX_UPDATE_VERSION, string("0.52")),
            (DISABLE_AUTOMATIC_UPDATE_CHECKS, Value::Boolean(false)),
            (DISABLE_UPDATES, Value::Boolean(true)),
        ]));
        assert_eq!(parsed.policy.updates(), UpdatePolicy::Disabled);
    }

    #[test]
    fn a_host_list_keeps_valid_entries_and_drops_malformed_ones_with_a_warning() {
        let parsed = parse_one(
            ALLOWED_CLOUD_AI_HOSTS,
            Value::Array(vec![
                string("api.openai.com"),
                string("*"),
                int(7),
                string("*.openai.azure.com"),
            ]),
        );
        assert_eq!(parsed.policy.ai(), AiPolicy::Allowed);
        assert_eq!(parsed.warnings.len(), 2, "{:?}", parsed.warnings);
        let hosts = parsed.policy.allowed_cloud_ai_hosts.as_deref().expect("a host list");
        assert_eq!(
            hosts.iter().map(ToString::to_string).collect::<Vec<_>>(),
            vec!["api.openai.com", "*.openai.azure.com"]
        );
    }

    #[test]
    fn an_empty_or_non_array_host_list_means_on_device_only() {
        assert_eq!(
            parse_one(ALLOWED_CLOUD_AI_HOSTS, strings(&[])).policy.ai(),
            AiPolicy::LocalOnly
        );
        let not_an_array = parse_one(ALLOWED_CLOUD_AI_HOSTS, string("api.openai.com"));
        assert_eq!(not_an_array.policy.ai(), AiPolicy::LocalOnly);
        assert_eq!(not_an_array.warnings.len(), 1);
        assert_eq!(
            parse_one(ALLOWED_CLOUD_AI_HOSTS, strings(&["*", ""])).policy.ai(),
            AiPolicy::LocalOnly,
            "a list whose every entry is malformed allows nothing"
        );
    }

    #[test]
    fn ai_keys_follow_their_precedence() {
        let all = parse(&FakeSource::with(&[
            (DISABLE_AI, Value::Boolean(true)),
            (DISABLE_CLOUD_AI, Value::Boolean(true)),
            (ALLOWED_CLOUD_AI_HOSTS, strings(&["api.openai.com"])),
        ]));
        assert_eq!(all.policy.ai(), AiPolicy::Off);

        let cloud_and_hosts = parse(&FakeSource::with(&[
            (DISABLE_CLOUD_AI, Value::Boolean(true)),
            (ALLOWED_CLOUD_AI_HOSTS, strings(&["api.openai.com"])),
        ]));
        assert_eq!(cloud_and_hosts.policy.ai(), AiPolicy::LocalOnly);
    }

    #[test]
    fn an_unknown_key_is_ignored() {
        let parsed = parse(&FakeSource::with(&[
            ("DisableTimeTravel", Value::Boolean(true)),
            (DISABLE_UPDATES, Value::Boolean(true)),
        ]));
        assert_eq!(parsed.policy.updates(), UpdatePolicy::Disabled);
        assert!(
            parsed.warnings.is_empty(),
            "an unknown key is a debug line, not a warning"
        );
    }
}
