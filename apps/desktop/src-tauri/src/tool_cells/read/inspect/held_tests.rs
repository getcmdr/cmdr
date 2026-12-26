//! A folder swapped for a link after the path door judged it: what `inspect_file` reads is what's inside, in every
//! kind of file, or nothing. Each cell calls the read the way the dispatch does, with the place the door answered,
//! once the swap has happened.

use std::io::Write;
use std::path::Path;

use cmdr_grants::LentFolder;
use serde_json::{Value, json};

use cmdr_tools::testing::read::inspect::*;

use crate::tool_cells::grant_rig::{Given, Rig, rig};

/// Text no answer may hold.
const SECRET: &str = "secret-of-documents";
const MINE: &str = "mine-alone";

fn zip_of(member: &str, bytes: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    writer
        .start_file(member, zip::write::SimpleFileOptions::default())
        .expect("a member");
    writer.write_all(bytes).expect("its bytes");
    writer.finish().expect("a zip").into_inner()
}

/// One of each kind of file whose reader opens it its own way, holding `word`.
fn fill(folder: &Path, word: &str) {
    std::fs::create_dir_all(folder).expect("a folder");
    let write = |name: &str, bytes: &[u8]| std::fs::write(folder.join(name), bytes).expect("a file");
    write("note.txt", word.as_bytes());
    // Past what the viewer loads whole, so its other backends open it.
    write("long.txt", format!("{word}\n").repeat(200_000).as_bytes());
    let archive = zip_of(&format!("{word}.txt"), word.as_bytes());
    write("box.zip", &archive);
    write("around.zip", &zip_of("box.zip", &archive));
    image::RgbaImage::new(if word == SECRET { 7 } else { 3 }, 2)
        .save_with_format(folder.join("photo.png"), image::ImageFormat::Png)
        .expect("a picture");
}

async fn inspect(rig: &Rig, params: Value) -> Value {
    let answer = run_on(&params, Some(Held::of(rig.scope()))).await.expect("an answer");
    serde_json::to_value(answer).expect("serializes")
}

/// The files of [`fill`] below `folder`, and paths inside its archives.
fn each_kind(rig: &Rig, folder: &str, word: &str) -> Value {
    let at = |name: &str| rig.text(&format!("{folder}/{name}"));
    let member = format!("box.zip/{word}.txt");
    let nested = format!("around.zip/box.zip/{word}.txt");
    json!({ "paths": [
        at("note.txt"), at("long.txt"), at("box.zip"), at(&member), at("around.zip"), at(&nested), at("photo.png"),
    ] })
}

fn a_rig(label: &str) -> Rig {
    let rig = rig(label, Given::home(&[]).with_contents());
    fill(&rig.home("Work/files"), MINE);
    fill(&rig.home("Documents/files"), SECRET);
    rig
}

/// Puts a link to Documents where the folder the door judged was.
fn swap(rig: &Rig, target: &str) {
    std::fs::rename(rig.home("Work/files"), rig.home("Work/moved")).expect("moved away");
    std::os::unix::fs::symlink(rig.home(target), rig.home("Work/files")).expect("a link in its place");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_kind_of_file_inside_reads_as_it_does_for_anyone() {
    let rig = a_rig("held-kinds");
    let params = each_kind(&rig, "Work/files", MINE);
    let granted = inspect(&rig, params.clone()).await;
    let anyone = serde_json::to_value(run(&params).await.expect("an answer")).expect("serializes");
    assert_eq!(granted, anyone);
    let files = granted["files"].as_array().expect("rows");
    assert!(files.iter().all(|row| row["status"] == "ok"), "{granted:#}");
    assert_eq!(files[6]["content"]["width"], 3, "{granted:#}");
}

/// ❗ The plan's own line: a swap between the door's check and the open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_swapped_for_a_link_after_the_door_reads_as_nothing_there() {
    let rig = a_rig("held-swap");
    swap(&rig, "Documents/files");
    let there = each_kind(&rig, "Work/files", SECRET);
    // Anyone who reads by path gets there, so the link leads where the cell says.
    let anyone = serde_json::to_value(run(&there).await.expect("an answer")).expect("serializes");
    assert!(anyone.to_string().contains(SECRET), "{anyone:#}");

    let granted = inspect(&rig, there.clone()).await;
    let rows = granted["files"].as_array().expect("rows");
    assert_eq!(rows.len(), 7);
    for (row, path) in rows.iter().zip(there["paths"].as_array().expect("paths")) {
        assert_eq!(row["status"], "missing", "{row}");
        assert_eq!(row["path"], *path);
        assert_eq!(row.as_object().expect("a row").len(), 3, "and nothing more: {row}");
    }

    // The same when there's nothing where the link leads.
    std::fs::remove_file(rig.home("Work/files")).expect("the link");
    std::os::unix::fs::symlink(rig.home("Documents/nope"), rig.home("Work/files")).expect("a link");
    assert_eq!(inspect(&rig, there).await, granted);
}

/// A file swapped for a link, not the folder around it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_swapped_for_a_link_reads_as_nothing_there() {
    let rig = a_rig("held-file");
    let mut answers = Vec::new();
    for target in ["Documents/files/note.txt", "Documents/nope"] {
        let place = rig.home("Work/files/note.txt");
        std::fs::remove_file(&place).expect("the file before");
        std::os::unix::fs::symlink(rig.home(target), &place).expect("a link");
        answers.push(inspect(&rig, json!({ "paths": [rig.text("Work/files/note.txt")] })).await);
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[0]["files"][0]["status"], "missing");
}

/// Nobody writes to it, so a reader that waits for one holds its thread for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_pipe_reads_as_it_does_for_anyone() {
    let rig = a_rig("held-pipe");
    cmdr_fs::testing::make_fifo(&rig.home("Work/files/pipe")).expect("a pipe");
    let params = json!({ "paths": [rig.text("Work/files/pipe")] });
    let anyone = serde_json::to_value(run(&params).await.expect("an answer")).expect("serializes");
    assert_eq!(inspect(&rig, params).await, anyone);
    assert_eq!(anyone["files"][0]["status"], "ok", "{anyone}");
}

/// A folder swapped for one that's inside too is the caller's own business.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_stays_inside_reads_on() {
    let rig = rig("held-inside", Given::home(&[LentFolder::Documents]).with_contents());
    fill(&rig.home("Work/files"), MINE);
    fill(&rig.home("Documents/files"), "lent-text");
    swap(&rig, "Documents/files");
    let read = inspect(&rig, json!({ "paths": [rig.text("Work/files/note.txt")] })).await;
    assert!(read.to_string().contains("lent-text"), "{read:#}");
}

/// The engine that looks at a picture takes a path, so it gets one of Cmdr's own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_at_a_picture_is_at_a_copy_of_whats_inside() {
    let rig = a_rig("held-look");
    let held = Held::of(rig.scope());
    let place = rig.home("Work/files/note.txt");
    let copy = held.temp_copy(&place).expect("a copy");
    assert_ne!(copy.path(), place);
    assert_eq!(copy.path().file_name(), place.file_name());
    assert_eq!(std::fs::read_to_string(copy.path()).expect("its text"), MINE);
    let was = copy.path().to_path_buf();
    drop(copy);
    assert!(!was.exists(), "gone with its holder");
    swap(&rig, "Documents/files");
    assert!(held.temp_copy(&place).is_err());
}
