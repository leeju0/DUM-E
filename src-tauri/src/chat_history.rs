use crate::model::final_reply;
use crate::{turn_summary::{SummaryState, TurnSummary}, user_profile};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use std::{cmp::Reverse, collections::BinaryHeap, fs, path::Path, time::Duration};
use tauri::{async_runtime, AppHandle, Emitter, Manager};

pub(crate) const CHAT_HISTORY_UNAVAILABLE: &str = "CHAT_HISTORY_UNAVAILABLE";
pub(crate) const HD_CHUNK_BYTES: usize = 376;
const MAX_MEMORY_RESULTS: usize = 5;
const MAX_MEMORY_DISTANCE: u32 = 580;

#[derive(Debug, PartialEq, Serialize)]
pub struct ChatSummary {
    id: String,
    title: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub(crate) role: &'static str,
    pub(crate) content: String,
    pub(crate) occurred_at: Option<String>,
}

#[derive(Default)]
pub(crate) struct ChatContext {
    pub messages: Vec<ChatMessage>,
    pub turn_ids: Vec<i64>,
    pub current_time: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RetrievedMemory {
    occurred_at: String,
    user: String,
    assistant: String,
}

pub(crate) struct UnindexedMemory {
    pub id: i64,
    pub summary: TurnSummary,
}

pub(crate) struct PendingTurn {
    pub id: i64,
    pub chat_id: String,
    pub user_input: String,
    pub assistant_output: String,
    pub has_original: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedTurn {
    id: i64,
    chat_id: String,
    created_at: String,
    summary: Option<TurnSummary>,
    legacy: bool,
    failed: bool,
    can_delete: bool,
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(4))?;
    connection.execute_batch(
        "PRAGMA foreign_keys = ON;
         CREATE TABLE IF NOT EXISTS sessions (
             id TEXT PRIMARY KEY,
             title TEXT NOT NULL,
             created_at DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
             updated_at DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         );
         CREATE TABLE IF NOT EXISTS interactions (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
             user_input TEXT NOT NULL,
             assistant_output TEXT NOT NULL,
             created_at DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         );
         CREATE INDEX IF NOT EXISTS interactions_by_session ON interactions(session_id, id);
         CREATE TABLE IF NOT EXISTS saved_turn_summaries (
             interaction_id INTEGER PRIMARY KEY,
             chat_id TEXT NOT NULL,
             chat_title TEXT NOT NULL,
             turn_created_at DATETIME NOT NULL,
             user_summary TEXT NOT NULL,
             assistant_summary TEXT NOT NULL,
             summary_format INTEGER NOT NULL DEFAULT 0,
             hd_bin BLOB,
             hd_bin_model TEXT,
             created_at DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         );
         CREATE INDEX IF NOT EXISTS summaries_by_chat ON saved_turn_summaries(chat_id, interaction_id);
         CREATE TABLE IF NOT EXISTS excluded_turn_summaries (
             interaction_id INTEGER PRIMARY KEY REFERENCES interactions(id) ON DELETE CASCADE
         );",
    )?;
    user_profile::prepare(&connection)?;
    if !has_summary_column(&connection, "summary_format")?
        || !has_summary_column(&connection, "hd_bin")?
        || !has_summary_column(&connection, "hd_bin_model")?
        || has_legacy_summaries(&connection)?
    {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (column, declaration) in [
            ("summary_format", "INTEGER NOT NULL DEFAULT 0"),
            ("hd_bin", "BLOB"),
            ("hd_bin_model", "TEXT"),
        ] {
            if !has_summary_column(&transaction, column)? {
                transaction.execute_batch(&format!(
                    "ALTER TABLE saved_turn_summaries ADD COLUMN {column} {declaration};",
                ))?;
            }
        }
        if has_legacy_summaries(&transaction)? {
            transaction.execute_batch(
                "INSERT INTO saved_turn_summaries
                    (interaction_id, chat_id, chat_title, turn_created_at, user_summary, assistant_summary, created_at)
                 SELECT i.id, i.session_id, c.title, i.created_at, s.user_summary, s.assistant_summary, s.created_at
                 FROM turn_summaries s JOIN interactions i ON i.id = s.interaction_id
                 JOIN sessions c ON c.id = i.session_id
                 WHERE NOT EXISTS (SELECT 1 FROM excluded_turn_summaries x WHERE x.interaction_id = i.id)
                 ON CONFLICT(interaction_id) DO NOTHING;
                 DROP TABLE turn_summaries;",
            )?;
        }
        transaction.commit()?;
    }
    Ok(connection)
}

fn has_summary_column(connection: &Connection, column: &str) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('saved_turn_summaries') WHERE name = ?1)",
        [column], |row| row.get(0),
    )
}

