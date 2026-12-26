use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::validation::NameRules;
use cmdr_main_db::proposals::{GroupIntent, NewSweep};
use cmdr_main_db::proposals::{get_group, page_ops};
use cmdr_main_db::types::{ProposalStatus, ProposalVerb};
use cmdr_main_db::{MIGRATIONS, run_migrations};
use cmdr_multi_rename::plan::{Compiled, MultiRenameSpec, NameEdits, NoMedia, PreviewRow, RowStatus, preview_names};
use cmdr_operation_log::types::Initiator;
#[cfg(all(test, unix))] // For the cells that place real links.
use cmdr_tools::testing::actions::multi_rename::granted::{loader_for, without_what_links_lead_to};
use cmdr_tools::testing::actions::multi_rename::*;
use cmdr_tools::testing::policy::{Caller, ToolCtx};
#[cfg(all(test, unix))] // For the cells that place real links.
use cmdr_tools::testing::read::inspect::Held;
use cmdr_tools::testing::sensitive::Protected;
use serde_json::{Value, json};
use tauri::Manager;

const DIR: &str = "/trips/lisbon";

/// [`DIR`] as the pane's typed folder.
fn dir() -> &'static AppPath {
    AppPath::from_normalized(DIR).expect("a canonical folder")
}

fn file(name: &str) -> FileEntry {
    FileEntry {
        size: Some(100),
        modified_at: Some(1_781_557_809),
        inode: Some(7),
        ..FileEntry::test_row(name, format!("{DIR}/{name}"), false, false)
    }
}

fn preview_of(params: Value, folder: &[FileEntry], batch: &[&str]) -> Vec<PreviewRow> {
    let request = parse_request(&params).expect("valid params");
    let compiled = Compiled::new(&request.spec).expect("spec runs");
    let names: Vec<String> = batch.iter().map(|s| (*s).to_string()).collect();
    preview_names(
        &compiled,
        &cmdr_operations::testing::app_path_buf(DIR),
        NameRules::POSIX,
        &names,
        folder,
        &NameEdits::default(),
        &NoMedia,
    )
}

/// Stands in for the window: answers a push of `pane`'s state with OK, or with `refusal`.
fn answer_state_pushes(app: &tauri::App<tauri::test::MockRuntime>, pane: &'static str, refusal: Option<&'static str>) {
    use tauri::{Emitter, Listener};
    let handle = app.handle().clone();
    app.listen_any("mcp-sync-state", move |event| {
        let asked: Value = serde_json::from_str(event.payload()).expect("a payload");
        assert_eq!(asked["pane"], pane);
        let answer = json!({ "requestId": asked["requestId"], "ok": refusal.is_none(), "error": refusal });
        handle.emit("mcp-response", answer).expect("the answer goes out");
    });
}

/// The files come off the pane's pushed state, so the tool asks for a fresh push first, and a pane
/// that can't vouch for its rows (#2260) ends the call before anything is previewed or proposed.
#[tokio::test]
async fn a_pane_that_cannot_vouch_for_its_rows_ends_the_call() {
    let app = tauri::test::mock_app();
    app.manage(cmdr_ui_state::PaneStateStore::new());
    answer_state_pushes(&app, "right", Some("The rows kept changing."));
    let ctx = ToolCtx::for_test(
        Caller::External { direct: false },
        tokio_util::sync::CancellationToken::new(),
    );
    let error = execute_multi_rename(app.handle(), &ctx, &json!({ "pane": "right" }))
        .await
        .expect_err("no preview off rows nobody can vouch for");
    assert_eq!(error.message, "The rows kept changing.");
}

// ── Params ────────────────────────────────────────────────────────────────────

/// A bare call is a dry run of the sheet's blank settings, which renames nothing.
#[test]
fn a_bare_call_is_a_dry_run_of_the_blank_settings() {
    let request = parse_request(&json!({})).expect("valid");
    assert!(request.dry_run);
    assert_eq!(request.spec.name_mask, "[N]");
    assert_eq!(request.spec.extension_mask, "[E]");
    assert_eq!(
        (request.start, request.limit, request.filter),
        (0, DEFAULT_LIMIT, RowFilter::All)
    );
    let rows = preview_of(json!({}), &[file("a.jpg")], &["a.jpg"]);
    assert_eq!(rows[0].status, RowStatus::Unchanged);
}

/// Every knob the sheet has reaches the spec under its own name.
#[test]
fn every_sheet_knob_is_a_param() {
    let request = parse_request(&json!({
        "nameMask": "[N]_[C]",
        "extensionMask": "[E]",
        "search": "a|b",
        "replace": "x|y",
        "caseSensitive": true,
        "firstOnly": true,
        "includeExtension": true,
        "regex": false,
        "substitute": true,
        "case": "upper",
        "removeDiacritics": true,
        "greekToLatin": true,
        "normalizeUnicode": true,
    }))
    .expect("valid");
    let spec = request.spec;
    assert_eq!(
        (spec.name_mask.as_str(), spec.search.as_str(), spec.replace.as_str()),
        ("[N]_[C]", "a|b", "x|y")
    );
    assert!(spec.case_sensitive && spec.first_only && spec.include_extension && spec.substitute);
    assert!(spec.remove_diacritics && spec.greek_to_latin && spec.normalize_unicode && !spec.regex);
    assert_eq!(spec.case, crate::multi_rename::transform::CaseChange::Upper);
}

