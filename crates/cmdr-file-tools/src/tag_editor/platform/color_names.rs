//! What Finder's string table says about the seven system color tags: every language's name for
//! each, and the one name Finder writes on this Mac today. Pure, over a table already in memory;
//! where the table lives and why it's the source: `macos_color_names.rs`.

use std::collections::HashMap;

use super::super::SystemTagColorNames;

/// Finder's index for red, the color the search dialog's example names.
const RED: usize = 6;

/// The color names of a loctable: `{ locale: { "TG_COLOR_<n>": name } }`.
#[derive(Debug)]
pub(super) struct ColorNames {
    /// Per color index 1-7 (slot 0 is index 1), every name macOS uses for it, each once.
    by_color: Vec<Vec<String>>,
    /// Red's name by the table's locale, with `_` between its parts (`en_GB`).
    red_by_locale: HashMap<String, String>,
}

impl ColorNames {
    /// The names in `table`; none where it has another shape.
    pub(super) fn in_table(table: &plist::Value) -> Self {
        let mut names = Self {
            by_color: vec![Vec::new(); 7],
            red_by_locale: HashMap::new(),
        };
        let Some(locales) = table.as_dictionary() else {
            return names;
        };
        for (locale, strings) in locales {
            let Some(strings) = strings.as_dictionary() else {
                continue;
            };
            for (slot, known) in names.by_color.iter_mut().enumerate() {
                let color = slot + 1;
                let Some(name) = strings
                    .get(&format!("TG_COLOR_{color}"))
                    .and_then(plist::Value::as_string)
                else {
                    continue;
                };
                if color == RED {
                    names.red_by_locale.insert(locale.replace('-', "_"), name.to_string());
                }
                if !known.iter().any(|other| other == name) {
                    known.push(name.to_string());
                }
            }
        }
        names
    }

    /// The command's answer for somebody who reads `languages`, the most preferred first.
    pub(super) fn for_languages(&self, languages: &[String]) -> SystemTagColorNames {
        SystemTagColorNames {
            by_color: self.by_color.clone(),
            current_red: languages
                .iter()
                .flat_map(|language| table_locales(language))
                .find_map(|locale| self.red_by_locale.get(&locale))
                .cloned(),
        }
    }
}

/// The table's locales that speak `language` (a BCP-47 tag as macOS lists it, `zh-Hans-CN`), the
/// closest first. ❌ No English at the end: a language the table doesn't have is one whose name we
/// don't know.
fn table_locales(language: &str) -> Vec<String> {
    let tag = language.replace('-', "_");
    let parts: Vec<&str> = tag.split('_').collect();
    let base = parts[0];
    let has = |wanted: &[&str]| parts.iter().any(|part| wanted.contains(part));
    let mut locales = vec![tag.clone()];
    // Apple's tables name Chinese by region and Norwegian by its old code; the language list
    // names them by script and by written form.
    let others: &[&str] = match base {
        "zh" if has(&["HK", "MO"]) => &["zh_HK", "zh_Hant", "zh_TW"],
        "zh" if has(&["Hant", "TW"]) => &["zh_Hant", "zh_TW"],
        "zh" => &["zh_Hans", "zh_CN"],
        "nb" | "nn" => &["nb", "no"],
        "no" => &["no", "nb"],
        _ => &[],
    };
    locales.extend(others.iter().map(ToString::to_string));
    locales.push(base.to_string());
    locales
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table with one dictionary per `(locale, [(color index, name)])`.
    fn table(locales: &[(&str, &[(u8, &str)])]) -> ColorNames {
        let mut table = plist::Dictionary::new();
        for (locale, names) in locales {
            let mut strings = plist::Dictionary::new();
            for (color, name) in *names {
                strings.insert(format!("TG_COLOR_{color}"), plist::Value::String((*name).into()));
            }
            table.insert((*locale).into(), plist::Value::Dictionary(strings));
        }
        table.insert("LocProvenance".into(), plist::Value::String("x".into()));
        ColorNames::in_table(&plist::Value::Dictionary(table))
    }

    fn red_for(names: &ColorNames, languages: &[&str]) -> Option<String> {
        let languages: Vec<String> = languages.iter().map(ToString::to_string).collect();
        names.for_languages(&languages).current_red
    }

    #[test]
    fn every_locales_name_lands_on_its_color_once() {
        let names = table(&[
            ("hu", &[(6, "Piros"), (0, "Nincs szín")]),
            ("en", &[(6, "Red"), (1, "Gray")]),
            ("en_AU", &[(6, "Red")]),
        ])
        .for_languages(&[])
        .by_color;
        assert_eq!(names.len(), 7);
        assert_eq!(names[0], vec!["Gray".to_string()]);
        let mut red = names[5].clone();
        red.sort();
        assert_eq!(red, vec!["Piros".to_string(), "Red".to_string()]);
    }

    #[test]
    fn red_is_named_in_the_language_the_mac_speaks() {
        let names = table(&[
            ("en", &[(6, "Red")]),
            ("de", &[(6, "Rot")]),
            ("no", &[(6, "Rød")]),
            ("pt_PT", &[(6, "Vermelho PT")]),
            ("pt", &[(6, "Vermelho")]),
            ("zh_CN", &[(6, "红色")]),
            ("zh_TW", &[(6, "紅色")]),
        ]);
        for (languages, red) in [
            (&["de-DE", "en-US"][..], "Rot"),
            (&["en-GB", "de"], "Red"),
            (&["pt-PT"], "Vermelho PT"),
            (&["pt-BR"], "Vermelho"),
            (&["nb-NO"], "Rød"),
            (&["zh-Hans-CN", "en-CN"], "红色"),
            (&["zh-Hant-TW"], "紅色"),
            (&["zh-Hant-HK"], "紅色"),
            // Finder speaks the first language of the list it has.
            (&["lb-LU", "de-LU"], "Rot"),
        ] {
            assert_eq!(red_for(&names, languages).as_deref(), Some(red), "{languages:?}");
        }
    }

    #[test]
    fn red_has_no_name_where_the_table_doesnt_say() {
        let names = table(&[("en", &[(6, "Red")]), ("fi", &[(1, "Harmaa")])]);
        assert_eq!(red_for(&names, &["fi-FI"]), None);
        assert_eq!(red_for(&names, &["lb-LU"]), None, "❌ never English for it");
        assert_eq!(red_for(&names, &[]), None);
        let reshaped = ColorNames::in_table(&plist::Value::String("moved".into()));
        assert_eq!(red_for(&reshaped, &["en"]), None);
        assert_eq!(reshaped.for_languages(&[]).by_color, vec![Vec::<String>::new(); 7]);
    }
}