fn has_legacy_summaries(connection: &Connection) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'turn_summaries')",
        [], |row| row.get(0),
    )
}

pub(crate) fn next_pending_turn(connection: &mut Connection) -> rusqlite::Result<Option<PendingTurn>> {
    connection.query_row(
        "SELECT i.id, i.session_id, i.user_input, i.assistant_output, 1 FROM interactions i
         LEFT JOIN saved_turn_summaries s ON s.interaction_id = i.id
         WHERE COALESCE(s.summary_format, 0) IN (0, 1)
         AND NOT EXISTS (SELECT 1 FROM excluded_turn_summaries x WHERE x.interaction_id = i.id)
         UNION ALL
         SELECT s.interaction_id, s.chat_id, s.user_summary, s.assistant_summary, 0 FROM saved_turn_summaries s
         WHERE s.summary_format = 0 AND NOT EXISTS (SELECT 1 FROM interactions i WHERE i.id = s.interaction_id)
         ORDER BY 1 LIMIT 1",
        [],
        |row| {
            let assistant: String = row.get(3)?;
            Ok(PendingTurn {
                id: row.get(0)?,
                chat_id: row.get(1)?,
                user_input: row.get(2)?,
                assistant_output: final_reply(&assistant).to_owned(),
                has_original: row.get(4)?,
            })
        },
    ).optional()
}

pub(crate) fn requeue_failed_summaries(connection: &mut Connection) -> rusqlite::Result<()> {
    connection.execute(
        "UPDATE saved_turn_summaries SET summary_format = CASE summary_format WHEN -2 THEN 1 ELSE 0 END
         WHERE summary_format IN (-2, -1)",
        [],
    )?;
    Ok(())
}

pub(crate) fn save_turn_summary(
    connection: &mut Connection,
    id: i64,
    summary: Option<&TurnSummary>,
) -> rusqlite::Result<bool> {
    let (user, assistant, format) = match summary {
        Some(summary) => (Some(summary.user.as_str()), Some(summary.assistant.as_str()), 2),
        None => (None, None, -1),
    };
    let transaction = connection.transaction()?;
    let migrated = transaction.execute(
        "UPDATE saved_turn_summaries SET user_summary = COALESCE(?2, user_summary),
         assistant_summary = COALESCE(?3, assistant_summary),
         hd_bin = CASE WHEN ?4 = 2 THEN NULL ELSE hd_bin END,
         hd_bin_model = CASE WHEN ?4 = 2 THEN NULL ELSE hd_bin_model END,
         summary_format = CASE WHEN ?4 = -1 AND summary_format = 1 THEN -2 ELSE ?4 END
         WHERE interaction_id = ?1 AND summary_format IN (0, 1)",
        params![id, user, assistant, format],
    )?;
    let saved = migrated != 0 || transaction.execute(
        "INSERT INTO saved_turn_summaries
            (interaction_id, chat_id, chat_title, turn_created_at, user_summary, assistant_summary, summary_format)
         SELECT i.id, i.session_id, c.title, i.created_at, COALESCE(?2, ''), COALESCE(?3, ''), ?4
         FROM interactions i JOIN sessions c ON c.id = i.session_id WHERE i.id = ?1
         AND NOT EXISTS (SELECT 1 FROM excluded_turn_summaries x WHERE x.interaction_id = i.id)
         ON CONFLICT(interaction_id) DO NOTHING",
        params![id, user, assistant, format],
    )? != 0;
    transaction.commit()?;
    Ok(saved)
}

pub(crate) fn next_memory_to_index(connection: &Connection, key: &str) -> rusqlite::Result<Option<UnindexedMemory>> {
    connection.query_row(
        "SELECT interaction_id, user_summary, assistant_summary FROM saved_turn_summaries
         WHERE summary_format IN (-2, 1, 2) AND (hd_bin IS NULL OR hd_bin_model IS NOT ?1)
         ORDER BY interaction_id DESC LIMIT 1",
        [key],
        |row| Ok(UnindexedMemory {
            id: row.get(0)?,
            summary: TurnSummary { user: row.get(1)?, assistant: row.get(2)? },
        }),
    ).optional()
}

pub(crate) fn save_memory_vector(
    connection: &Connection, memory: &UnindexedMemory, key: &str, codes: &[u8],
) -> rusqlite::Result<bool> {
    if codes.is_empty() || codes.len() % HD_CHUNK_BYTES != 0 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(connection.execute(
        "UPDATE saved_turn_summaries SET hd_bin = ?4, hd_bin_model = ?5
         WHERE interaction_id = ?1 AND user_summary = ?2 AND assistant_summary = ?3
         AND summary_format IN (-2, 1, 2)",
        params![memory.id, memory.summary.user, memory.summary.assistant, codes, key],
    )? != 0)
}

