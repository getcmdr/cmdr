use super::*;

fn tag(name: &str, color: u8) -> TagRef {
    TagRef {
        name: name.to_string(),
        color,
    }
}

#[test]
fn a_name_is_noted_once_in_its_first_spelling_with_its_latest_color() {
    let mut known = KnownTags::default();
    assert!(known.note(&tag("Work", 0)));
    assert!(!known.note(&tag("work", 0)), "another spelling is the same tag");
    assert!(known.note(&tag("WORK", 4)), "a new color is a change");
    assert_eq!(known.tags, vec![tag("Work", 4)]);
}

#[test]
fn an_unwritable_name_is_never_suggested() {
    let mut known = KnownTags::default();
    assert!(!known.note(&tag("  ", 0)));
    assert!(!known.note(&tag("a\nb", 0)));
    assert!(known.tags.is_empty());
}

#[test]
fn the_list_stops_growing_at_its_cap() {
    let mut known = KnownTags::default();
    for i in 0..MAX_KNOWN {
        known.note(&tag(&format!("t{i}"), 0));
    }
    assert!(!known.note(&tag("one more", 0)));
    assert_eq!(known.tags.len(), MAX_KNOWN);
}

#[test]
fn suggestions_put_known_first_then_finders_then_the_system_colors() {
    let list = merged(
        vec![tag("Project Alpha", 0), tag("red", 6)],
        vec![tag("Invoices", 0), tag("project alpha", 3)],
    );
    let names: Vec<&str> = list.iter().map(|t| t.name.as_str()).collect();
    // The system Red is the known `red`, so it isn't listed twice.
    assert_eq!(
        names,
        [
            "Project Alpha",
            "red",
            "Invoices",
            "Gray",
            "Green",
            "Purple",
            "Blue",
            "Yellow",
            "Orange"
        ]
    );
    assert_eq!(
        list[0],
        tag("Project Alpha", 3),
        "Cmdr's own spelling, Finder's color: the registry is the tag's one color"
    );
}

#[test]
fn a_merge_takes_finders_color_then_the_scopes_then_cmdrs_last_seen() {
    let known = vec![tag("Project Alpha", 5), tag("Invoices", 2)];
    let finder = vec![tag("project alpha", 3)];
    assert_eq!(merge_color_from("PROJECT ALPHA", Some(4), &known, &finder), Some(3));
    assert_eq!(merge_color_from("Invoices", Some(4), &known, &finder), Some(4));
    assert_eq!(merge_color_from("Invoices", None, &known, &finder), Some(2));
    assert_eq!(merge_color_from("Brand new", None, &known, &finder), None);
}

#[test]
fn finders_lists_read_into_names_and_colors() {
    let favorites = plist::Value::Array(vec![
        plist::Value::String(String::new()),
        plist::Value::String("Red".into()),
        plist::Value::String("Important".into()),
    ]);
    let mut entry = plist::Dictionary::new();
    entry.insert("n".into(), plist::Value::String("Client review".into()));
    entry.insert("l".into(), plist::Value::Integer(4.into()));
    let mut odd = plist::Dictionary::new();
    odd.insert("n".into(), plist::Value::String("Odd".into()));
    odd.insert("l".into(), plist::Value::Integer(42.into()));
    let mut value = plist::Dictionary::new();
    value.insert(
        "FinderTags".into(),
        plist::Value::Array(vec![plist::Value::Dictionary(entry), plist::Value::Dictionary(odd)]),
    );
    let mut synced = plist::Dictionary::new();
    synced.insert("value".into(), plist::Value::Dictionary(value));

    let names = registry_names(Some(&favorites), Some(&plist::Value::Dictionary(synced)));
    assert_eq!(
        names,
        vec![
            tag("Client review", 4),
            tag("Odd", 0),
            tag("Red", 6),
            tag("Important", 0)
        ]
    );
    assert!(registry_names(None, None).is_empty());
}
