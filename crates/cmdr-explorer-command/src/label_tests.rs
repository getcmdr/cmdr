use super::*;

fn label(preferences: &[&str]) -> &'static str {
    label_for(&preferences.iter().map(ToString::to_string).collect::<Vec<_>>())
}

#[test]
fn a_shipped_language_reads_in_that_language() {
    assert_eq!(label(&["de-DE"]), "In Cmdr öffnen");
    assert_eq!(label(&["hu"]), "Megnyitás a Cmdrben");
    assert_eq!(label(&["PT-br"]), "Abrir no Cmdr");
    assert_eq!(label(&["es-MX"]), "Abrir en Cmdr");
    assert_eq!(label(&["en-GB"]), "Open in Cmdr");
}

#[test]
fn an_unshipped_language_falls_to_the_next_one_then_to_english() {
    assert_eq!(label(&["fi-FI", "sv-SE", "de-DE"]), "Öppna i Cmdr");
    assert_eq!(label(&["fi-FI"]), "Open in Cmdr");
    assert_eq!(label(&[]), "Open in Cmdr");
    assert_eq!(label(&["", "-", "x"]), "Open in Cmdr");
}

/// Dutch reads the same as English, so a table that left it out would hand a Dutch reader German.
#[test]
fn a_language_whose_label_matches_english_still_ends_the_search() {
    assert_eq!(label(&["nl-NL", "de-DE"]), "Open in Cmdr");
    assert_eq!(label(&["en-US", "de-DE"]), "Open in Cmdr");
}

#[test]
fn chinese_follows_the_script_the_reader_reads() {
    let (simplified, traditional) = ("在 Cmdr 中打开", "在 Cmdr 中開啟");
    for tag in ["zh", "zh-CN", "zh-SG", "zh-Hans", "zh-Hans-HK"] {
        assert_eq!(label(&[tag]), simplified, "{tag}");
    }
    for tag in ["zh-TW", "zh-HK", "zh-MO", "zh-Hant", "zh-Hant-CN", "zh_hant_tw"] {
        assert_eq!(label(&[tag]), traditional, "{tag}");
    }
}

/// A script Cmdr doesn't ship for the language is no match: Latin-script Ukrainian isn't `uk`.
#[test]
fn another_script_of_a_shipped_language_is_no_match() {
    assert_eq!(label(&["uk-Latn", "fr-FR"]), "Ouvrir dans Cmdr");
}