pub(crate) fn relevant_memories(
    connection: &Connection, key: &str, query: &[u8], exclude_ids: &[i64],
) -> rusqlite::Result<Vec<RetrievedMemory>> {
    if query.is_empty() || query.len() % HD_CHUNK_BYTES != 0 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let mut statement = connection.prepare(
        "SELECT interaction_id, hd_bin FROM saved_turn_summaries
         WHERE hd_bin_model = ?1 AND hd_bin IS NOT NULL AND summary_format IN (-2, 1, 2)",
    )?;
    let mut rows = statement.query([key])?;
    let mut best = BinaryHeap::with_capacity(MAX_MEMORY_RESULTS + 1);
    while let Some(row) = rows.next()? {
        let id = row.get::<_, i64>(0)?;
        if exclude_ids.contains(&id) {
            continue;
        }
        let codes = row.get_ref(1)?.as_blob()?;
        let chunks = codes.chunks_exact(HD_CHUNK_BYTES);
        if !chunks.remainder().is_empty() {
            continue;
        }
        let distance = chunks.flat_map(|chunk| {
            query.chunks_exact(HD_CHUNK_BYTES).map(move |other| {
                chunk.chunks_exact(8).zip(other.chunks_exact(8)).map(|(a, b)| {
                    (u64::from_ne_bytes(a.try_into().unwrap()) ^ u64::from_ne_bytes(b.try_into().unwrap())).count_ones()
                }).sum::<u32>()
            })
        }).min();
        if let Some(distance) = distance.filter(|distance| *distance <= MAX_MEMORY_DISTANCE) {
            best.push((distance, Reverse(id)));
            if best.len() > MAX_MEMORY_RESULTS {
                best.pop();
            }
        }
    }
    let mut summaries = Vec::with_capacity(best.len());
    let mut select = connection.prepare(
        "SELECT turn_created_at, user_summary, assistant_summary FROM saved_turn_summaries
         WHERE interaction_id = ?1 AND hd_bin_model = ?2",
    )?;
    for (_, Reverse(id)) in best.into_sorted_vec() {
        if let Some(summary) = select.query_row(params![id, key], |row| {
            Ok(RetrievedMemory {
                occurred_at: row.get(0)?,
                user: row.get(1)?,
                assistant: row.get(2)?,
            })
        }).optional()? {
            summaries.push(summary);
        }
    }
    Ok(summaries)
}

fn remove_turn_summary(connection: &mut Connection, chat_id: &str, id: i64) -> rusqlite::Result<()> {
    let transaction = connection.transaction()?;
    let deleted = transaction.execute(
        "DELETE FROM saved_turn_summaries WHERE chat_id = ?1 AND interaction_id = ?2",
        params![chat_id, id],
    )?;
    if deleted != 0 {
        // Remember the removal only as long as the original turn exists.
        transaction.execute(
            "INSERT OR IGNORE INTO excluded_turn_summaries (interaction_id)
             SELECT id FROM interactions WHERE id = ?1",
            [id],
        )?;
    }
    transaction.commit()
}

fn saved_chats(connection: &Connection) -> rusqlite::Result<Vec<ChatSummary>> {
    let mut statement = connection.prepare(
        "WITH records(chat_id, title, turn_id) AS (
             SELECT s.chat_id, COALESCE(c.title, s.chat_title), s.interaction_id
             FROM saved_turn_summaries s LEFT JOIN sessions c ON c.id = s.chat_id
             UNION ALL
             SELECT i.session_id, c.title, i.id FROM interactions i JOIN sessions c ON c.id = i.session_id
             WHERE NOT EXISTS (SELECT 1 FROM excluded_turn_summaries x WHERE x.interaction_id = i.id)
         )
         SELECT chat_id, MAX(title) FROM records GROUP BY chat_id ORDER BY MAX(turn_id) DESC",
    )?;
    let rows = statement.query_map([], |row| Ok(ChatSummary { id: row.get(0)?, title: row.get(1)? }))?;
    rows.collect()
}

