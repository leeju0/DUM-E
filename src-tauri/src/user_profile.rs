use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::chat_history;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProfileOperation {
    pub action: String,
    pub basis: String,
    pub category: String,
    pub tag: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UserProfileItem {
    pub id: i64,
    pub category: String,
    pub tag: String,
    pub gist: String,
    pub text: String,
    pub kind: String,
    pub evidence_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProfileObservation {
    pub value: String,
    pub basis: String,
    pub occurred_at: String,
}

pub(crate) struct PendingProfileTurn {
    pub id: i64,
    pub user_input: String,
    pub occurred_at: String,
}

pub(crate) struct PendingSynthesis {
    pub category: String,
    pub tag: String,
    pub observations: Vec<ProfileObservation>,
    pub evidence_count: i64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ProfileOperations {
    pub items: Vec<ProfileOperation>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ProfileSynthesis {
    pub gist: String,
    pub text: String,
}

pub(crate) fn prepare(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS user_profile_items (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             category TEXT NOT NULL,
             tag TEXT NOT NULL,
             gist TEXT NOT NULL DEFAULT '',
             text TEXT NOT NULL,
             kind TEXT NOT NULL,
             evidence_count INTEGER NOT NULL DEFAULT 1,
             created_at DATETIME NOT NULL,
             updated_at DATETIME NOT NULL,
             UNIQUE(category, tag)
         );
         CREATE TABLE IF NOT EXISTS user_profile_observations (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             interaction_id INTEGER NOT NULL,
             category TEXT NOT NULL,
             tag TEXT NOT NULL,
             value TEXT NOT NULL,
             basis TEXT NOT NULL,
             occurred_at DATETIME NOT NULL,
             UNIQUE(interaction_id, category, tag, value)
         );
         CREATE INDEX IF NOT EXISTS profile_observations_by_tag
             ON user_profile_observations(category, tag, occurred_at);
         CREATE TABLE IF NOT EXISTS user_profile_processed_turns (
             interaction_id INTEGER PRIMARY KEY,
             status INTEGER NOT NULL,
             created_at DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         );",
    )
}

pub(crate) fn next_pending_turn(connection: &Connection) -> rusqlite::Result<Option<PendingProfileTurn>> {
    connection.query_row(
        "SELECT i.id, i.user_input, i.created_at FROM interactions i
         WHERE NOT EXISTS (
             SELECT 1 FROM user_profile_processed_turns p WHERE p.interaction_id = i.id
         )
         ORDER BY i.id LIMIT 1",
        [],
        |row| Ok(PendingProfileTurn {
            id: row.get(0)?,
            user_input: row.get(1)?,
            occurred_at: row.get(2)?,
        }),
    ).optional()
}

pub(crate) fn apply_operations(
    connection: &mut Connection,
    turn: &PendingProfileTurn,
    operations: &[ProfileOperation],
) -> rusqlite::Result<bool> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if transaction.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM user_profile_processed_turns WHERE interaction_id = ?1
         )",
        [turn.id],
        |row| row.get::<_, bool>(0),
    )? {
        return Ok(false);
    }

    let mut changed = false;
    for operation in operations {
        if operation.category.trim().is_empty() || operation.tag.trim().is_empty() {
            return Err(rusqlite::Error::InvalidQuery);
        }
        match operation.action.as_str() {
            "add" | "update" => {
                if operation.basis != "explicit" || operation.text.trim().is_empty() {
                    return Err(rusqlite::Error::InvalidQuery);
                }
                changed |= transaction.execute(
                    "INSERT INTO user_profile_items
                        (category, tag, gist, text, kind, evidence_count, created_at, updated_at)
                     VALUES (?1, ?2, '', ?3, 'explicit', 1, ?4, ?4)
                     ON CONFLICT(category, tag) DO UPDATE SET
                        gist = '', text = excluded.text, kind = 'explicit', evidence_count = 1,
                        updated_at = excluded.updated_at",
                    params![operation.category, operation.tag, operation.text.trim(), turn.occurred_at],
                )? != 0;
            }
            "observe" => {
                if !matches!(operation.basis.as_str(), "explicit" | "inferred")
                    || operation.text.trim().is_empty()
                {
                    return Err(rusqlite::Error::InvalidQuery);
                }
                changed |= transaction.execute(
                    "INSERT OR IGNORE INTO user_profile_observations
                        (interaction_id, category, tag, value, basis, occurred_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        turn.id,
                        operation.category,
                        operation.tag,
                        operation.text.trim(),
                        operation.basis,
                        turn.occurred_at,
                    ],
                )? != 0;
            }
            "delete" => {
                changed |= transaction.execute(
                    "DELETE FROM user_profile_items WHERE category = ?1 AND tag = ?2",
                    params![operation.category, operation.tag],
                )? != 0;
                changed |= transaction.execute(
                    "DELETE FROM user_profile_observations WHERE category = ?1 AND tag = ?2",
                    params![operation.category, operation.tag],
                )? != 0;
            }
            _ => return Err(rusqlite::Error::InvalidQuery),
        }
    }
    transaction.execute(
        "INSERT INTO user_profile_processed_turns (interaction_id, status) VALUES (?1, 1)",
        [turn.id],
    )?;
    transaction.commit()?;
    Ok(changed)
}

