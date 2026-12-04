//! The copilot's conversations, kept in the catalog (as insights keeps them):
//! each exchange of `POST /api/v1/copilot` is written to one, and the history
//! the model reads is taken back from it, not from the client. Under
//! `/api/v1/copilot/conversations`: the list, one with its messages, rename,
//! delete. A person only ever sees their own.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use dblumi_base::{
    auth::AuthUser,
    db::{Conn, SqlResult, Statement, Value as SqlValue},
    error::ApiResult,
    params, time,
    validate::{JsonBody, Validator},
    ApiError, AppState,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::attachments::{js_trim, utf16_prefix};

pub const NOT_FOUND: &str = "Conversation introuvable.";

/// An automatic title: the first words of the first question.
const AUTO_TITLE: usize = 60;
const TITLE_MAX: usize = 120;
/// What is kept of a message's files for the model's next turns (their text, never images).
const BLOCK_TEXT_MAX: usize = 20_000;
const BLOCKS_TOTAL_MAX: usize = 60_000;
const SHOWN_FILES_MAX: usize = 10;
const PAGE_DEFAULT: i64 = 50;
const PAGE_MAX: i64 = 200;

/// A message to write: what the panel shows, and the files' text for the model.
#[derive(Clone, Debug, Default)]
pub struct NewMessage {
    pub role: String,
    pub content: String,
    /// `{ name, size?, type? }` of each file, to name them again.
    pub files: Vec<Value>,
    /// The files' content blocks, as [`stored_blocks`] keeps them.
    pub blocks: Vec<Value>,
    pub error: Option<String>,
}

/// A message read back.
#[derive(Clone, Debug)]
pub struct StoredMessage {
    pub id: String,
    pub position: i64,
    pub role: String,
    pub content: String,
    pub files: Vec<Value>,
    pub blocks: Vec<Value>,
    pub error: Option<String>,
    pub created_at: String,
}

const MESSAGE_COLUMNS: &str = "id, position, role, content, attachments, blocks, error, created_at";

fn json_list(text: Option<String>) -> Vec<Value> {
    text.and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| match v {
            Value::Array(a) => Some(a),
            _ => None,
        })
        .unwrap_or_default()
}

fn list_text(list: &[Value]) -> Option<String> {
    (!list.is_empty()).then(|| Value::Array(list.to_vec()).to_string())
}

impl StoredMessage {
    fn from_row(s: &Statement) -> SqlResult<Self> {
        Ok(Self {
            id: s.read(0)?,
            position: s.read(1)?,
            role: s.read(2)?,
            content: s.read(3)?,
            files: json_list(s.read(4)?),
            blocks: json_list(s.read(5)?),
            error: s.read(6)?,
            created_at: s.read(7)?,
        })
    }

    fn view(&self) -> Value {
        json!({
            "id": self.id,
            "role": self.role,
            "content": self.content,
            "files": self.files,
            "error": self.error,
            "createdAt": self.created_at,
        })
    }
}

/// A conversation in the list.
#[derive(Clone, Debug)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub connection_id: Option<String>,
    pub connection_name: Option<String>,
    pub database: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

const SUMMARY_SELECT: &str = "SELECT c.id, c.title, c.connection_id, k.name, c.database, c.created_at, c.updated_at \
     FROM copilot_conversations c LEFT JOIN connections k ON k.id = c.connection_id";

impl Summary {
    fn from_row(s: &Statement) -> SqlResult<Self> {
        Ok(Self {
            id: s.read(0)?,
            title: s.read(1)?,
            connection_id: s.read(2)?,
            connection_name: s.read(3)?,
            database: s.read(4)?,
            created_at: s.read(5)?,
            updated_at: s.read(6)?,
        })
    }

    pub fn view(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "connectionId": self.connection_id,
            "connectionName": self.connection_name,
            "database": self.database,
            "createdAt": self.created_at,
            "updatedAt": self.updated_at,
        })
    }
}

// ── Pure helpers ──

/// The title of a new conversation: its first question on one line, cut at
/// [`AUTO_TITLE`] characters — or the names of its files.
pub fn auto_title(text: &str, files: &[Value]) -> String {
    let words = js_trim(text).split_whitespace().collect::<Vec<_>>().join(" ");
    let words = if words.is_empty() {
        files.iter().filter_map(|f| f.get("name").and_then(Value::as_str)).collect::<Vec<_>>().join(", ")
    } else {
        words
    };
    if words.is_empty() {
        return "Conversation".into();
    }
    if words.chars().count() <= AUTO_TITLE {
        return words;
    }
    let cut: String = words.chars().take(AUTO_TITLE - 1).collect();
    format!("{}…", cut.trim_end())
}