fn saved_turns(connection: &Connection, chat_id: &str) -> rusqlite::Result<Vec<SavedTurn>> {
    let mut statement = connection.prepare(
        "SELECT interaction_id, chat_id, turn_created_at, user_summary, assistant_summary, summary_format
         FROM saved_turn_summaries WHERE chat_id = ?1
         UNION ALL
         SELECT i.id, i.session_id, i.created_at, NULL, NULL, NULL FROM interactions i WHERE i.session_id = ?1
         AND NOT EXISTS (SELECT 1 FROM saved_turn_summaries s WHERE s.interaction_id = i.id)
         AND NOT EXISTS (SELECT 1 FROM excluded_turn_summaries x WHERE x.interaction_id = i.id)
         ORDER BY 1",
    )?;
    let rows = statement.query_map([chat_id], |row| {
        let format: Option<i64> = row.get(5)?;
        let legacy = matches!(format, Some(1 | -2));
        let summary = if format == Some(2) || legacy {
            Some(TurnSummary { user: row.get(3)?, assistant: row.get(4)? })
        } else {
            None
        };
        Ok(SavedTurn {
            id: row.get(0)?,
            chat_id: row.get(1)?,
            created_at: row.get(2)?,
            summary,
            legacy,
            failed: format == Some(-1),
            can_delete: format.is_some(),
        })
    })?;
    rows.collect()
}

fn saved_memories(connection: &Connection) -> rusqlite::Result<Vec<SavedTurn>> {
    let mut statement = connection.prepare(
        "SELECT interaction_id, chat_id, turn_created_at, user_summary, assistant_summary, summary_format
         FROM saved_turn_summaries
         ORDER BY turn_created_at DESC, interaction_id DESC",
    )?;
    let rows = statement.query_map([], |row| {
        let format: i64 = row.get(5)?;
        let legacy = matches!(format, 1 | -2);
        let summary = if format == 2 || legacy {
            Some(TurnSummary { user: row.get(3)?, assistant: row.get(4)? })
        } else {
            None
        };
        Ok(SavedTurn {
            id: row.get(0)?,
            chat_id: row.get(1)?,
            created_at: row.get(2)?,
            summary,
            legacy,
            failed: format == -1,
            can_delete: true,
        })
    })?;
    rows.collect()
}

fn list(connection: &Connection) -> rusqlite::Result<Vec<ChatSummary>> {
    let mut statement = connection.prepare(
        "SELECT id, title FROM sessions
         ORDER BY (SELECT id FROM interactions WHERE session_id = sessions.id ORDER BY id DESC LIMIT 1) DESC",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(ChatSummary { id: row.get(0)?, title: row.get(1)? })
    })?;
    rows.collect()
}

fn messages(connection: &Connection, id: &str) -> rusqlite::Result<Vec<ChatMessage>> {
    connection.query_row("SELECT 1 FROM sessions WHERE id = ?1", [id], |_| Ok(()))?;
    let mut statement = connection.prepare(
        "SELECT user_input, assistant_output FROM interactions WHERE session_id = ?1 ORDER BY id",
    )?;
    let pairs = statement.query_map([id], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?;
    let mut messages = Vec::new();
    for pair in pairs {
        let (user, assistant) = pair?;
        messages.push(ChatMessage {
            role: "user",
            content: user,
            occurred_at: None,
        });
        messages.push(ChatMessage {
            role: "assistant",
            content: final_reply(&assistant).to_owned(),
            occurred_at: None,
        });
    }
    Ok(messages)
}

pub(crate) fn recent_context(
    connection: &Connection,
    chat_id: Option<&str>,
) -> rusqlite::Result<ChatContext> {
    let mut context = ChatContext::default();
    let Some(chat_id) = chat_id else { return Ok(context); };
    let mut statement = connection.prepare(
        "SELECT id, user_input, assistant_output, created_at
         FROM interactions WHERE session_id = ?1 ORDER BY id DESC",
    )?;
    let mut rows = statement.query([chat_id])?;
    while context.turn_ids.len() < 2 {
        let Some(row) = rows.next()? else { break; };
        let user: String = row.get(1)?;
        let output: String = row.get(2)?;
        let occurred_at: String = row.get(3)?;
        let reply = final_reply(&output);
        if user.trim().is_empty() || reply.trim().is_empty() {
            continue;
        }
        context.turn_ids.push(row.get(0)?);
        context.messages.push(ChatMessage {
            role: "assistant",
            content: reply.to_owned(),
            occurred_at: Some(occurred_at.clone()),
        });
        context.messages.push(ChatMessage {
            role: "user",
            content: user,
            occurred_at: Some(occurred_at),
        });
    }
    context.messages.reverse();
    Ok(context)
}

pub(crate) fn current_time(connection: &Connection) -> rusqlite::Result<String> {
    connection.query_row(
        "SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        [],
        |row| row.get(0),
    )
}

fn normalized_title(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect()
}

fn append_turn(
    connection: &mut Connection,
    id: Option<&str>,
    user: &str,
    assistant: &str,
) -> rusqlite::Result<ChatSummary> {
    let first_title = normalized_title(user);
    if first_title.is_empty() || assistant.trim().is_empty() {
        return Err(rusqlite::Error::InvalidQuery);
    }

    let transaction = connection.transaction()?;
    let chat = match id {
        Some(id) => {
            let title = transaction.query_row("SELECT title FROM sessions WHERE id = ?1", [id], |row| row.get(0))?;
            ChatSummary { id: id.to_owned(), title }
        }
        None => {
            let id: String = transaction.query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))?;
            transaction.execute("INSERT INTO sessions (id, title) VALUES (?1, ?2)", params![id, first_title])?;
            ChatSummary { id, title: first_title }
        }
    };
    transaction.execute(
        "INSERT INTO interactions (session_id, user_input, assistant_output) VALUES (?1, ?2, ?3)",
        params![chat.id, user, assistant],
    )?;
    transaction.execute(
        "UPDATE sessions SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
        [&chat.id],
    )?;
    transaction.commit()?;
    Ok(chat)
}

