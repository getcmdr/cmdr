//! `agent_activity` (v17): the activity view's own rows, only what no other store records. A
//! content read, a memory write, a quiet wake. The view merges these with the proposal spine, the
//! operation log, and the security log at read time (`crate::agent::activity`).
//!
//! ❌ No file content ever lands here: a read row names the path, the tool, and where the text
//! went ([`TextReach`]). A quiet wake's `reason` is the model's own sentence and stays in this DB:
//! ❌ never log it (`agent/wake/quiet.rs` says why).

use rusqlite::{Connection, Row, params};

use crate::agent::types::{ActivityActor, ActivityKind, ActivityTrigger, TextReach};
use crate::main_db::AgentStoreError;

/// The most paths one row keeps. A read of 200 files is one row that names the first 50 and counts
/// all 200, so a big `inspect_file` can't grow the table by a page of text.
pub const MAX_STORED_PATHS: usize = 50;

/// One row to write. `paths` is cut to [`MAX_STORED_PATHS`] on insert; `path_count` stays the real
/// count.
#[derive(Debug, Clone, PartialEq)]
pub struct NewActivity {
    pub at_ms: i64,
    pub kind: ActivityKind,
    pub actor: ActivityActor,
    pub trigger: Option<ActivityTrigger>,
    pub client_name: Option<String>,
    pub tool: Option<String>,
    pub paths: Vec<String>,
    pub path_count: u64,
    pub text_reach: Option<TextReach>,
    pub reason: Option<String>,
    pub model: Option<String>,
    pub conversation_id: Option<i64>,
}

/// One stored row, tokens parsed.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredActivity {
    pub id: i64,
    pub at_ms: i64,
    pub kind: ActivityKind,
    pub actor: ActivityActor,
    pub trigger: Option<ActivityTrigger>,
    pub client_name: Option<String>,
    pub tool: Option<String>,
    pub paths: Vec<String>,
    pub path_count: u64,
    pub text_reach: Option<TextReach>,
    pub reason: Option<String>,
    pub model: Option<String>,
    pub conversation_id: Option<i64>,
}

/// Write one row and return its id.
pub fn insert_activity(conn: &Connection, row: &NewActivity) -> Result<i64, AgentStoreError> {
    let kept: Vec<&String> = row.paths.iter().take(MAX_STORED_PATHS).collect();
    let paths = serde_json::to_string(&kept).map_err(AgentStoreError::ContentBlocks)?;
    let path_count = i64::try_from(row.path_count.max(row.paths.len() as u64)).unwrap_or(i64::MAX);
    conn.prepare_cached(
        "INSERT INTO agent_activity
            (at_ms, kind, source, trigger, client_name, tool, paths, path_count, text_reach, reason, model,
             conversation_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?
    .execute(params![
        row.at_ms,
        row.kind.as_token(),
        row.actor.as_token(),
        row.trigger.map(ActivityTrigger::as_token),
        row.client_name,
        row.tool,
        paths,
        path_count,
        row.text_reach.map(TextReach::as_token),
        row.reason,
        row.model,
        row.conversation_id,
    ])?;
    Ok(conn.last_insert_rowid())
}

/// Which rows a page wants. Empty lists mean any.
#[derive(Debug, Clone, Default)]
pub struct ActivityRowFilter {
    pub kinds: Vec<ActivityKind>,
    pub actors: Vec<ActivityActor>,
}

/// Up to `limit` rows strictly before `(at_ms, id)` in newest-first order (`None` = from the
/// newest), matching `filter`. A row whose token this build doesn't know is skipped: a page is
/// worth more than one row a newer build wrote.
pub fn activity_before(
    conn: &Connection,
    before: Option<(i64, i64)>,
    filter: &ActivityRowFilter,
    limit: u32,
) -> Result<Vec<StoredActivity>, AgentStoreError> {
    let (at_bound, id_bound) = before.unwrap_or((i64::MAX, i64::MAX));
    let mut sql = String::from(
        "SELECT id, at_ms, kind, source, trigger, client_name, tool, paths, path_count, text_reach, reason, model,
                conversation_id
         FROM agent_activity WHERE (at_ms < ?1 OR (at_ms = ?1 AND id < ?2))",
    );
    let mut bound: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(at_bound), Box::new(id_bound)];
    push_in(&mut sql, &mut bound, "kind", filter.kinds.iter().map(|k| k.as_token()));
    push_in(
        &mut sql,
        &mut bound,
        "source",
        filter.actors.iter().map(|a| a.as_token()),
    );
    sql.push_str(&format!(" ORDER BY at_ms DESC, id DESC LIMIT ?{}", bound.len() + 1));
    bound.push(Box::new(limit));
    let refs: Vec<&dyn rusqlite::ToSql> = bound.iter().map(|b| b.as_ref()).collect();
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(refs.as_slice())?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        match map_row(row)? {
            Some(activity) => out.push(activity),
            None => log::debug!(target: "agent::store", "skipped an agent_activity row with an unknown token"),
        }
    }
    Ok(out)
}