/// What a message's file blocks become in the catalog: texts capped, images
/// dropped (their `<piece_jointe>` header, which names them, stays).
pub fn stored_blocks(blocks: &[Value]) -> Vec<Value> {
    let mut left = BLOCKS_TOTAL_MAX;
    let mut out = Vec::new();
    for b in blocks {
        if b.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        let text = b.get("text").and_then(Value::as_str).unwrap_or("");
        let len = text.encode_utf16().count();
        let keep = len.min(BLOCK_TEXT_MAX).min(left);
        let kept = if keep < len {
            // The header and its closing tag survive the cut, for the model to read it as a file.
            let header_end = text.find('>').map(|i| i + 1).unwrap_or(0);
            let header = &text[..header_end];
            let body = utf16_prefix(&text[header_end..], keep.saturating_sub(header.encode_utf16().count()));
            format!("{header}{body}\n[… tronqué dans l'historique]\n</piece_jointe>")
        } else {
            text.to_string()
        };
        left = left.saturating_sub(keep);
        out.push(json!({ "type": "text", "text": kept }));
    }
    out
}

/// The files of a message as the panel names them: `{ name, size?, type? }`.
pub fn shown_files(files: &[Value]) -> Vec<Value> {
    files
        .iter()
        .take(SHOWN_FILES_MAX)
        .map(|f| {
            let mut o = serde_json::Map::new();
            o.insert("name".into(), json!(utf16_prefix(f.get("name").and_then(Value::as_str).unwrap_or("fichier"), 200)));
            if let Some(size) = f.get("size").and_then(Value::as_u64) {
                o.insert("size".into(), json!(size));
            }
            if let Some(t) = f.get("type").and_then(Value::as_str).filter(|t| !t.is_empty()) {
                o.insert("type".into(), json!(utf16_prefix(t, 100)));
            }
            Value::Object(o)
        })
        .collect()
}

/// A stored message as the provider takes it: its file blocks then its words.
fn provider_message(role: &str, content: &str, blocks: &[Value]) -> Value {
    if blocks.is_empty() || role != "user" {
        return json!({ "role": role, "content": content });
    }
    let mut all = blocks.to_vec();
    if !js_trim(content).is_empty() {
        all.push(json!({ "type": "text", "text": content }));
    }
    json!({ "role": role, "content": all })
}

fn as_blocks(content: &Value) -> Vec<Value> {
    match content {
        Value::Array(a) => a.clone(),
        Value::String(s) if !s.is_empty() => vec![json!({ "type": "text", "text": s })],
        _ => vec![],
    }
}

/// The conversation the model reads: failed or empty answers left out, two
/// messages of the same role in a row merged (providers want them to alternate),
/// and it starts with a question.
pub fn history(stored: &[StoredMessage], new: Vec<Value>) -> Vec<Value> {
    let mut all: Vec<Value> = stored
        .iter()
        .filter(|m| m.role == "user" || !js_trim(&m.content).is_empty())
        .map(|m| provider_message(&m.role, &m.content, &m.blocks))
        .collect();
    all.extend(new);
    let mut out: Vec<Value> = Vec::with_capacity(all.len());
    for m in all {
        if out.is_empty() && m["role"] != "user" {
            continue;
        }
        match out.last_mut() {
            Some(last) if last["role"] == m["role"] => {
                last["content"] = match (&last["content"], &m["content"]) {
                    (Value::String(a), Value::String(b)) => json!(format!("{a}\n\n{b}")),
                    (a, b) => {
                        let mut blocks = as_blocks(a);
                        blocks.extend(as_blocks(b));
                        Value::Array(blocks)
                    }
                };
            }
            _ => out.push(m),
        }
    }
    out
}

fn like_pattern(q: &str) -> String {
    let escaped: String = q
        .chars()
        .flat_map(|c| match c {
            '\\' | '%' | '_' => vec!['\\', c],
            c => vec![c],
        })
        .collect();
    format!("%{escaped}%")
}

// ── Catalog ──

/// The conversation, if it is the person's.
pub fn find(c: &Conn, id: &str, user_id: &str) -> SqlResult<Option<Summary>> {
    c.query_opt(&format!("{SUMMARY_SELECT} WHERE c.id = ? AND c.user_id = ?"), params![id, user_id], Summary::from_row)
}

pub fn create(c: &Conn, user_id: &str, title: &str, connection_id: Option<&str>, database: Option<&str>) -> SqlResult<String> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = time::now_iso();
    c.execute(
        "INSERT INTO copilot_conversations (id, user_id, title, connection_id, database, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![id.as_str(), user_id, title, connection_id, database, now.as_str(), now.as_str()],
    )?;
    Ok(id)
}

pub fn messages(c: &Conn, conversation_id: &str) -> SqlResult<Vec<StoredMessage>> {
    c.query_all(
        &format!("SELECT {MESSAGE_COLUMNS} FROM copilot_messages WHERE conversation_id = ? ORDER BY position"),
        params![conversation_id],
        StoredMessage::from_row,
    )
}