fn rename(connection: &Connection, id: &str, title: &str) -> rusqlite::Result<String> {
    let title = normalized_title(title);
    if title.is_empty() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    if connection.execute("UPDATE sessions SET title = ?1 WHERE id = ?2", params![title, id])? == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(title)
}

fn delete(connection: &mut Connection, id: &str) -> rusqlite::Result<()> {
    let transaction = connection.transaction()?;
    transaction.execute(
        "DELETE FROM saved_turn_summaries WHERE chat_id = ?1 AND user_summary = '' AND assistant_summary = ''",
        [id],
    )?;
    transaction.execute(
        "UPDATE saved_turn_summaries SET chat_title = (SELECT title FROM sessions WHERE id = ?1)
         WHERE chat_id = ?1 AND EXISTS (SELECT 1 FROM sessions WHERE id = ?1)",
        [id],
    )?;
    transaction.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
    transaction.commit()
}

fn history_error(error: impl std::fmt::Display) -> String {
    eprintln!("Chat history unavailable: {error}");
    CHAT_HISTORY_UNAVAILABLE.to_owned()
}

pub(crate) async fn with_history<T: Send + 'static>(
    app: AppHandle,
    task: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, String> {
    async_runtime::spawn_blocking(move || {
        let directory = app.path().app_data_dir().map_err(history_error)?;
        fs::create_dir_all(&directory).map_err(history_error)?;
        let mut connection = open(&directory.join("chats.sqlite3")).map_err(history_error)?;
        task(&mut connection).map_err(history_error)
    })
    .await
    .map_err(history_error)?
}

#[tauri::command]
pub async fn list_chats(app: AppHandle) -> Result<Vec<ChatSummary>, String> {
    with_history(app, |connection| list(connection)).await
}

#[tauri::command]
pub async fn list_saved_chats(app: AppHandle) -> Result<Vec<ChatSummary>, String> {
    with_history(app, |connection| saved_chats(connection)).await
}

#[tauri::command]
pub async fn get_chat_messages(app: AppHandle, chat_id: String) -> Result<Vec<ChatMessage>, String> {
    with_history(app, move |connection| messages(connection, &chat_id)).await
}

#[tauri::command]
pub async fn save_chat_turn(
    app: AppHandle,
    chat_id: Option<String>,
    user_input: String,
    assistant_output: String,
) -> Result<ChatSummary, String> {
    let chat = with_history(app.clone(), move |connection| {
        append_turn(connection, chat_id.as_deref(), &user_input, &assistant_output)
    }).await?;
    notify_summaries_changed(&app, &chat.id);
    app.state::<SummaryState>().schedule();
    Ok(chat)
}

#[tauri::command]
pub async fn list_turn_summaries(app: AppHandle, chat_id: String) -> Result<Vec<SavedTurn>, String> {
    with_history(app, move |connection| saved_turns(connection, &chat_id)).await
}

#[tauri::command]
pub async fn list_saved_memories(app: AppHandle) -> Result<Vec<SavedTurn>, String> {
    with_history(app, |connection| saved_memories(connection)).await
}

pub(crate) fn notify_summaries_changed(app: &AppHandle, chat_id: &str) {
    let _ = app.emit("turn-summaries-changed", chat_id);
}

#[tauri::command]
pub async fn delete_turn_summary(app: AppHandle, chat_id: String, turn_id: i64) -> Result<(), String> {
    let id = chat_id.clone();
    with_history(app.clone(), move |connection| remove_turn_summary(connection, &id, turn_id)).await?;
    notify_summaries_changed(&app, &chat_id);
    Ok(())
}

#[tauri::command]
pub async fn rename_chat(app: AppHandle, chat_id: String, title: String) -> Result<String, String> {
    let id = chat_id.clone();
    let title = with_history(app.clone(), move |connection| rename(connection, &id, &title)).await?;
    notify_summaries_changed(&app, &chat_id);
    Ok(title)
}

