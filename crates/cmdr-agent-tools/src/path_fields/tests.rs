use super::*;

#[test]
fn each_write_tool_declares_its_paths_by_type() {
    let field = |pointer: &str, usage| PathField {
        pointer: pointer.to_string(),
        usage,
    };
    assert_eq!(path_fields("create_folder"), [field("/parent", PathUse::WriteTarget)]);
    assert_eq!(path_fields("create_file"), [field("/parent", PathUse::WriteTarget)]);
    assert_eq!(path_fields("tag"), [field("/paths/*", PathUse::WriteSource)]);
}

#[test]
fn a_tool_the_crate_doesnt_type_answers_nothing() {
    assert!(path_fields("list_dir").is_empty());
    assert!(path_fields("nope").is_empty());
}

#[test]
fn the_mark_never_reaches_the_wire() {
    for (tool, schema) in [
        ("create_folder", crate::schemas::create_folder()),
        ("create_file", crate::schemas::create_file()),
        ("tag", crate::schemas::tag_items()),
    ] {
        assert!(
            !schema.to_string().contains(MARK),
            "{tool}'s wire schema carries the mark"
        );
    }
}

/// A path field the type marks can't be missed: it's found nested, in an array, and behind an
/// `Option`, the three places a hand list drifted.
#[test]
fn the_walk_finds_a_mark_nested_in_arrays_and_options() {
    #[derive(Deserialize, JsonSchema, Debug)]
    #[allow(dead_code, reason = "a schema-only fixture")]
    struct Inner {
        destination: Option<WriteTargetText>,
    }
    #[derive(Deserialize, JsonSchema, Debug)]
    #[allow(dead_code, reason = "a schema-only fixture")]
    struct Outer {
        groups: Vec<Inner>,
        sources: Vec<WriteSourceText>,
        text: String,
    }
    let found: Vec<(String, PathUse)> = fields_of::<Outer>().into_iter().map(|f| (f.pointer, f.usage)).collect();
    assert_eq!(
        found,
        [
            ("/groups/*/destination".to_string(), PathUse::WriteTarget),
            ("/sources/*".to_string(), PathUse::WriteSource),
        ]
    );
}

/// No mark can hide: every `x-cmdr-path` in a tool's raw schema is a field the walk found, so a path
/// type held somewhere the walk doesn't look (a map, a shape it doesn't know) fails here.
#[test]
fn every_mark_in_every_request_schema_is_a_field_the_walk_found() {
    fn check<R: JsonSchema>(tool: &str) {
        assert_eq!(
            marks_in(&raw_schema_of::<R>()),
            fields_of::<R>().len(),
            "{tool}: a path type the walk doesn't find"
        );
    }
    check::<crate::write::CreateFolderRequest>("create_folder");
    check::<crate::write::CreateFileRequest>("create_file");
    check::<crate::write::TagItemsRequest>("tag");
    #[derive(Deserialize, JsonSchema, Debug)]
    #[allow(dead_code, reason = "a schema-only fixture")]
    struct InAMap {
        by_name: std::collections::BTreeMap<String, WriteTargetText>,
    }
    check::<InAMap>("a map of paths");
    assert_eq!(fields_of::<InAMap>()[0].pointer, "/by_name/*");
}
