use super::*;

fn tag(name: &str, color: u8) -> TagRef {
    TagRef {
        name: name.to_string(),
        color,
    }
}

fn rename(from: &str, to: &str, merge_color: Option<u8>) -> TagRename {
    TagRename::new(from, to, merge_color).unwrap()
}

#[test]
fn a_rename_refuses_what_finder_cant_hold() {
    assert_eq!(
        TagRename::new(" ", "Work", None),
        Err(InvalidTagRename::Name(InvalidTagName::Blank))
    );
    assert_eq!(
        TagRename::new("Work", "a\nb", None),
        Err(InvalidTagRename::Name(InvalidTagName::LineBreak))
    );
    assert_eq!(
        TagRename::new("Work", "Job", Some(8)),
        Err(InvalidTagRename::NotAColor(8))
    );
    assert_eq!(
        rename("work", "Work", Some(4)).merge_color(),
        None,
        "a respell never merges"
    );
}

#[test]
fn round_trips_through_the_binary_plist() {
    let tags = vec![tag("Important", 0), tag("Red", 6), tag("two\nline", 4)];
    let bytes = encode(&tags).unwrap();
    assert!(bytes.starts_with(b"bplist00"));
    assert_eq!(decode(&bytes), tags);
    assert_eq!(decode_strict(&bytes).unwrap(), tags);
}

#[test]
fn a_tag_string_splits_on_its_final_newline() {
    assert_eq!(parse_tag_string("Plain"), tag("Plain", 0));
    // "9" isn't a 0..=7 color, so the whole string is the name.
    assert_eq!(parse_tag_string("Weird\n9"), tag("Weird\n9", 0));
    assert_eq!(parse_tag_string("two\nline\n4"), tag("two\nline", 4));
}

#[test]
fn strict_decode_refuses_what_display_drops() {
    assert_eq!(decode(b"garbage"), Vec::new());
    assert_eq!(decode_strict(b"garbage"), Err(Undecodable));
    let mut mixed = Vec::new();
    plist::Value::Array(vec![plist::Value::String("Red\n6".into()), plist::Value::Boolean(true)])
        .to_writer_binary(&mut mixed)
        .unwrap();
    assert_eq!(decode(&mixed), vec![tag("Red", 6)]);
    assert_eq!(decode_strict(&mixed), Err(Undecodable));
}

/// What Finder takes for one tag (`DETAILS.md` § "Finder tag names").
#[test]
fn names_match_across_case_and_unicode_form_only() {
    assert!(same_tag_name("Work", "work"));
    assert!(same_tag_name("GREEN", "gReEn"));
    assert!(same_tag_name("Caf\u{e9}", "CAFE\u{301}"), "NFC and NFD are one name");
    assert!(
        same_tag_name("Stra\u{df}e", "STRASSE"),
        "full case folding, like Foundation"
    );
    assert!(!same_tag_name("Work", "Work "), "a trailing space is another tag");
    assert!(!same_tag_name("Cafe", "Caf\u{e9}"), "an accent is not a form");
}

#[test]
fn a_name_must_be_writable() {
    assert_eq!(check_tag_name("Project Alpha"), Ok(()));
    assert_eq!(check_tag_name("  "), Err(InvalidTagName::Blank));
    assert_eq!(check_tag_name(""), Err(InvalidTagName::Blank));
    assert_eq!(check_tag_name("a\nb"), Err(InvalidTagName::LineBreak));
}

#[test]
fn adding_a_tag_the_file_has_in_another_spelling_keeps_the_files_own() {
    let tags = vec![tag("Red", 6), tag("Project Alpha", 0)];
    let out = edited(&tags, &[TagEdit::Add(tag("project alpha", 4))]);
    assert_eq!(out, tags, "no near-duplicate, and the file's color stays");
}

#[test]
fn adding_appends_and_removing_drops_every_spelling() {
    let tags = vec![tag("Red", 6), tag("work", 0), tag("WORK", 2)];
    let out = edited(
        &tags,
        &[
            TagEdit::Remove("Work".to_string()),
            TagEdit::Add(tag("Client review", 4)),
        ],
    );
    assert_eq!(out, vec![tag("Red", 6), tag("Client review", 4)]);
}

#[test]
fn edits_apply_in_order() {
    let out = edited(
        &[],
        &[
            TagEdit::Add(tag("A", 0)),
            TagEdit::Remove("a".to_string()),
            TagEdit::Add(tag("B", 1)),
        ],
    );
    assert_eq!(out, vec![tag("B", 1)]);
}

#[test]
fn rename_keeps_the_place_and_the_files_own_color() {
    let tags = vec![tag("Red", 6), tag("Projct Alpha", 3), tag("Blue", 4)];
    let out = renamed(&tags, &rename("projct alpha", "Project Alpha", None)).unwrap();
    assert_eq!(out, vec![tag("Red", 6), tag("Project Alpha", 3), tag("Blue", 4)]);
}

#[test]
fn rename_skips_a_file_without_the_tag() {
    assert_eq!(renamed(&[tag("Red", 6)], &rename("Work", "Job", None)), None);
}

#[test]
fn rename_folds_every_spelling_into_one() {
    let tags = vec![tag("work", 0), tag("Red", 6), tag("WORK", 2)];
    let out = renamed(&tags, &rename("Work", "Job", None)).unwrap();
    assert_eq!(out, vec![tag("Job", 0), tag("Red", 6)]);
}

#[test]
fn a_merge_takes_the_targets_color_and_never_doubles_the_name() {
    let rename = rename("Projct Alpha", "Project Alpha", Some(0));
    // Only the old name: renamed, in the target's color.
    let out = renamed(&[tag("Projct Alpha", 4)], &rename).unwrap();
    assert_eq!(out, vec![tag("Project Alpha", 0)]);
    // Both names: the file's own target stays as it is, the old one goes.
    let out = renamed(&[tag("Projct Alpha", 4), tag("project alpha", 2)], &rename).unwrap();
    assert_eq!(out, vec![tag("project alpha", 2)]);
}

#[test]
fn a_respell_rewrites_the_spelling_and_never_merges() {
    let rename = rename("work", "Work", None);
    assert!(rename.respells());
    let out = renamed(&[tag("work", 2), tag("WORK", 0)], &rename).unwrap();
    assert_eq!(out, vec![tag("Work", 2)]);
}

/// A reader that keeps what it knew when it couldn't ask must hear that it couldn't.
#[cfg(target_os = "macos")]
#[test]
fn a_file_that_is_gone_is_an_error_and_an_untagged_one_is_not() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let file = dir.path().join("plain.txt");
    std::fs::write(&file, b"x").expect("a plain file");
    assert_eq!(try_read_tags(&file).expect("readable"), Vec::new());
    let gone = try_read_tags(&dir.path().join("gone.txt")).expect_err("gone");
    assert_eq!(gone.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(read_tags(&dir.path().join("gone.txt")), Vec::new());
}