#[tauri::command]
pub async fn delete_chat(app: AppHandle, chat_id: String) -> Result<(), String> {
    let id = chat_id.clone();
    with_history(app.clone(), move |connection| delete(connection, &id)).await?;
    notify_summaries_changed(&app, &chat_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_memory_from_other_chats_and_excludes_recent_or_deleted_summaries() {
        let mut db = open(Path::new(":memory:")).unwrap();
        let note = TurnSummary { user: "초록색을 좋아한다고 말함.".into(), assistant: String::new() };
        let archived = append_turn(&mut db, None, "초록색이 좋아", "기억할게요").unwrap();
        let old = next_pending_turn(&mut db).unwrap().unwrap().id;
        save_turn_summary(&mut db, old, Some(&note)).unwrap();
        let indexed = next_memory_to_index(&db, "encoder-a").unwrap().unwrap();
        assert_eq!(indexed.id, old);
        let mut multiple_chunks = vec![255; 376];
        multiple_chunks.extend([0; 376]);
        assert!(save_memory_vector(&db, &indexed, "encoder-a", &multiple_chunks).unwrap());
        let active = append_turn(&mut db, None, "첫째", "답변").unwrap();
        append_turn(&mut db, Some(&active.id), "둘째", "답변").unwrap();
        append_turn(&mut db, Some(&active.id), "셋째", "답변").unwrap();
        let recent = recent_context(&db, Some(&active.id)).unwrap();
        assert_eq!(recent.messages.iter().map(|message| message.content.as_str()).collect::<Vec<_>>(),
            ["둘째", "답변", "셋째", "답변"]);
        assert!(recent.messages.iter().all(|message| message.occurred_at.as_deref().is_some_and(|time| time.ends_with('Z'))));
        assert!(current_time(&db).unwrap().ends_with('Z'));
        let recent_id = recent.turn_ids[0];
        save_turn_summary(&mut db, recent_id, Some(&note)).unwrap();
        let current = next_memory_to_index(&db, "encoder-a").unwrap().unwrap();
        assert!(save_memory_vector(&db, &current, "encoder-a", &[0; 376]).unwrap());
        delete(&mut db, &archived.id).unwrap();

        let matched = relevant_memories(&db, "encoder-a", &[0; 376], &recent.turn_ids).unwrap();
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].user, note.user);
        assert!(matched[0].occurred_at.ends_with('Z'));
        assert!(relevant_memories(&db, "encoder-b", &[0; 376], &[]).unwrap().is_empty());
        assert!(relevant_memories(&db, "encoder-a", &[255; 376], &[old]).unwrap().is_empty());
        remove_turn_summary(&mut db, &archived.id, old).unwrap();
        assert!(!save_memory_vector(&db, &indexed, "encoder-a", &[0; 376]).unwrap());
        assert!(relevant_memories(&db, "encoder-a", &[0; 376], &recent.turn_ids).unwrap().is_empty());
    }

    #[test]
    fn backfills_preexisting_summary_rows_and_caps_memory_results() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("chats.sqlite3");
        let mut db = open(&path).unwrap();
        db.execute_batch(
            "ALTER TABLE saved_turn_summaries DROP COLUMN hd_bin;
             ALTER TABLE saved_turn_summaries DROP COLUMN hd_bin_model;",
        ).unwrap();
        db.execute(
            "INSERT INTO saved_turn_summaries
             (interaction_id, chat_id, chat_title, turn_created_at, user_summary, assistant_summary, summary_format)
             VALUES (1, 'old', 'Old chat', '2026-12-01', 'Old note', '', 2)",
            [],
        ).unwrap();
        drop(db);
        db = open(&path).unwrap();
        let existing = next_memory_to_index(&db, "encoder-a").unwrap().unwrap();
        assert_eq!(existing.summary.user, "Old note");
        assert!(save_memory_vector(&db, &existing, "encoder-a", &[1; 376]).unwrap());
        for id in 2..=7 {
            db.execute(
                "INSERT INTO saved_turn_summaries
                 (interaction_id, chat_id, chat_title, turn_created_at, user_summary, assistant_summary,
                  summary_format, hd_bin, hd_bin_model)
                 VALUES (?1, 'old', 'Old chat', '2026-12-01', ?2, '', 2, ?3, 'encoder-a')",
                params![id, id.to_string(), &[0_u8; 376]],
            ).unwrap();
        }
        let memories = relevant_memories(&db, "encoder-a", &[0; 376], &[]).unwrap();
        assert_eq!(memories.iter().map(|note| note.user.as_str()).collect::<Vec<_>>(), ["7", "6", "5", "4", "3"]);
        assert!(next_memory_to_index(&db, "encoder-a").unwrap().is_none());
        assert!(next_memory_to_index(&db, "encoder-b").unwrap().is_some());
    }

    #[test]
    fn turn_summary_survives_deleting_its_chat() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("chats.sqlite3");
        let mut connection = open(&path).unwrap();
        let chat = append_turn(&mut connection, None, "2개 설치", "경로는 /tmp/models").unwrap();
        let turn = next_pending_turn(&mut connection).unwrap().unwrap();
        assert_eq!(turn.chat_id, chat.id);
        assert_eq!(turn.assistant_output, "경로는 /tmp/models");
        assert!(saved_turns(&connection, &chat.id).unwrap()[0].summary.is_none());
        let summary = TurnSummary { user: "\"2개 설치\"라고 요청함.".into(), assistant: "/tmp/models".into() };
        assert!(save_turn_summary(&mut connection, turn.id, Some(&summary)).unwrap());
        assert!(!save_turn_summary(&mut connection, turn.id, Some(&summary)).unwrap());
        rename(&connection, &chat.id, "바꾼 제목").unwrap();
        delete(&mut connection, &chat.id).unwrap();
        drop(connection);

        let mut connection = open(&path).unwrap();
        let archived = saved_turns(&connection, &chat.id).unwrap();
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].summary.as_ref().unwrap().user, summary.user);
        assert_eq!(archived[0].summary.as_ref().unwrap().assistant, "/tmp/models");
        assert!(archived[0].created_at.ends_with('Z'));
        assert!(list(&connection).unwrap().is_empty());
        assert_eq!(saved_chats(&connection).unwrap(), vec![ChatSummary { id: chat.id.clone(), title: "바꾼 제목".into() }]);
        assert!(next_pending_turn(&mut connection).unwrap().is_none());
        assert!(!save_turn_summary(&mut connection, turn.id, Some(&summary)).unwrap());
        remove_turn_summary(&mut connection, &chat.id, turn.id).unwrap();
        assert!(saved_chats(&connection).unwrap().is_empty());
    }

    #[test]
    fn removing_one_summary_preserves_other_turns_and_prevents_regeneration() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("chats.sqlite3");
        let mut connection = open(&path).unwrap();
        let chat = append_turn(&mut connection, None, "첫 질문", "첫 답변").unwrap();
        let first = next_pending_turn(&mut connection).unwrap().unwrap();
        let summary = TurnSummary { user: "질문".into(), assistant: "답변".into() };
        assert!(save_turn_summary(&mut connection, first.id, Some(&summary)).unwrap());
        append_turn(&mut connection, Some(&chat.id), "둘째 질문", "둘째 답변").unwrap();
        let second = next_pending_turn(&mut connection).unwrap().unwrap();
        assert!(save_turn_summary(&mut connection, second.id, Some(&summary)).unwrap());

        remove_turn_summary(&mut connection, "wrong-chat", first.id).unwrap();
        assert_eq!(saved_turns(&connection, &chat.id).unwrap().len(), 2);
        remove_turn_summary(&mut connection, &chat.id, first.id).unwrap();
        assert_eq!(messages(&connection, &chat.id).unwrap().len(), 4);
        let saved = saved_turns(&connection, &chat.id).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, second.id);
        drop(connection);

        let mut connection = open(&path).unwrap();
        assert!(next_pending_turn(&mut connection).unwrap().is_none());
        assert!(!save_turn_summary(&mut connection, first.id, Some(&summary)).unwrap());
    }

    #[test]
    fn migrates_existing_summaries_with_the_original_turn_time() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("chats.sqlite3");
        let mut connection = open(&path).unwrap();
        let chat = append_turn(&mut connection, None, "원래 질문", "원래 답변").unwrap();
        connection.execute_batch(
            "CREATE TABLE turn_summaries (
                 interaction_id INTEGER PRIMARY KEY REFERENCES interactions(id) ON DELETE CASCADE,
                 user_summary TEXT NOT NULL, assistant_summary TEXT NOT NULL, created_at DATETIME NOT NULL
             );
             UPDATE interactions SET created_at = '2026-11-30T01:00:00Z';
             INSERT INTO turn_summaries SELECT id, '질문 요약', '답변 요약', '2026-11-30T01:01:00Z' FROM interactions;",
        ).unwrap();
        drop(connection);

        let mut connection = open(&path).unwrap();
        delete(&mut connection, &chat.id).unwrap();
        let saved = saved_turns(&connection, &chat.id).unwrap();
        assert_eq!(saved[0].created_at, "2026-11-30T01:00:00Z");
        assert!(saved[0].summary.is_none());
        let pending = next_pending_turn(&mut connection).unwrap().unwrap();
        assert_eq!(pending.user_input, "질문 요약");
        assert_eq!(pending.assistant_output, "답변 요약");
        assert!(!pending.has_original);
        let report = TurnSummary { user: "질문했다고 기록함.".into(), assistant: "응답했다고 기록함.".into() };
        assert!(save_turn_summary(&mut connection, pending.id, Some(&report)).unwrap());
        assert_eq!(saved_turns(&connection, &chat.id).unwrap()[0].summary.as_ref().unwrap().user, report.user);
        assert!(!has_legacy_summaries(&connection).unwrap());
    }

    #[test]
    fn updates_old_notes_from_available_originals_and_does_not_display_failed_sources() {
        let mut connection = open(Path::new(":memory:")).unwrap();
        let chat = append_turn(&mut connection, None, "사용자 원문", "응답 원문").unwrap();
        let turn = next_pending_turn(&mut connection).unwrap().unwrap();
        let old = TurnSummary { user: "예전 메모".into(), assistant: "응답 메모".into() };
        save_turn_summary(&mut connection, turn.id, Some(&old)).unwrap();
        connection.execute("UPDATE saved_turn_summaries SET summary_format = 1", []).unwrap();

        let pending = next_pending_turn(&mut connection).unwrap().unwrap();
        assert_eq!(pending.user_input, "사용자 원문");
        assert_eq!(pending.assistant_output, "응답 원문");
        assert!(pending.has_original);
        assert!(save_turn_summary(&mut connection, turn.id, None).unwrap());
        let saved = saved_turns(&connection, &chat.id).unwrap();
        assert!(saved[0].legacy && saved[0].can_delete);
        assert_eq!(saved[0].summary.as_ref().unwrap().user, old.user);
        assert!(next_pending_turn(&mut connection).unwrap().is_none());
        requeue_failed_summaries(&mut connection).unwrap();
        assert_eq!(next_pending_turn(&mut connection).unwrap().unwrap().id, turn.id);
        remove_turn_summary(&mut connection, &chat.id, turn.id).unwrap();
        requeue_failed_summaries(&mut connection).unwrap();
        assert!(next_pending_turn(&mut connection).unwrap().is_none());
    }

    #[test]
    fn reopening_chat_shows_only_the_final_answer() {
        let mut connection = open(Path::new(":memory:")).unwrap();
        let chat = append_turn(
            &mut connection,
            None,
            "안녕",
            "<think>Internal draft\nMore reasoning</think>\n\n안녕하세요, DUM-E입니다.",
        ).unwrap();

        let messages = messages(&connection, &chat.id).unwrap();
        assert_eq!(messages[0].content, "안녕");
        assert_eq!(messages[1].content, "안녕하세요, DUM-E입니다.");
    }

    #[test]
    fn keeps_first_message_as_title_and_orders_by_latest_turn_after_reopen() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("chats.sqlite3");
        let mut connection = open(&path).unwrap();
        let first = append_turn(&mut connection, None, "  첫 질문\n두 번째 줄  ", "첫 응답").unwrap();
        let second = append_turn(&mut connection, None, "다른 대화", "다른 응답").unwrap();
        assert_eq!(list(&connection).unwrap()[0].id, second.id);
        append_turn(&mut connection, Some(&first.id), "추가 질문", "추가 응답").unwrap();
        drop(connection);

        let connection = open(&path).unwrap();
        assert_eq!(list(&connection).unwrap()[0], first);
        assert_eq!(first.title, "첫 질문 두 번째 줄");
        let messages = messages(&connection, &first.id).unwrap();
        assert_eq!(messages[0].content, "  첫 질문\n두 번째 줄  ");
        assert_eq!(messages[3].content, "추가 응답");
    }

    #[test]
    fn renaming_preserves_activity_order_and_deleting_cascades() {
        let mut connection = open(Path::new(":memory:")).unwrap();
        let older = append_turn(&mut connection, None, "이전 대화", "응답").unwrap();
        let newest = append_turn(&mut connection, None, "새 대화", "응답").unwrap();
        rename(&connection, &older.id, "바꾼 제목").unwrap();
        assert_eq!(list(&connection).unwrap()[0].id, newest.id);
        assert_eq!(list(&connection).unwrap()[1].title, "바꾼 제목");

        delete(&mut connection, &older.id).unwrap();
        assert_eq!(list(&connection).unwrap(), vec![newest]);
        let remaining: i64 = connection.query_row(
            "SELECT COUNT(*) FROM interactions WHERE session_id = ?1",
            [&older.id],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(remaining, 0);
    }
}