fn push_in<'a>(
    sql: &mut String,
    bound: &mut Vec<Box<dyn rusqlite::ToSql>>,
    column: &str,
    tokens: impl Iterator<Item = &'a str>,
) {
    let placeholders: Vec<String> = tokens
        .map(|token| {
            bound.push(Box::new(token.to_string()));
            format!("?{}", bound.len())
        })
        .collect();
    if !placeholders.is_empty() {
        sql.push_str(&format!(" AND {column} IN ({})", placeholders.join(", ")));
    }
}

fn map_row(row: &Row<'_>) -> Result<Option<StoredActivity>, AgentStoreError> {
    let kind: String = row.get(2)?;
    let actor: String = row.get(3)?;
    let trigger: Option<String> = row.get(4)?;
    let reach: Option<String> = row.get(9)?;
    let (Some(kind), Some(actor)) = (ActivityKind::from_token(&kind), ActivityActor::from_token(&actor)) else {
        return Ok(None);
    };
    let trigger = match trigger {
        Some(token) => match ActivityTrigger::from_token(&token) {
            Some(trigger) => Some(trigger),
            None => return Ok(None),
        },
        None => None,
    };
    let text_reach = match reach {
        Some(token) => match TextReach::from_token(&token) {
            Some(reach) => Some(reach),
            None => return Ok(None),
        },
        None => None,
    };
    let paths: String = row.get(7)?;
    let paths: Vec<String> = serde_json::from_str(&paths).map_err(AgentStoreError::ContentBlocks)?;
    let path_count: i64 = row.get(8)?;
    Ok(Some(StoredActivity {
        id: row.get(0)?,
        at_ms: row.get(1)?,
        kind,
        actor,
        trigger,
        client_name: row.get(5)?,
        tool: row.get(6)?,
        paths,
        path_count: u64::try_from(path_count).unwrap_or(0),
        text_reach,
        reason: row.get(10)?,
        model: row.get(11)?,
        conversation_id: row.get(12)?,
    }))
}