pub(crate) fn next_synthesis(connection: &Connection) -> rusqlite::Result<Option<PendingSynthesis>> {
    let candidate = connection.query_row(
        "SELECT o.category, o.tag, COUNT(*) FROM user_profile_observations o
         LEFT JOIN user_profile_items p ON p.category = o.category AND p.tag = o.tag
         WHERE p.id IS NULL OR p.kind = 'trend'
         GROUP BY o.category, o.tag
         HAVING COUNT(*) > COALESCE(MAX(p.evidence_count), 0)
         AND (SUM(CASE WHEN o.basis = 'explicit' THEN 1 ELSE 0 END) > 0 OR COUNT(*) >= 2)
         ORDER BY MAX(o.occurred_at), o.category, o.tag LIMIT 1",
        [],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?)),
    ).optional()?;
    let Some((category, tag, evidence_count)) = candidate else { return Ok(None); };
    let mut statement = connection.prepare(
        "SELECT value, basis, occurred_at FROM user_profile_observations
         WHERE category = ?1 AND tag = ?2 ORDER BY occurred_at, id",
    )?;
    let observations = statement.query_map(params![category, tag], |row| {
        Ok(ProfileObservation {
            value: row.get(0)?,
            basis: row.get(1)?,
            occurred_at: row.get(2)?,
        })
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Some(PendingSynthesis { category, tag, observations, evidence_count }))
}

pub(crate) fn save_synthesis(
    connection: &Connection,
    pending: &PendingSynthesis,
    gist: &str,
    text: &str,
) -> rusqlite::Result<bool> {
    if gist.trim().is_empty() || text.trim().is_empty() || pending.observations.is_empty() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let occurred_at = &pending.observations.last().unwrap().occurred_at;
    Ok(connection.execute(
        "INSERT INTO user_profile_items
            (category, tag, gist, text, kind, evidence_count, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'trend', ?5, ?6, ?6)
         ON CONFLICT(category, tag) DO UPDATE SET
            gist = excluded.gist, text = excluded.text, kind = 'trend',
            evidence_count = excluded.evidence_count, updated_at = excluded.updated_at
         WHERE user_profile_items.kind = 'trend'",
        params![
            pending.category,
            pending.tag,
            gist.trim(),
            text.trim(),
            pending.evidence_count,
            occurred_at,
        ],
    )? != 0)
}

pub(crate) fn list(connection: &Connection) -> rusqlite::Result<Vec<UserProfileItem>> {
    let mut statement = connection.prepare(
        "SELECT id, category, tag, gist, text, kind, evidence_count, created_at, updated_at
         FROM user_profile_items
         ORDER BY CASE category
            WHEN 'identity' THEN 0 WHEN 'addressing' THEN 1 WHEN 'language' THEN 2
            WHEN 'tone' THEN 3 WHEN 'constraint' THEN 4 WHEN 'format' THEN 5
            WHEN 'preference' THEN 6 WHEN 'value' THEN 7 WHEN 'work_style' THEN 8
            ELSE 9 END, tag",
    )?;
    let items = statement.query_map([], |row| Ok(UserProfileItem {
        id: row.get(0)?,
        category: row.get(1)?,
        tag: row.get(2)?,
        gist: row.get(3)?,
        text: row.get(4)?,
        kind: row.get(5)?,
        evidence_count: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    }))?.collect();
    items
}

pub(crate) fn update(connection: &Connection, id: i64, text: &str) -> rusqlite::Result<()> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 600 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    if connection.execute(
        "UPDATE user_profile_items SET text = ?2, kind = 'manual',
         updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
        params![id, text],
    )? == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(())
}

pub(crate) fn delete(connection: &Connection, id: i64) -> rusqlite::Result<()> {
    let item = connection.query_row(
        "SELECT category, tag FROM user_profile_items WHERE id = ?1",
        [id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    ).optional()?;
    let Some((category, tag)) = item else { return Err(rusqlite::Error::QueryReturnedNoRows); };
    let transaction = connection.unchecked_transaction()?;
    transaction.execute(
        "DELETE FROM user_profile_observations WHERE category = ?1 AND tag = ?2",
        params![category, tag],
    )?;
    transaction.execute("DELETE FROM user_profile_items WHERE id = ?1", [id])?;
    transaction.commit()
}

pub(crate) fn mark_failed(connection: &Connection, interaction_id: i64) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT INTO user_profile_processed_turns (interaction_id, status) VALUES (?1, -1)
         ON CONFLICT(interaction_id) DO UPDATE SET status = -1",
        [interaction_id],
    )?;
    Ok(())
}