/// Writes messages at the end of the conversation, and marks it as just used.
pub fn append(c: &Conn, conversation_id: &str, list: &[NewMessage]) -> SqlResult<()> {
    if list.is_empty() {
        return Ok(());
    }
    c.transaction(|tx| {
        let last = tx
            .query_opt(
                "SELECT max(position) FROM copilot_messages WHERE conversation_id = ?",
                params![conversation_id],
                |s| s.read::<Option<i64>, _>(0),
            )?
            .flatten();
        let mut position = last.map_or(0, |p| p + 1);
        let now = time::now_iso();
        for m in list {
            tx.execute(
                "INSERT INTO copilot_messages (id, conversation_id, position, role, content, attachments, blocks, error, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    uuid::Uuid::new_v4().to_string(),
                    conversation_id,
                    position,
                    m.role.as_str(),
                    m.content.as_str(),
                    list_text(&m.files),
                    list_text(&m.blocks),
                    m.error.clone(),
                    now.as_str()
                ],
            )?;
            position += 1;
        }
        tx.execute("UPDATE copilot_conversations SET updated_at = ? WHERE id = ?", params![now.as_str(), conversation_id])?;
        Ok(())
    })
}

/// For a new answer to the last question: its former answers go.
pub fn drop_last_answer(c: &Conn, conversation_id: &str) -> SqlResult<()> {
    c.execute(
        "DELETE FROM copilot_messages WHERE conversation_id = ? AND position > \
         (SELECT coalesce(max(position), -1) FROM copilot_messages WHERE conversation_id = ? AND role = 'user')",
        params![conversation_id, conversation_id],
    )?;
    Ok(())
}

/// The connection and database the conversation was last held on.
pub fn set_context(c: &Conn, conversation_id: &str, connection_id: &str, database: Option<&str>) -> SqlResult<()> {
    c.execute(
        "UPDATE copilot_conversations SET connection_id = ?, database = ? WHERE id = ?",
        params![connection_id, database, conversation_id],
    )?;
    Ok(())
}

// ── Routes ──

#[derive(Deserialize, Default)]
pub struct ListQuery {
    q: Option<String>,
    #[serde(rename = "connectionId")]
    connection_id: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
}

fn number(v: Option<&str>, default: i64) -> i64 {
    v.and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(default)
}

/// `GET /api/v1/copilot/conversations?q=&connectionId=&limit=&offset=`: the
/// person's conversations, last used first; `q` searches titles and messages.
pub async fn list(user: AuthUser, State(state): State<AppState>, Query(query): Query<ListQuery>) -> ApiResult<Json<Value>> {
    let limit = number(query.limit.as_deref(), PAGE_DEFAULT).clamp(1, PAGE_MAX);
    let offset = number(query.offset.as_deref(), 0).max(0);
    let q = query.q.as_deref().map(js_trim).filter(|q| !q.is_empty()).map(like_pattern);
    let connection = query.connection_id.filter(|c| !c.is_empty());
    let (rows, total) = state
        .db
        .call(move |c| {
            let mut filter = String::from(" WHERE c.user_id = ?");
            let mut values: Vec<SqlValue> = vec![user.id.as_str().into()];
            if let Some(conn) = &connection {
                filter.push_str(" AND c.connection_id = ?");
                values.push(conn.as_str().into());
            }
            if let Some(q) = &q {
                filter.push_str(
                    " AND (c.title LIKE ? ESCAPE '\\' OR EXISTS (SELECT 1 FROM copilot_messages m \
                     WHERE m.conversation_id = c.id AND m.content LIKE ? ESCAPE '\\'))",
                );
                values.push(q.as_str().into());
                values.push(q.as_str().into());
            }
            let total = c
                .query_opt(&format!("SELECT count(*) FROM copilot_conversations c{filter}"), &values, |s| s.read::<i64, _>(0))?
                .unwrap_or(0);
            values.push(limit.into());
            values.push(offset.into());
            let rows = c.query_all(
                &format!("{SUMMARY_SELECT}{filter} ORDER BY c.updated_at DESC, c.id LIMIT ? OFFSET ?"),
                &values,
                Summary::from_row,
            )?;
            Ok((rows, total))
        })
        .await?;
    Ok(Json(json!({
        "conversations": rows.iter().map(Summary::view).collect::<Vec<_>>(),
        "total": total,
    })))
}