/// Drop rows older than `older_than_ms`, then all but the newest `keep_rows`. Returns how many went.
/// The table holds only this view's rows, so pruning it never touches another store's record.
pub fn prune_activity(conn: &Connection, older_than_ms: i64, keep_rows: u64) -> Result<u64, AgentStoreError> {
    let by_age = conn.execute("DELETE FROM agent_activity WHERE at_ms < ?1", params![older_than_ms])?;
    let keep = i64::try_from(keep_rows).unwrap_or(i64::MAX);
    let by_count = conn.execute(
        "DELETE FROM agent_activity WHERE id NOT IN
            (SELECT id FROM agent_activity ORDER BY at_ms DESC, id DESC LIMIT ?1)",
        params![keep],
    )?;
    Ok((by_age + by_count) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::main_db::{MIGRATIONS, run_migrations};

    fn migrated_conn() -> Connection {
        let conn = crate::sqlite_util::open_in_memory().expect("in-memory db");
        conn.execute_batch("PRAGMA foreign_keys = ON;").expect("pragma");
        run_migrations(&conn, MIGRATIONS).expect("migrate");
        conn
    }

    fn read_at(at_ms: i64, path: &str) -> NewActivity {
        NewActivity {
            at_ms,
            kind: ActivityKind::FileRead,
            actor: ActivityActor::AskCmdr,
            trigger: Some(ActivityTrigger::Wake),
            client_name: None,
            tool: Some("inspect_file".to_string()),
            paths: vec![path.to_string()],
            path_count: 1,
            text_reach: Some(TextReach::CloudProvider),
            reason: None,
            model: Some("test-model".to_string()),
            conversation_id: None,
        }
    }

    #[test]
    fn a_row_round_trips_with_its_tokens() {
        let conn = migrated_conn();
        let row = read_at(1_000, "/Users/test_user_1/notes.txt");
        let id = insert_activity(&conn, &row).expect("insert");
        let page = activity_before(&conn, None, &ActivityRowFilter::default(), 10).expect("page");
        assert_eq!(page.len(), 1);
        let got = &page[0];
        assert_eq!(got.id, id);
        assert_eq!(got.kind, ActivityKind::FileRead);
        assert_eq!(got.trigger, Some(ActivityTrigger::Wake));
        assert_eq!(got.text_reach, Some(TextReach::CloudProvider));
        assert_eq!(got.paths, vec!["/Users/test_user_1/notes.txt".to_string()]);
    }

    #[test]
    fn a_big_read_keeps_fifty_paths_and_the_real_count() {
        let conn = migrated_conn();
        let mut row = read_at(1_000, "x");
        row.paths = (0..200).map(|n| format!("/tmp/test/{n}.txt")).collect();
        row.path_count = 200;
        insert_activity(&conn, &row).expect("insert");
        let page = activity_before(&conn, None, &ActivityRowFilter::default(), 10).expect("page");
        assert_eq!(page[0].paths.len(), MAX_STORED_PATHS);
        assert_eq!(page[0].path_count, 200);
    }

    #[test]
    fn pages_walk_newest_first_with_ties_broken_by_id() {
        let conn = migrated_conn();
        for (at, name) in [(1, "a"), (2, "b"), (2, "c"), (3, "d")] {
            insert_activity(&conn, &read_at(at, name)).expect("insert");
        }
        let first = activity_before(&conn, None, &ActivityRowFilter::default(), 2).expect("first");
        let names: Vec<&str> = first.iter().map(|r| r.paths[0].as_str()).collect();
        assert_eq!(names, ["d", "c"]);
        let last = first.last().expect("a row");
        let second =
            activity_before(&conn, Some((last.at_ms, last.id)), &ActivityRowFilter::default(), 10).expect("second");
        let names: Vec<&str> = second.iter().map(|r| r.paths[0].as_str()).collect();
        assert_eq!(names, ["b", "a"]);
    }

    #[test]
    fn the_filter_narrows_by_kind_and_actor() {
        let conn = migrated_conn();
        insert_activity(&conn, &read_at(1, "a")).expect("insert");
        let mut write = read_at(2, "AGENTS.md");
        write.kind = ActivityKind::MemoryWrite;
        write.text_reach = None;
        insert_activity(&conn, &write).expect("insert");
        let mut outside = read_at(3, "b");
        outside.actor = ActivityActor::OutsideClient;
        outside.trigger = None;
        insert_activity(&conn, &outside).expect("insert");

        let only_writes = ActivityRowFilter {
            kinds: vec![ActivityKind::MemoryWrite],
            actors: vec![],
        };
        let page = activity_before(&conn, None, &only_writes, 10).expect("page");
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].kind, ActivityKind::MemoryWrite);

        let only_outside = ActivityRowFilter {
            kinds: vec![],
            actors: vec![ActivityActor::OutsideClient],
        };
        let page = activity_before(&conn, None, &only_outside, 10).expect("page");
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].actor, ActivityActor::OutsideClient);
    }

    #[test]
    fn a_row_with_a_token_this_build_does_not_know_is_skipped_not_fatal() {
        let conn = migrated_conn();
        insert_activity(&conn, &read_at(1, "a")).expect("insert");
        conn.execute(
            "INSERT INTO agent_activity (at_ms, kind, source) VALUES (2, 'from_the_future', 'ask_cmdr')",
            [],
        )
        .expect("raw insert");
        let page = activity_before(&conn, None, &ActivityRowFilter::default(), 10).expect("page");
        assert_eq!(page.len(), 1);
    }

    #[test]
    fn prune_drops_by_age_then_by_count() {
        let conn = migrated_conn();
        for at in 1..=10 {
            insert_activity(&conn, &read_at(at, "x")).expect("insert");
        }
        let gone = prune_activity(&conn, 4, 3).expect("prune");
        assert_eq!(gone, 7);
        let left = activity_before(&conn, None, &ActivityRowFilter::default(), 100).expect("page");
        let ats: Vec<i64> = left.iter().map(|r| r.at_ms).collect();
        assert_eq!(ats, [10, 9, 8]);
    }

    #[test]
    fn a_deleted_thread_leaves_its_rows_behind() {
        let conn = migrated_conn();
        let thread = super::super::create_conversation(&conn, "t", 1, None).expect("thread");
        let mut row = read_at(1, "a");
        row.conversation_id = Some(thread);
        insert_activity(&conn, &row).expect("insert");
        super::super::delete_conversation(&conn, thread).expect("delete");
        let page = activity_before(&conn, None, &ActivityRowFilter::default(), 10).expect("page");
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].conversation_id, None);
    }
}