#[test]
fn bad_params_are_refused_with_the_field_named() {
    let err = parse_request(&json!({ "case": "sideways" })).expect_err("unknown case");
    assert!(err.message.contains("wrong type"), "{}", err.message);
    parse_request(&json!({ "limit": 0 })).expect_err("zero limit");
    parse_request(&json!({ "limit": MAX_LIMIT + 1 })).expect_err("limit cap");
    parse_request(&json!({ "filter": "ready" })).expect_err("unknown filter");
    parse_request(&json!({ "names": "a.jpg" })).expect_err("names must be an array");
}

/// A media field is a mask like any other: the tool reads the files' EXIF and tags itself.
/// A mask that doesn't parse is still the sheet's typed spec error.
#[test]
fn a_mask_with_media_fields_compiles_and_a_bad_mask_is_a_typed_spec_error() {
    for spec in [
        json!({ "nameMask": "[=exif.taken|modified:YMD] [N]" }),
        json!({ "extensionMask": "[=tag.genre]" }),
    ] {
        let request = parse_request(&spec).expect("valid params");
        assert!(compile(&request.spec).expect("compiles").uses_media(), "{spec}");
    }
    let request = parse_request(&json!({ "nameMask": "[N" })).expect("valid params");
    let err = compile(&request.spec).err().expect("a bad mask");
    let data = err.data.expect("typed");
    assert_eq!(data["refusal"], "invalidSpec");
    assert_eq!(data["specError"]["type"], "nameMask");
}

/// Paging a proposal would silently propose a slice, so it's refused.
#[test]
fn paging_params_beside_a_proposal_are_refused() {
    parse_request(&json!({ "dryRun": false, "limit": 10 })).expect_err("limit is dry-run only");
    parse_request(&json!({ "dryRun": false, "start": 10 })).expect_err("start is dry-run only");
    assert!(!parse_request(&json!({ "dryRun": false })).expect("valid").dry_run);
}

/// The schema has to declare exactly the knobs the parser reads, or a knob is unreachable
/// (the schema gate refuses undeclared keys).
#[test]
fn the_schema_declares_every_spec_knob() {
    let tool = cmdr_tools::testing::every_listed_tool()
        .into_iter()
        .find(|t| t.name == "multi_rename")
        .expect("multi_rename is in the table");
    let props = tool.input_schema["properties"].as_object().expect("properties").clone();
    for knob in spec_knob_names() {
        assert!(props.contains_key(&knob), "schema is missing '{knob}'");
    }
}

// ── Dry run ───────────────────────────────────────────────────────────────────

/// A media field reads file contents, so an outside client off direct mode gets what `inspect_file`
/// answers it. Closes the side door past `admit`.
#[test]
fn media_fields_answer_what_a_contents_tool_answers() {
    use cmdr_main_db::types::TurnOrigin;
    use cmdr_tools::testing::policy::Caller;

    let refused = media_fields_admitted(Caller::External { direct: false }).expect_err("off direct mode");
    assert_eq!(refused.data, Some(json!({ "refusal": "directModeOff" })));
    assert!(media_fields_admitted(Caller::External { direct: true }).is_ok());
    for origin in [TurnOrigin::Text, TurnOrigin::Wake] {
        assert!(media_fields_admitted(Caller::Agent { origin }).is_ok(), "{origin:?}");
    }
}

/// `start` / `limit` page the preview while the counts cover every row.
#[test]
fn a_dry_run_pages_the_preview_and_counts_every_row() {
    let folder: Vec<FileEntry> = (1..=5).map(|i| file(&format!("img{i}.jpg"))).collect();
    let batch: Vec<String> = folder.iter().map(|f| f.name.wire().into_owned()).collect();
    let batch: Vec<&str> = batch.iter().map(String::as_str).collect();
    let rows = preview_of(json!({ "nameMask": "trip_[C]" }), &folder, &batch);

    let page = dry_run_page(dir(), &rows, 1, 2, RowFilter::All);
    assert_eq!(page.counts.ready, 5);
    assert_eq!((page.total, page.start, page.returned, page.truncated), (5, 1, 2, true));
    let names: Vec<_> = page
        .rows
        .iter()
        .map(|r| (r.old_name.as_str(), r.new_name.as_str()))
        .collect();
    assert_eq!(names, vec![("img2.jpg", "trip_2.jpg"), ("img3.jpg", "trip_3.jpg")]);

    let last = dry_run_page(dir(), &rows, 4, 2, RowFilter::All);
    assert_eq!((last.returned, last.truncated), (1, false));
}