/// `GET /api/v1/copilot/conversations/{id}`: the conversation and its messages.
pub async fn get(user: AuthUser, State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let found = state
        .db
        .call(move |c| {
            let Some(conversation) = find(c, &id, &user.id)? else { return Ok(None) };
            let list = messages(c, &id)?;
            Ok(Some((conversation, list)))
        })
        .await?;
    let (conversation, list) = found.ok_or_else(|| ApiError::new(404, NOT_FOUND))?;
    Ok(Json(json!({
        "conversation": conversation.view(),
        "messages": list.iter().map(StoredMessage::view).collect::<Vec<_>>(),
    })))
}

/// `PATCH /api/v1/copilot/conversations/{id}` `{ title }`.
pub async fn rename(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let mut v = Validator::new(&body);
    let title = v.string("title", 1, Some(TITLE_MAX), None);
    v.finish()?;
    let title = title.unwrap_or_default();
    let title = js_trim(&title).to_string();
    if title.is_empty() {
        return Err(ApiError::new(400, "Le titre est vide."));
    }
    let row = state
        .db
        .call(move |c| {
            c.execute(
                "UPDATE copilot_conversations SET title = ? WHERE id = ? AND user_id = ?",
                params![title.as_str(), id.as_str(), user.id.as_str()],
            )?;
            find(c, &id, &user.id)
        })
        .await?
        .ok_or_else(|| ApiError::new(404, NOT_FOUND))?;
    Ok(Json(json!({ "conversation": row.view() })))
}

/// `DELETE /api/v1/copilot/conversations/{id}`.
pub async fn delete(user: AuthUser, State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    let n = state
        .db
        .call(move |c| {
            c.execute("DELETE FROM copilot_conversations WHERE id = ? AND user_id = ?", params![id.as_str(), user.id.as_str()])
        })
        .await?;
    if n == 0 {
        return Err(ApiError::new(404, NOT_FOUND));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/copilot/conversations`: the person's whole history.
pub async fn delete_all(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let n = state
        .db
        .call(move |c| c.execute("DELETE FROM copilot_conversations WHERE user_id = ?", params![user.id.as_str()]))
        .await?;
    Ok(Json(json!({ "deleted": n })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(role: &str, content: &str, blocks: Vec<Value>) -> StoredMessage {
        StoredMessage {
            id: String::new(),
            position: 0,
            role: role.into(),
            content: content.into(),
            files: vec![],
            blocks,
            error: None,
            created_at: String::new(),
        }
    }

    #[test]
    fn titles_are_one_line_and_short() {
        assert_eq!(auto_title("  list\n the   customers ", &[]), "list the customers");
        let long = "a".repeat(100);
        let t = auto_title(&long, &[]);
        assert_eq!(t.chars().count(), AUTO_TITLE);
        assert!(t.ends_with('…'));
        assert_eq!(auto_title("", &[json!({ "name": "a.csv" }), json!({ "name": "b.pdf" })]), "a.csv, b.pdf");
        assert_eq!(auto_title(" ", &[]), "Conversation");
    }

    #[test]
    fn stored_blocks_drop_images_and_cap_texts() {
        let big = format!("<piece_jointe nom=\"a.csv\" format=\"CSV\">\n{}\n</piece_jointe>", "x".repeat(50_000));
        let blocks = vec![
            json!({ "type": "text", "text": "<piece_jointe nom=\"p.png\" format=\"image\"></piece_jointe>" }),
            json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "AAAA" } }),
            json!({ "type": "text", "text": big }),
        ];
        let kept = stored_blocks(&blocks);
        assert_eq!(kept.len(), 2);
        let text = kept[1]["text"].as_str().unwrap();
        assert!(text.starts_with("<piece_jointe nom=\"a.csv\" format=\"CSV\">"));
        assert!(text.ends_with("</piece_jointe>"));
        assert!(text.encode_utf16().count() < BLOCK_TEXT_MAX + 100);
    }

    #[test]
    fn history_skips_failed_answers_and_merges_turns() {
        let list = vec![
            stored("assistant", "orphan", vec![]),
            stored("user", "q1", vec![]),
            stored("assistant", "", vec![]),
            stored("user", "q2", vec![json!({ "type": "text", "text": "<piece_jointe nom=\"a\" format=\"texte\">\nA\n</piece_jointe>" })]),
            stored("assistant", "a2", vec![]),
        ];
        let h = history(&list, vec![json!({ "role": "user", "content": "q3" })]);
        assert_eq!(h.len(), 3);
        assert_eq!(h[0]["role"], "user");
        let first = h[0]["content"].as_array().unwrap();
        assert_eq!(first.len(), 3);
        assert_eq!(first[0]["text"], "q1");
        assert_eq!(first[2]["text"], "q2");
        assert_eq!(h[1], json!({ "role": "assistant", "content": "a2" }));
        assert_eq!(h[2], json!({ "role": "user", "content": "q3" }));
    }

    #[test]
    fn like_patterns_escape_wildcards() {
        assert_eq!(like_pattern("50%_a\\b"), "%50\\%\\_a\\\\b%");
    }
}
