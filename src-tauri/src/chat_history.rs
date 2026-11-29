use crate::model::final_reply;
use rusqlite::{params, Connection};
use serde::Serialize;
use std::{fs, path::Path, time::Duration};
use tauri::{async_runtime, AppHandle, Manager};

const CHAT_HISTORY_UNAVAILABLE: &str = "CHAT_HISTORY_UNAVAILABLE";

#[derive(Debug, PartialEq, Serialize)]
pub struct ChatSummary {
    id: String,
    title: String,
}

#[derive(Serialize)]
pub struct ChatMessage {
    role: &'static str,
    content: String,
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open(path)?;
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
         CREATE INDEX IF NOT EXISTS interactions_by_session ON interactions(session_id, id);",
    )?;
    Ok(connection)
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
        messages.push(ChatMessage { role: "user", content: user });
        messages.push(ChatMessage { role: "assistant", content: final_reply(&assistant).to_owned() });
    }
    Ok(messages)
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

fn delete(connection: &Connection, id: &str) -> rusqlite::Result<()> {
    connection.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
    Ok(())
}

fn history_error(error: impl std::fmt::Display) -> String {
    eprintln!("Chat history unavailable: {error}");
    CHAT_HISTORY_UNAVAILABLE.to_owned()
}

async fn with_history<T: Send + 'static>(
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
    with_history(app, move |connection| {
        append_turn(connection, chat_id.as_deref(), &user_input, &assistant_output)
    }).await
}

#[tauri::command]
pub async fn rename_chat(app: AppHandle, chat_id: String, title: String) -> Result<String, String> {
    with_history(app, move |connection| rename(connection, &chat_id, &title)).await
}

#[tauri::command]
pub async fn delete_chat(app: AppHandle, chat_id: String) -> Result<(), String> {
    with_history(app, move |connection| delete(connection, &chat_id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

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

        delete(&connection, &older.id).unwrap();
        assert_eq!(list(&connection).unwrap(), vec![newest]);
        let remaining: i64 = connection.query_row(
            "SELECT COUNT(*) FROM interactions WHERE session_id = ?1",
            [&older.id],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(remaining, 0);
    }
}