/// The problems filter lists the rows the sheet would flag, and nothing else.
#[test]
fn the_problems_filter_keeps_only_flagged_rows() {
    let folder = vec![file("a.jpg"), file("b.jpg"), file("taken.jpg")];
    // `a` and `b` both become `taken.jpg`, which a file that stays already holds.
    let rows = preview_of(json!({ "nameMask": "taken" }), &folder, &["a.jpg", "b.jpg"]);
    let page = dry_run_page(dir(), &rows, 0, 50, RowFilter::Problems);
    assert_eq!(page.counts.problems, 2);
    assert_eq!(page.total, 2);
    assert!(page.rows.iter().all(|r| r.status.is_problem()));
}

// ── Proposal ──────────────────────────────────────────────────────────────────

fn migrated_conn() -> rusqlite::Connection {
    let conn = crate::sqlite_util::open_in_memory().expect("in-memory db");
    conn.execute_batch("PRAGMA foreign_keys = ON;").expect("pragma");
    run_migrations(&conn, MIGRATIONS).expect("migrate");
    conn
}

/// The non-dry run stages ONLY the ready rows as one pending rename group, each carrying what
/// its file looked like, and renames nothing.
#[test]
fn a_proposal_stages_the_ready_rows_as_one_pending_rename_group() {
    let folder = vec![file("a.jpg"), file("b.jpg"), file("keep.txt")];
    let rows = preview_of(
        json!({ "nameMask": "[N]_lisbon" }),
        &folder,
        &["a.jpg", "b.jpg", "gone.jpg"],
    );
    assert_eq!(Counts::of(&rows).problems, 1, "gone.jpg is Missing");

    let group = rename_group(
        "root",
        dir(),
        &rows,
        &folder,
        Some("Tag the trip".into()),
        Initiator::AiClient,
    )
    .expect("ready rows");
    let conn = migrated_conn();
    let sweep = NewSweep {
        conversation_id: None,
        created_by_model: None,
        rationale: None,
    };
    let proposed =
        cmdr_suggested_ops::propose(&conn, &sweep, std::slice::from_ref(&group), 1_800_000_000).expect("proposed");
    let group_id = proposed.group_ids[0];

    let stored = get_group(&conn, group_id).expect("read").expect("group exists");
    assert_eq!(stored.verb, ProposalVerb::Rename);
    assert_eq!(
        stored.proposer,
        Initiator::AiClient,
        "the group remembers who proposed it"
    );
    assert_eq!(stored.status, ProposalStatus::Pending);
    assert_eq!(stored.destination.as_ref().map(|p| p.wire()).as_deref(), Some(DIR));
    assert_eq!(stored.display_name, "Rename two files in lisbon");

    let ops = page_ops(&conn, group_id, 100, 0).expect("ops");
    let pairs: Vec<_> = ops
        .iter()
        .map(|op| (op.source_path.as_str(), op.destination.as_deref()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("/trips/lisbon/a.jpg", Some("a_lisbon.jpg")),
            ("/trips/lisbon/b.jpg", Some("b_lisbon.jpg"))
        ]
    );
    assert_eq!(
        (ops[0].snapshot_size, ops[0].snapshot_mtime, ops[0].snapshot_inode),
        (Some(100), Some(1_781_557_809), Some(7))
    );
}

/// A drive folder's rows join by the app path's own `/`, on every OS: a `Path` join gave
/// `C:/trips/lisbon\a.jpg` on Windows, a source the approval couldn't find. A listed name
/// holding `\` (another OS's listing) can't be one name there, so the batch refuses typed.
#[test]
fn a_drive_folders_rows_join_with_the_app_paths_slash() {
    let folder = AppPath::from_normalized_as("C:/trips/lisbon", cmdr_fs::app_path::PathFlavor::Windows)
        .expect("a canonical drive folder");
    let entries = vec![file("a.jpg")];
    let rows = preview_of(json!({ "nameMask": "[N]_x" }), &entries, &["a.jpg"]);
    let group = rename_group("root", folder, &rows, &entries, None, Initiator::Agent).expect("a ready row");
    let GroupIntent::Rename { parent, renames } = group.intent else {
        panic!("a rename group");
    };
    assert_eq!(parent, "C:/trips/lisbon");
    let sources: Vec<&str> = renames.iter().map(|r| r.source_path.as_str()).collect();
    assert_eq!(sources, vec!["C:/trips/lisbon/a.jpg"]);

    let entries = vec![file("a\\b.jpg")];
    let rows = preview_of(json!({ "nameMask": "[N]_x" }), &entries, &["a\\b.jpg"]);
    assert_eq!(
        rename_group("root", folder, &rows, &entries, None, Initiator::Agent).expect_err("not one name under a drive"),
        ProposalRefusal::NameNotJoinable {
            name: "a\\b.jpg".to_owned()
        }
    );
}