pub(crate) fn requeue_failed(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute("DELETE FROM user_profile_processed_turns WHERE status = -1", [])?;
    Ok(())
}

pub(crate) fn notify_changed(app: &AppHandle) {
    let _ = app.emit("user-profile-changed", ());
}

#[tauri::command]
pub async fn list_user_profile(app: AppHandle) -> Result<Vec<UserProfileItem>, String> {
    chat_history::with_history(app, |connection| list(connection)).await
}

#[tauri::command]
pub async fn update_user_profile(app: AppHandle, id: i64, text: String) -> Result<(), String> {
    chat_history::with_history(app.clone(), move |connection| update(connection, id, &text)).await?;
    notify_changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn delete_user_profile(app: AppHandle, id: i64) -> Result<(), String> {
    chat_history::with_history(app.clone(), move |connection| delete(connection, id)).await?;
    notify_changed(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operation(action: &str, basis: &str, category: &str, tag: &str, text: &str) -> ProfileOperation {
        ProfileOperation {
            action: action.into(),
            basis: basis.into(),
            category: category.into(),
            tag: tag.into(),
            text: text.into(),
        }
    }

    #[test]
    fn stores_explicit_information_and_synthesizes_repeated_preferences() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&db).unwrap();
        db.execute_batch(
            "CREATE TABLE interactions (
                id INTEGER PRIMARY KEY,
                user_input TEXT NOT NULL,
                created_at TEXT NOT NULL
             );
             INSERT INTO interactions VALUES (1, '내 이름은 이주야', '2026-12-03T01:00:00.000Z');
             INSERT INTO interactions VALUES (2, '답은 결론부터 말해줘', '2026-12-03T02:00:00.000Z');
             INSERT INTO interactions VALUES (3, '항상 핵심부터 알려줘', '2026-12-03T03:00:00.000Z');"
        ).unwrap();

        let first = next_pending_turn(&db).unwrap().unwrap();
        assert!(apply_operations(&mut db, &first, &[
            operation("add", "explicit", "identity", "name", "이주"),
        ]).unwrap());
        let second = next_pending_turn(&db).unwrap().unwrap();
        assert!(apply_operations(&mut db, &second, &[
            operation("observe", "inferred", "format", "answer_format", "답변에서 결론을 먼저 요청함"),
        ]).unwrap());
        assert!(next_synthesis(&db).unwrap().is_none());
        let third = next_pending_turn(&db).unwrap().unwrap();
        assert!(apply_operations(&mut db, &third, &[
            operation("observe", "explicit", "format", "answer_format", "항상 핵심을 먼저 듣고 싶다고 밝힘"),
        ]).unwrap());

        let pending = next_synthesis(&db).unwrap().unwrap();
        assert_eq!(pending.tag, "answer_format");
        assert_eq!(pending.evidence_count, 2);
        assert_eq!(pending.observations[0].occurred_at, "2026-12-03T02:00:00.000Z");
        assert!(save_synthesis(&db, &pending, "결론 우선형 답변 선호", "답변에서 핵심 결론을 먼저 확인하는 경향이 있음.").unwrap());

        let items = list(&db).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].tag, "name");
        assert_eq!(items[0].text, "이주");
        assert_eq!(items[1].evidence_count, 2);
        assert_eq!(items[1].updated_at, "2026-12-03T03:00:00.000Z");
        assert!(next_pending_turn(&db).unwrap().is_none());
        assert!(next_synthesis(&db).unwrap().is_none());
    }

    #[test]
    fn manual_edits_and_deletes_remain_under_user_control() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&db).unwrap();
        db.execute_batch(
            "CREATE TABLE interactions (
                id INTEGER PRIMARY KEY,
                user_input TEXT NOT NULL,
                created_at TEXT NOT NULL
             );
             INSERT INTO interactions VALUES (7, '나는 파란색을 좋아해', '2026-12-03T04:00:00.000Z');"
        ).unwrap();
        let turn = next_pending_turn(&db).unwrap().unwrap();
        apply_operations(&mut db, &turn, &[
            operation("add", "explicit", "preference", "favorite_color", "파란색"),
        ]).unwrap();
        let item = list(&db).unwrap().remove(0);

        update(&db, item.id, "짙은 파란색").unwrap();
        let edited = list(&db).unwrap().remove(0);
        assert_eq!(edited.text, "짙은 파란색");
        assert_eq!(edited.kind, "manual");
        delete(&db, item.id).unwrap();
        assert!(list(&db).unwrap().is_empty());
        assert!(next_pending_turn(&db).unwrap().is_none());
    }
}
