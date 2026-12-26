use super::*;

#[test]
fn a_bad_name_or_color_refuses_before_anything_is_read() {
    let add = |name: &str, color| TagEditRequest::Add {
        name: name.into(),
        color,
    };
    assert_eq!(writer_edits(vec![add(" ", 0)]), Err(TagEditRefusal::BlankName));
    assert_eq!(
        writer_edits(vec![add("a\nb", 0)]),
        Err(TagEditRefusal::NameWithLineBreak)
    );
    assert_eq!(
        writer_edits(vec![add("Work", 8)]),
        Err(TagEditRefusal::NotAColor { color: 8 })
    );
    assert_eq!(
        writer_edits(vec![TagEditRequest::Remove { name: String::new() }]),
        Err(TagEditRefusal::BlankName)
    );
    assert_eq!(
        writer_edits(vec![add("Work", 7), TagEditRequest::Remove { name: "Old".into() }]),
        Ok(vec![
            TagEdit::Add(TagRef {
                name: "Work".into(),
                color: 7
            }),
            TagEdit::Remove("Old".into())
        ])
    );
}