#[test]
fn a_batch_with_nothing_ready_is_refused_rather_than_staged_empty() {
    let folder = vec![file("a.jpg")];
    let rows = preview_of(json!({}), &folder, &["a.jpg"]);
    assert_eq!(
        rename_group("root", dir(), &rows, &folder, None, Initiator::Agent).expect_err("nothing ready"),
        ProposalRefusal::NothingReady
    );
}

// ── Media fields ──────────────────────────────────────────────────────────────

mod media {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use cmdr_listing::testing::{TestListing, TestListingGuard};
    use cmdr_local::reading::list_directory_core;
    use cmdr_media_meta::{MediaFacts, MediaField, ReadError};
    use jiff::civil::date;

    use super::*;
    use crate::multi_rename::app_host::app_multi_rename;
    use crate::test_support::{TestDir, wait_until, wait_until_async};
    use cmdr_fs::ignore_poison::IgnorePoison;
    use cmdr_multi_rename::media::{FileJob, Loader};

    /// Under nextest's 8 s limit, so a stuck read fails with the wait's message.
    const WAIT: Duration = Duration::from_secs(5);

    /// A scratch folder with `files`, its listing entries, and a cached listing on `root`.
    fn folder(tag: &str, files: &[&str]) -> (TestDir, Vec<FileEntry>, TestListingGuard) {
        let dir = TestDir::new(tag);
        for name in files {
            std::fs::write(dir.join(name), b"x").expect("scratch dir is writable");
        }
        let entries =
            list_directory_core(&dir, &crate::host_wiring::listing::backends::AppListings).expect("the dir lists");
        let listing = TestListing::new()
            .volume("root")
            .path(&*crate::test_support::native_app_path(&dir).wire())
            .entries(entries.clone())
            .insert(crate::listing_host::listings(), tag);
        (dir, entries, listing)
    }

    /// A scratch folder's native path as the app path a pane shows it at.
    fn as_app(dir: &std::path::Path) -> AppPathBuf {
        AppPathBuf::from_native(dir).expect("a scratch folder is plain text")
    }

    /// Which files a reader was handed.
    #[derive(Clone, Default)]
    struct Calls(Arc<Mutex<Vec<String>>>);

    impl Calls {
        fn is_empty(&self) -> bool {
            self.0.lock_ignore_poison().is_empty()
        }
    }

    fn loader(
        calls: &Calls,
        answer: impl Fn(&FileJob) -> Result<MediaFacts, ReadError> + Send + Sync + 'static,
    ) -> Loader {
        let calls = calls.clone();
        Loader {
            reader: Arc::new(move |job: &FileJob| {
                calls.0.lock_ignore_poison().push(job.name.clone());
                answer(job)
            }),
            emit: Arc::new(|_| {}),
            parallel: 4,
            volume_gone: Arc::new(|| false),
        }
    }

    /// A photo taken on 2024-05-06, a song titled "Harder", one that won't parse, and
    /// one with nothing in it.
    fn facts(job: &FileJob) -> Result<MediaFacts, ReadError> {
        match job.name.as_str() {
            "photo.jpg" => Ok(MediaFacts {
                taken: Some(date(2024, 5, 6).at(7, 8, 9, 0)),
                ..MediaFacts::default()
            }),
            "song.mp3" => Ok(MediaFacts {
                title: Some("Harder".to_string()),
                ..MediaFacts::default()
            }),
            "broken.jpg" => Err(ReadError::Io("not a JPEG".to_string())),
            _ => Ok(MediaFacts::default()),
        }
    }

    const FILES: [&str; 5] = ["photo.jpg", "song.mp3", "broken.jpg", "blank.jpg", "notes.txt"];

    /// The folder's files in the listing's order, which is the order a sheet over every row renames in.
    fn names(entries: &[FileEntry]) -> Vec<String> {
        entries.iter().map(|e| e.name.wire().into_owned()).collect()
    }

    fn specs() -> Vec<MultiRenameSpec> {
        [
            json!({ "nameMask": "[=exif.taken:YMD] [N]" }),
            json!({ "nameMask": "[=exif.taken|modified:YMD] [N]" }),
            json!({ "nameMask": "[=tag.title]" }),
        ]
        .iter()
        .map(|params| parse_request(params).expect("valid params").spec)
        .collect()
    }

    /// Opens a sheet session over the folder and reads it through with `loader`.
    async fn read_sheet(listing: &TestListingGuard, loader: Loader) -> String {
        let id = app_multi_rename()
            .open(listing.id(), true, None, 0)
            .expect("the session opens")
            .session_id;
        app_multi_rename()
            .start_media_with(&id, loader)
            .expect("the read starts");
        wait_until_async(WAIT, "the sheet's media read", || {
            app_multi_rename().media_progress(&id).is_ok_and(|p| p.done)
        })
        .await;
        id
    }

    /// The tool's preview is the sheet's, row for row: same values, same `NoValue` and
    /// `Unreadable`, same `|modified` fallback.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_media_mask_previews_exactly_as_the_sheet_does() {
        let (dir, entries, listing) = folder("mcp-rename-media-same", &FILES);
        let sheet = read_sheet(&listing, loader(&Calls::default(), facts)).await;

        let media = read_media(
            &as_app(&dir),
            &names(&entries),
            &entries,
            &[],
            loader(&Calls::default(), facts),
            MAX_MEDIA_READS,
        )
        .await
        .expect("the tool reads");

        for spec in specs() {
            let compiled = compile(&spec).expect("compiles");
            let ours = preview(
                &compiled,
                &cmdr_operations::testing::app_path_of(&dir),
                NameRules::POSIX,
                &names(&entries),
                &entries,
                Some(&media),
            );
            let theirs = app_multi_rename()
                .preview(&sheet, &spec)
                .expect("the sheet previews")
                .rows;
            assert_eq!(ours, theirs, "{}", spec.name_mask);
        }
        let compiled = compile(&specs()[0]).expect("compiles");
        let rows = preview(
            &compiled,
            &cmdr_operations::testing::app_path_of(&dir),
            NameRules::POSIX,
            &names(&entries),
            &entries,
            Some(&media),
        );
        let mut statuses: Vec<_> = rows.iter().map(|r| (r.old_name.as_str(), r.status.clone())).collect();
        statuses.sort_by_key(|(name, _)| *name);
        let field = MediaField::ExifTaken;
        assert_eq!(
            statuses,
            vec![
                ("blank.jpg", RowStatus::NoValue { field }),
                ("broken.jpg", RowStatus::Unreadable { field }),
                ("notes.txt", RowStatus::NoValue { field }),
                ("photo.jpg", RowStatus::Ready),
                ("song.mp3", RowStatus::NoValue { field }),
            ]
        );
        app_multi_rename().close(&sheet);
    }

    /// An agent working under a grant can put a link to anywhere in its own folder: what's behind one, a file's
    /// tags or a folder, never reaches a preview, though the listing still shows the file it replaced.
    #[cfg(unix)] // places a real link
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_link_gives_nothing_to_a_caller_that_doesnt_read_through_links() {
        let (dir, entries, _listing) = folder("mcp-rename-media-links", &FILES);
        let photo = dir.join("photo.jpg");
        std::fs::remove_file(&photo).expect("the photo");
        std::os::unix::fs::symlink(dir.join("song.mp3"), &photo).expect("a link in its place");
        for (reads_through_links, read) in [(true, true), (false, false)] {
            let (calls, refused) = (Calls::default(), RefusedReads::default());
            let media = read_media(
                &as_app(&dir),
                &["photo.jpg".to_string()],
                &entries,
                &[],
                gated(loader(&calls, facts), &refused, reads_through_links),
                MAX_MEDIA_READS,
            )
            .await
            .expect("read");
            assert_eq!(!calls.is_empty(), read, "through links: {reads_through_links}");
            assert_eq!(media.progress().read, media.progress().total, "answered either way");
        }
        let link = |to_folder: bool| FileEntry::test_row("link", format!("{DIR}/link"), to_folder, true);
        assert!(!without_what_links_lead_to(vec![link(true)])[0].is_directory);
        assert!(
            without_what_links_lead_to(vec![FileEntry::test_row("d", format!("{DIR}/d"), true, false)])[0].is_directory
        );
    }

    /// ❗ A media field is what's inside a file: a folder swapped for a link since the pane was judged gives none.
    #[cfg(unix)] // swaps a folder for a link
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_grant_reads_the_media_fields_of_the_file_that_was_judged() {
        use crate::tool_cells::grant_rig::{Given, rig};
        use cmdr_media_meta::test_fixtures::exif_jpeg;

        let rig = rig("rename-swap", Given::home(&[]).with_contents());
        for (folder, taken) in [
            ("Work/files", "2001:02:03 04:05:06"),
            ("Documents/files", "1999:02:03 04:05:06"),
        ] {
            let photo = exif_jpeg(&[exif::Field {
                tag: exif::Tag::DateTimeOriginal,
                ifd_num: exif::In::PRIMARY,
                value: exif::Value::Ascii(vec![taken.as_bytes().to_vec()]),
            }]);
            std::fs::create_dir_all(rig.home(folder)).expect("a folder");
            std::fs::write(rig.home(folder).join("photo.jpg"), photo).expect("a photo");
        }
        let work = rig.home("Work/files");
        let folder = as_app(&work);
        let mut photo = FileEntry::test_row("photo.jpg", rig.text("Work/files/photo.jpg"), false, false);
        photo.size = Some(std::fs::metadata(work.join("photo.jpg")).expect("its size").len());
        let held = Held::of(rig.scope());
        let named = async |held: Option<&Held>| {
            let (names, siblings) = (["photo.jpg".to_string()], [photo.clone()]);
            let loader = loader_for(held, &folder, "root".into(), &tokio::runtime::Handle::current());
            let media = read_media(&folder, &names, &siblings, &[], loader, MAX_MEDIA_READS).await;
            let compiled = compile(
                &parse_request(&json!({ "nameMask": "[=exif.taken:YMD]" }))
                    .expect("parses")
                    .spec,
            )
            .expect("compiles");
            let media = media.expect("read");
            preview(&compiled, &folder, NameRules::POSIX, &names, &siblings, Some(&media))[0]
                .new_name
                .clone()
        };
        assert_eq!(named(Some(&held)).await, "20010203.jpg");

        std::fs::rename(&work, rig.home("Work/moved")).expect("moved away");
        std::os::unix::fs::symlink(rig.home("Documents/files"), &work).expect("a link in its place");
        assert_eq!(named(None).await, "19990203.jpg", "where the link leads");
        let led_out = named(Some(&held)).await;
        assert!(!led_out.contains("1999") && !led_out.contains("2001"), "{led_out}");
    }

    /// An open sheet already read the folder: the tool takes its values and reads nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_open_sheets_reads_are_reused_rather_than_read_again() {
        let (dir, entries, listing) = folder("mcp-rename-media-reuse", &FILES);
        let sheet = read_sheet(&listing, loader(&Calls::default(), facts)).await;
        let open = app_multi_rename().media_over("root", &cmdr_operations::testing::app_path_of(&dir));
        assert_eq!(open.len(), 1, "the sheet's session is over this folder");

        let calls = Calls::default();
        let media = read_media(
            &as_app(&dir),
            &names(&entries),
            &entries,
            &open,
            loader(&calls, |_| Ok(MediaFacts::default())),
            1,
        )
        .await
        .expect("nothing left to read, so the cap doesn't bite");

        assert!(calls.is_empty(), "read nothing");
        let spec = &specs()[2];
        let compiled = compile(spec).expect("compiles");
        assert_eq!(
            preview(
                &compiled,
                &cmdr_operations::testing::app_path_of(&dir),
                NameRules::POSIX,
                &names(&entries),
                &entries,
                Some(&media)
            ),
            app_multi_rename()
                .preview(&sheet, spec)
                .expect("the sheet previews")
                .rows
        );
        app_multi_rename().close(&sheet);
    }

    /// Past the cap of files left to read, the tool refuses, typed, before reading any.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn more_media_files_to_read_than_the_cap_is_a_typed_refusal() {
        let (dir, entries, _listing) = folder("mcp-rename-media-cap", &FILES);
        let calls = Calls::default();

        let err = read_media(&as_app(&dir), &names(&entries), &entries, &[], loader(&calls, facts), 3)
            .await
            .err()
            .expect("four media files, a cap of three");

        assert_eq!(
            err.data,
            Some(
                json!({ "refusal": "invalidSpec", "specError": { "type": "tooManyMediaFiles", "files": 4, "max": 3 } })
            )
        );
        assert!(calls.is_empty(), "read nothing");
    }

    /// A call that goes away (the client hung up) stops its read at the next fetch.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dropped_call_cancels_its_read() {
        let (dir, entries, _listing) = folder("mcp-rename-media-cancel", &["slow.jpg"]);
        let seen: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::default();
        let reader_saw = Arc::clone(&seen);
        let slow = loader(&Calls::default(), move |job| {
            *reader_saw.lock_ignore_poison() = Some(Arc::clone(&job.cancel));
            // On a blocking thread, so the sync wait is fine; bounded, so a broken cancel can't hang the runtime's
            // shutdown (its panic makes the file unreadable, and the assert below fails).
            wait_until(WAIT, "the call's cancel", || job.cancel.load(Ordering::Relaxed));
            Err(ReadError::Cancelled)
        });
        let names = vec!["slow.jpg".to_string()];

        let folder = as_app(&dir);
        let call = read_media(&folder, &names, &entries, &[], slow, MAX_MEDIA_READS);
        let timed_out = tokio::time::timeout(Duration::from_millis(200), call).await;

        assert!(timed_out.is_err(), "the read was still going");
        let cancel = seen.lock_ignore_poison().clone().expect("the reader started");
        assert!(cancel.load(Ordering::Relaxed), "dropping the call cancels the read");
    }

    // ── The sensitive-content gate ──────────────────────────────────────────────

    fn keyed_title(_: &FileJob) -> Result<MediaFacts, ReadError> {
        Ok(MediaFacts {
            title: Some("-----BEGIN OPENSSH PRIVATE KEY-----".to_string()),
            ..MediaFacts::default()
        })
    }

    /// `tag.title` and `tag.comment` are file-derived text that reaches the model in a preview, and
    /// the content check runs wherever text forms.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_media_field_holding_a_private_key_reads_as_refused() {
        let (dir, entries, _listing) = folder("mcp-rename-key", &["song.mp3"]);
        let refused = RefusedReads::default();

        let media = read_media(
            &as_app(&dir),
            &names(&entries),
            &entries,
            &[],
            gated(loader(&Calls::default(), keyed_title), &refused, true),
            MAX_MEDIA_READS,
        )
        .await
        .expect("the tool reads");

        assert_eq!(refused.take(), vec![Protected::PrivateKey]);
        let rows = preview(
            &title_mask(),
            &cmdr_operations::testing::app_path_of(&dir),
            NameRules::POSIX,
            &names(&entries),
            &entries,
            Some(&media),
        );
        assert_eq!(
            rows[0].status,
            RowStatus::Unreadable {
                field: MediaField::TagTitle
            }
        );
        assert!(!rows[0].new_name.contains("PRIVATE KEY"));
    }

    /// An open sheet's answer runs no reader, so it needs the same look before it's taken.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_open_sheets_answer_holding_a_private_key_is_not_taken() {
        let (dir, entries, listing) = folder("mcp-rename-key-sheet", &["song.mp3"]);
        let sheet = read_sheet(&listing, loader(&Calls::default(), keyed_title)).await;
        let open = app_multi_rename().media_over("root", &cmdr_operations::testing::app_path_of(&dir));
        assert_eq!(open.len(), 1, "the sheet's session is over this folder");
        let refused = RefusedReads::default();

        let media = read_media(
            &as_app(&dir),
            &names(&entries),
            &entries,
            &open,
            gated(loader(&Calls::default(), keyed_title), &refused, true),
            MAX_MEDIA_READS,
        )
        .await
        .expect("the tool reads");

        assert_eq!(refused.take(), vec![Protected::PrivateKey]);
        let rows = preview(
            &title_mask(),
            &cmdr_operations::testing::app_path_of(&dir),
            NameRules::POSIX,
            &names(&entries),
            &entries,
            Some(&media),
        );
        assert!(!rows[0].new_name.contains("PRIVATE KEY"));
        app_multi_rename().close(&sheet);
    }

    /// A cached listing over `dir/.ssh`, holding `files`.
    fn protected_folder(dir: &TestDir, tag: &str, files: &[&str]) -> (PathBuf, Vec<FileEntry>, TestListingGuard) {
        let folder = dir.join(".ssh");
        std::fs::create_dir(&folder).expect("scratch dir is writable");
        for name in files {
            std::fs::write(folder.join(name), b"x").expect("scratch dir is writable");
        }
        let entries =
            list_directory_core(&folder, &crate::host_wiring::listing::backends::AppListings).expect("the dir lists");
        let listing = TestListing::new()
            .volume("root")
            .path(&*crate::test_support::native_app_path(&folder).wire())
            .entries(entries.clone())
            .insert(crate::listing_host::listings(), tag);
        (folder, entries, listing)
    }

    fn title_mask() -> Compiled {
        compile(
            &parse_request(&json!({ "nameMask": "[=tag.title]" }))
                .expect("valid")
                .spec,
        )
        .expect("compiles")
    }

    /// `tag.comment` and `tag.title` are file-derived text, so a media row in a protected
    /// folder doesn't read the file at all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_media_row_on_a_protected_path_reads_nothing() {
        let dir = TestDir::new("mcp-rename-gate");
        let (folder, entries, _listing) = protected_folder(&dir, "mcp-rename-gate", &["song.mp3"]);
        let calls = Calls::default();
        let refused = RefusedReads::default();

        let media = read_media(
            &as_app(&folder),
            &names(&entries),
            &entries,
            &[],
            gated(loader(&calls, facts), &refused, true),
            MAX_MEDIA_READS,
        )
        .await
        .expect("the tool reads");

        assert!(calls.is_empty(), "the gate comes before the file is opened");
        assert_eq!(refused.take(), vec![Protected::Credentials]);
        let rows = preview(
            &title_mask(),
            &cmdr_operations::testing::app_path_of(&folder),
            NameRules::POSIX,
            &names(&entries),
            &entries,
            Some(&media),
        );
        assert_eq!(
            rows[0].status,
            RowStatus::Unreadable {
                field: MediaField::TagTitle
            }
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_symlink_to_a_protected_file_reads_nothing() {
        if cmdr_fs::testing::skip_without_symlinks() {
            return;
        }
        let (dir, _, _listing) = folder("mcp-rename-gate-link", &[]);
        std::fs::create_dir(dir.join(".ssh")).unwrap();
        std::fs::write(dir.join(".ssh/song.mp3"), b"x").unwrap();
        cmdr_fs::testing::symlink(dir.join(".ssh/song.mp3"), dir.join("song.mp3")).unwrap();
        let entries = list_directory_core(&dir, &crate::host_wiring::listing::backends::AppListings).unwrap();
        let wanted = vec!["song.mp3".to_string()];
        let calls = Calls::default();
        let refused = RefusedReads::default();

        read_media(
            &as_app(&dir),
            &wanted,
            &entries,
            &[],
            gated(loader(&calls, facts), &refused, true),
            MAX_MEDIA_READS,
        )
        .await
        .expect("the tool reads");

        assert!(calls.is_empty());
        assert_eq!(refused.take(), vec![Protected::Credentials]);
    }

    /// An open sheet read those files for a person. Taking its answers would walk straight past
    /// the gate, since no reader runs for them.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn answers_an_open_sheet_read_past_the_gate_are_not_taken() {
        let dir = TestDir::new("mcp-rename-gate-sheet");
        let (folder, entries, listing) = protected_folder(&dir, "mcp-rename-gate-sheet", &["song.mp3"]);
        let sheet = read_sheet(&listing, loader(&Calls::default(), facts)).await;
        let open = app_multi_rename().media_over("root", &cmdr_operations::testing::app_path_of(&folder));
        assert_eq!(open.len(), 1, "the sheet's session is over this folder");
        let calls = Calls::default();
        let refused = RefusedReads::default();

        let media = read_media(
            &as_app(&folder),
            &names(&entries),
            &entries,
            &open,
            gated(loader(&calls, facts), &refused, true),
            MAX_MEDIA_READS,
        )
        .await
        .expect("the tool reads");

        assert_eq!(refused.take(), vec![Protected::Credentials]);
        let rows = preview(
            &title_mask(),
            &cmdr_operations::testing::app_path_of(&folder),
            NameRules::POSIX,
            &names(&entries),
            &entries,
            Some(&media),
        );
        assert_ne!(
            rows[0].new_name, "Harder.mp3",
            "the sheet's answer stayed with the sheet"
        );
        assert_eq!(
            rows[0].status,
            RowStatus::Unreadable {
                field: MediaField::TagTitle
            }
        );
        app_multi_rename().close(&sheet);
    }

    /// A folder's worth of refusals is no sign the volume is dying: the rest still read.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refused_rows_do_not_make_the_loader_give_up_on_the_volume() {
        if cmdr_fs::testing::skip_without_symlinks() {
            return;
        }
        let (dir, _, _listing) = folder("mcp-rename-gate-many", &["photo.jpg"]);
        std::fs::create_dir(dir.join(".ssh")).unwrap();
        let mut wanted = Vec::new();
        for n in 0..6 {
            let name = format!("link{n}.jpg");
            std::fs::write(dir.join(".ssh").join(&name), b"x").unwrap();
            cmdr_fs::testing::symlink(dir.join(".ssh").join(&name), dir.join(&name)).unwrap();
            wanted.push(name);
        }
        wanted.push("photo.jpg".to_string());
        let entries = list_directory_core(&dir, &crate::host_wiring::listing::backends::AppListings).unwrap();
        let calls = Calls::default();
        let refused = RefusedReads::default();
        let serial = Loader {
            parallel: 1,
            ..loader(&calls, facts)
        };

        read_media(
            &as_app(&dir),
            &wanted,
            &entries,
            &[],
            gated(serial, &refused, true),
            MAX_MEDIA_READS,
        )
        .await
        .expect("the tool reads");

        assert_eq!(refused.take().len(), 6);
        assert_eq!(*calls.0.lock_ignore_poison(), vec!["photo.jpg".to_string()]);
    }

    /// The tool's own media read answers the call and nobody else: it sends no
    /// `multi-rename-media-progress` event, so no sheet hears of the tool's
    /// `mcp-multi-rename` pseudo-session.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_tools_media_read_sends_no_progress_event() {
        use tauri::Listener;

        use cmdr_main_db::types::TurnOrigin;
        use cmdr_tools::testing::policy::Caller;
        use cmdr_ui_state::pane_state::{PaneFileEntry, PaneState, PaneStateStore};

        let (dir, _entries, _listing) = folder("mcp-rename-media-silent", &["song.mp3", "photo.jpg"]);
        let app = tauri::test::mock_app();
        let store = PaneStateStore::new();
        store.set_left(PaneState {
            path: as_app(&dir).wire().into_owned(),
            volume_id: Some("root".to_string()),
            files: ["photo.jpg", "song.mp3"]
                .iter()
                .map(|name| PaneFileEntry {
                    name: name.to_string(),
                    path: as_app(&dir.join(name)).wire().into_owned(),
                    ..PaneFileEntry::default()
                })
                .collect(),
            ..PaneState::default()
        });
        store.set_focused_pane("left".to_string());
        app.manage(store);
        answer_state_pushes(&app, "left", None);
        let heard = Arc::new(Mutex::new(0_usize));
        app.listen_any("multi-rename-media-progress", {
            let heard = Arc::clone(&heard);
            move |_| *heard.lock_ignore_poison() += 1
        });
        let ctx = ToolCtx::for_test(
            Caller::Agent {
                origin: TurnOrigin::Text,
            },
            tokio_util::sync::CancellationToken::new(),
        );

        execute_multi_rename(
            app.handle(),
            &ctx,
            &json!({ "pane": "left", "names": ["photo.jpg", "song.mp3"], "nameMask": "[=tag.title]" }),
        )
        .await
        .expect("the dry run answers");

        assert_eq!(*heard.lock_ignore_poison(), 0);
    }
}
