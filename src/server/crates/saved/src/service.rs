//! The catalog side of `services/saved-query.service.ts`,
//! `saved-query-version.service.ts` and `collab-message.service.ts`: plain
//! functions on a connection, run inside `Db::call`.

use std::collections::{HashMap, HashSet};

use dblumi_base::{
    db::{Conn, SqlResult, Statement, Value as SqlValue},
    params, time,
};
use serde_json::{json, Map, Value};

use crate::validate::Field;

pub const NOT_FOUND: &str = "Requête sauvegardée introuvable.";

pub struct SavedQueryRow {
    pub id: String,
    pub name: String,
    pub sql: String,
    pub description: Option<String>,
    pub folder: Option<String>,
    pub sort_order: SqlValue,
    pub connection_id: Option<String>,
    pub database: Option<String>,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
}

/// `sq.` prefixed so that the columns read the same from a join.
const COLUMNS: &str =
    "sq.id, sq.name, sq.sql, sq.description, sq.folder, sq.sort_order, sq.connection_id, sq.created_by, sq.created_at, sq.updated_at, sq.database";

impl SavedQueryRow {
    fn from_row(s: &Statement) -> SqlResult<Self> {
        Ok(Self {
            id: s.read(0)?,
            name: s.read(1)?,
            sql: s.read(2)?,
            description: s.read(3)?,
            folder: s.read(4)?,
            sort_order: s.read(5)?,
            connection_id: s.read(6)?,
            created_by: s.read(7)?,
            created_at: s.read(8)?,
            updated_at: s.read(9)?,
            database: s.read(10)?,
        })
    }
}

/// A catalog number as the JSON drizzle returns.
fn number(v: &SqlValue) -> Option<Value> {
    match v {
        SqlValue::Integer(i) => Some(Value::from(*i)),
        SqlValue::Float(f) => Some(Value::from(*f)),
        SqlValue::String(s) => Some(Value::from(s.as_str())),
        SqlValue::Binary(_) | SqlValue::Null => None,
    }
}

/// `toView`: `undefined` fields are left out.
pub fn view(
    row: &SavedQueryRow,
    shared: Option<bool>,
    created_by_name: Option<&str>,
    collaborative: Option<bool>,
    is_collaborator: Option<bool>,
) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), row.id.clone().into());
    m.insert("name".into(), row.name.clone().into());
    m.insert("sql".into(), row.sql.clone().into());
    if let Some(d) = &row.description {
        m.insert("description".into(), d.clone().into());
    }
    if let Some(c) = &row.connection_id {
        m.insert("connectionId".into(), c.clone().into());
    }
    if let Some(d) = &row.database {
        m.insert("database".into(), d.clone().into());
    }
    if let Some(f) = &row.folder {
        m.insert("folder".into(), f.clone().into());
    }
    if let Some(o) = number(&row.sort_order) {
        m.insert("sortOrder".into(), o);
    }
    if let Some(s) = shared {
        m.insert("shared".into(), s.into());
    }
    if let Some(c) = collaborative {
        m.insert("collaborative".into(), c.into());
    }
    if let Some(c) = is_collaborator {
        m.insert("isCollaborator".into(), c.into());
    }
    m.insert("createdBy".into(), row.created_by.clone().into());
    if let Some(n) = created_by_name {
        m.insert("createdByName".into(), n.into());
    }
    m.insert("createdAt".into(), row.created_at.clone().into());
    m.insert("updatedAt".into(), row.updated_at.clone().into());
    Value::Object(m)
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

fn strings(values: &[String]) -> Vec<SqlValue> {
    values.iter().map(|v| SqlValue::from(v.as_str())).collect()
}

/// The user's groups, the implicit "all" group included.
fn user_group_ids(c: &Conn, user_id: &str) -> SqlResult<Vec<String>> {
    let mut ids = c.query_all("SELECT group_id FROM user_groups WHERE user_id = ?", params![user_id], |s| s.read::<String, _>(0))?;
    ids.push(dblumi_base::decide::ALL_GROUP.to_string());
    Ok(ids)
}

/// `checkCollaborator`: shared with the user, or one of their groups, as collaborative.
pub fn is_collaborator(c: &Conn, query_id: &str, user_id: &str) -> SqlResult<bool> {
    let direct = c.query_opt(
        "SELECT query_id FROM query_users WHERE query_id = ? AND user_id = ? AND collaborative = ? LIMIT 1",
        params![query_id, user_id, 1i64],
        |_| Ok(()),
    )?;
    if direct.is_some() {
        return Ok(true);
    }
    let group_ids = user_group_ids(c, user_id)?;
    if group_ids.is_empty() {
        return Ok(false);
    }
    let mut p = vec![SqlValue::from(query_id)];
    p.extend(strings(&group_ids));
    p.push(SqlValue::Integer(1));
    let via_group = c.query_opt(
        &format!(
            "SELECT query_id FROM query_groups WHERE query_id = ? AND group_id IN ({}) AND collaborative = ? LIMIT 1",
            placeholders(group_ids.len())
        ),
        &p,
        |_| Ok(()),
    )?;
    Ok(via_group.is_some())
}

pub fn list(c: &Conn, user_id: &str) -> SqlResult<Vec<Value>> {
    // Own queries
    let own_rows = c.query_all(
        &format!("SELECT {COLUMNS} FROM saved_queries sq WHERE sq.created_by = ? ORDER BY sq.sort_order ASC, sq.updated_at ASC"),
        params![user_id],
        SavedQueryRow::from_row,
    )?;

    // Queries shared directly with user
    let direct_shared = c.query_all(
        &format!("SELECT {COLUMNS} FROM query_users qu INNER JOIN saved_queries sq ON qu.query_id = sq.id WHERE qu.user_id = ?"),
        params![user_id],
        SavedQueryRow::from_row,
    )?;

    // Queries shared via groups the user belongs to
    let group_ids = user_group_ids(c, user_id)?;
    let group_shared = if group_ids.is_empty() {
        Vec::new()
    } else {
        c.query_all(
            &format!(
                "SELECT {COLUMNS} FROM query_groups qg INNER JOIN saved_queries sq ON qg.query_id = sq.id WHERE qg.group_id IN ({})",
                placeholders(group_ids.len())
            ),
            &strings(&group_ids),
            SavedQueryRow::from_row,
        )?
    };

    // Deduplicate: own queries take precedence (not marked shared)
    let own_ids: HashSet<&str> = own_rows.iter().map(|r| r.id.as_str()).collect();
    let mut seen = HashSet::new();
    let mut shared_rows = Vec::new();
    for r in direct_shared.into_iter().chain(group_shared) {
        if !own_ids.contains(r.id.as_str()) && seen.insert(r.id.clone()) {
            shared_rows.push(r);
        }
    }

    // Fetch creator names for shared queries
    let mut creator_ids: Vec<String> = Vec::new();
    for r in &shared_rows {
        if !creator_ids.contains(&r.created_by) {
            creator_ids.push(r.created_by.clone());
        }
    }
    let creator_names: HashMap<String, String> = if creator_ids.is_empty() {
        HashMap::new()
    } else {
        c.query_all(
            &format!("SELECT id, name FROM users WHERE id IN ({})", placeholders(creator_ids.len())),
            &strings(&creator_ids),
            |s| Ok((s.read::<String, _>(0)?, s.read::<String, _>(1)?)),
        )?
        .into_iter()
        .collect()
    };

    // Compute shared + collaborative flags for own queries
    let own_query_ids: Vec<String> = own_rows.iter().map(|r| r.id.clone()).collect();
    let mut shared_own = HashSet::new();
    let mut collab_own = HashSet::new();
    if !own_query_ids.is_empty() {
        for table in ["query_groups", "query_users"] {
            let rows = c.query_all(
                &format!("SELECT query_id, collaborative FROM {table} WHERE query_id IN ({})", placeholders(own_query_ids.len())),
                &strings(&own_query_ids),
                |s| Ok((s.read::<String, _>(0)?, s.read::<i64, _>(1)? == 1)),
            )?;
            for (id, collaborative) in rows {
                if collaborative {
                    collab_own.insert(id.clone());
                }
                shared_own.insert(id);
            }
        }
    }

    // Compute isCollaborator flags for shared queries
    let shared_ids: Vec<String> = shared_rows.iter().map(|r| r.id.clone()).collect();
    let mut user_collab = HashSet::new();
    if !shared_ids.is_empty() {
        let mut p = strings(&shared_ids);
        p.push(SqlValue::from(user_id));
        p.push(SqlValue::Integer(1));
        user_collab.extend(c.query_all(
            &format!(
                "SELECT query_id FROM query_users WHERE query_id IN ({}) AND user_id = ? AND collaborative = ?",
                placeholders(shared_ids.len())
            ),
            &p,
            |s| s.read::<String, _>(0),
        )?);
        if !group_ids.is_empty() {
            let mut p = strings(&shared_ids);
            p.extend(strings(&group_ids));
            p.push(SqlValue::Integer(1));
            user_collab.extend(c.query_all(
                &format!(
                    "SELECT query_id FROM query_groups WHERE query_id IN ({}) AND group_id IN ({}) AND collaborative = ?",
                    placeholders(shared_ids.len()),
                    placeholders(group_ids.len())
                ),
                &p,
                |s| s.read::<String, _>(0),
            )?);
        }
    }

    let own = own_rows.iter().map(|r| {
        view(r, shared_own.contains(&r.id).then_some(true), None, Some(collab_own.contains(&r.id)), None)
    });
    let shared = shared_rows.iter().map(|r| {
        view(r, Some(true), creator_names.get(&r.created_by).map(String::as_str), None, Some(user_collab.contains(&r.id)))
    });
    Ok(own.chain(shared).collect())
}

pub fn find(c: &Conn, id: &str) -> SqlResult<Option<SavedQueryRow>> {
    c.query_opt(&format!("SELECT {COLUMNS} FROM saved_queries sq WHERE sq.id = ? LIMIT 1"), params![id], SavedQueryRow::from_row)
}

/// `getSavedQuery`: only the owner sees it.
pub fn find_owned(c: &Conn, id: &str, user_id: &str) -> SqlResult<Option<SavedQueryRow>> {
    c.query_opt(
        &format!("SELECT {COLUMNS} FROM saved_queries sq WHERE sq.id = ? AND sq.created_by = ? LIMIT 1"),
        params![id, user_id],
        SavedQueryRow::from_row,
    )
}

pub struct NewSavedQuery {
    pub name: String,
    pub sql: String,
    pub description: Option<String>,
    pub connection_id: Option<String>,
    pub database: Option<String>,
    pub folder: Option<String>,
    pub sort_order: SqlValue,
}

pub fn create(c: &Conn, data: NewSavedQuery, user_id: &str) -> SqlResult<Option<SavedQueryRow>> {
    let now = time::now_iso();
    let id = uuid::Uuid::new_v4().to_string();
    c.execute(
        "INSERT INTO saved_queries (id, name, sql, description, connection_id, folder, sort_order, created_by, created_at, updated_at, database)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10)",
        params![id.as_str(), data.name, data.sql, data.description, data.connection_id, data.folder, data.sort_order, user_id, now, data.database],
    )?;
    find_owned(c, &id, user_id)
}

#[derive(Default)]
pub struct SavedQueryUpdate {
    pub name: Option<String>,
    pub sql: Option<String>,
    pub description: Option<String>,
    pub connection_id: Option<String>,
    /// `null` clears it: the query then runs on the connection's database.
    pub database: Option<Field<String>>,
    pub folder: Option<Field<String>>,
    pub sort_order: Option<Field<SqlValue>>,
}

fn field_value<T: Into<SqlValue>>(f: Field<T>) -> SqlValue {
    match f {
        Field::Val(v) => v.into(),
        Field::Absent | Field::Null => SqlValue::Null,
    }
}

/// `updateSavedQuery`: by the owner or a collaborator; a changed `sql` keeps
/// the previous text as a version. `None` when the user may not see the query.
pub fn update(c: &Conn, id: &str, data: SavedQueryUpdate, user_id: &str) -> SqlResult<Option<Value>> {
    let Some(row) = find(c, id)? else { return Ok(None) };
    let is_owner = row.created_by == user_id;
    if !is_owner && !is_collaborator(c, id, user_id)? {
        return Ok(None);
    }

    if data.sql.as_ref().is_some_and(|sql| *sql != row.sql) {
        create_version(c, id, &row.sql, user_id)?;
    }

    let mut sets = vec!["updated_at = ?"];
    let mut p = vec![SqlValue::from(time::now_iso())];
    if let Some(name) = data.name {
        sets.push("name = ?");
        p.push(name.into());
    }
    if let Some(sql) = data.sql {
        sets.push("sql = ?");
        p.push(sql.into());
    }
    if let Some(description) = data.description {
        sets.push("description = ?");
        p.push(description.into());
    }
    if let Some(connection_id) = data.connection_id {
        sets.push("connection_id = ?");
        p.push(connection_id.into());
    }
    if let Some(database) = data.database {
        sets.push("database = ?");
        p.push(field_value(database));
    }
    if let Some(folder) = data.folder {
        sets.push("folder = ?");
        p.push(field_value(folder));
    }
    if let Some(sort_order) = data.sort_order {
        sets.push("sort_order = ?");
        p.push(field_value(sort_order));
    }
    p.push(id.into());
    c.execute(&format!("UPDATE saved_queries SET {} WHERE id = ?", sets.join(", ")), &p)?;

    if is_owner {
        return Ok(find_owned(c, id, user_id)?.map(|r| view(&r, None, None, None, None)));
    }
    Ok(find(c, id)?.map(|r| view(&r, Some(true), None, None, None)))
}

pub fn delete(c: &Conn, id: &str, user_id: &str) -> SqlResult<usize> {
    c.execute("DELETE FROM saved_queries WHERE id = ? AND created_by = ?", params![id, user_id])
}

pub fn reorder(c: &Conn, items: &[(String, SqlValue)], user_id: &str) -> SqlResult<()> {
    for (id, sort_order) in items {
        c.execute(
            "UPDATE saved_queries SET sort_order = ? WHERE id = ? AND created_by = ?",
            params![sort_order.clone(), id.as_str(), user_id],
        )?;
    }
    Ok(())
}

pub fn shares(c: &Conn, id: &str) -> SqlResult<Value> {
    let groups = c.query_all(
        "SELECT g.id, g.name, g.color, qg.collaborative FROM query_groups qg INNER JOIN groups g ON qg.group_id = g.id WHERE qg.query_id = ?",
        params![id],
        |s| {
            Ok(json!({
                "id": s.read::<String, _>(0)?,
                "name": s.read::<String, _>(1)?,
                "color": s.read::<Option<String>, _>(2)?,
                "collaborative": s.read::<i64, _>(3)? == 1,
            }))
        },
    )?;
    let users = c.query_all(
        "SELECT u.id, u.name, u.email, qu.collaborative FROM query_users qu INNER JOIN users u ON qu.user_id = u.id WHERE qu.query_id = ?",
        params![id],
        |s| {
            Ok(json!({
                "id": s.read::<String, _>(0)?,
                "name": s.read::<String, _>(1)?,
                "email": s.read::<String, _>(2)?,
                "collaborative": s.read::<i64, _>(3)? == 1,
            }))
        },
    )?;
    Ok(json!({ "groups": groups, "users": users }))
}

/// Replaces the shares: `(id, collaborative)` pairs, read-only ones first.
pub fn set_shares(c: &Conn, id: &str, groups: &[(String, bool)], users: &[(String, bool)]) -> SqlResult<()> {
    for (table, column, values) in [("query_groups", "group_id", groups), ("query_users", "user_id", users)] {
        c.execute(&format!("DELETE FROM {table} WHERE query_id = ?"), params![id])?;
        if values.is_empty() {
            continue;
        }
        let mut p = Vec::with_capacity(values.len() * 3);
        for (target, collaborative) in values {
            p.push(SqlValue::from(id));
            p.push(SqlValue::from(target.as_str()));
            p.push(SqlValue::Integer(i64::from(*collaborative)));
        }
        let rows = vec!["(?, ?, ?)"; values.len()].join(", ");
        c.execute(&format!("INSERT INTO {table} (query_id, {column}, collaborative) VALUES {rows}"), &p)?;
    }
    Ok(())
}

// ── Versions ───────────────────────────────────

pub fn create_version(c: &Conn, query_id: &str, sql: &str, edited_by: &str) -> SqlResult<()> {
    c.execute(
        "INSERT INTO saved_query_versions (id, query_id, sql, edited_by, created_at) VALUES (?, ?, ?, ?, ?)",
        params![uuid::Uuid::new_v4().to_string(), query_id, sql, edited_by, time::now_iso()],
    )?;
    Ok(())
}

/// `rows.slice(0, limit)` and `rows.length > limit`, with JavaScript's
/// negative `slice` bound.
fn page<T>(mut rows: Vec<T>, limit: i64) -> (Vec<T>, bool) {
    let has_more = rows.len() as i64 > limit;
    let keep = if limit >= 0 { limit.min(rows.len() as i64) } else { (rows.len() as i64 + limit).max(0) };
    rows.truncate(keep as usize);
    (rows, has_more)
}

/// `None` when Node throws: a next page announced on an empty one.
pub fn list_versions(c: &Conn, query_id: &str, cursor: Option<&str>, limit: i64) -> SqlResult<Option<Value>> {
    let mut sql = String::from(
        "SELECT v.id, v.query_id, v.sql, v.label, v.edited_by, u.name, v.created_at
         FROM saved_query_versions v INNER JOIN users u ON v.edited_by = u.id WHERE v.query_id = ?",
    );
    let mut p = vec![SqlValue::from(query_id)];
    if let Some(cursor) = cursor {
        sql.push_str(" AND v.created_at < ?");
        p.push(cursor.into());
    }
    sql.push_str(" ORDER BY v.created_at DESC LIMIT ?");
    p.push(SqlValue::Integer(limit.saturating_add(1)));
    let rows = c.query_all(&sql, &p, |s| {
        Ok((
            json!({
                "id": s.read::<String, _>(0)?,
                "queryId": s.read::<String, _>(1)?,
                "sql": s.read::<String, _>(2)?,
                "label": s.read::<Option<String>, _>(3)?,
                "editedBy": { "id": s.read::<String, _>(4)?, "name": s.read::<String, _>(5)? },
                "createdAt": s.read::<String, _>(6)?,
            }),
            s.read::<String, _>(6)?,
        ))
    })?;
    let (items, has_more) = page(rows, limit);
    let next_cursor = match (has_more, items.last()) {
        (false, _) => Value::Null,
        (true, Some((_, created_at))) => created_at.clone().into(),
        (true, None) => return Ok(None),
    };
    let versions: Vec<Value> = items.into_iter().map(|(v, _)| v).collect();
    Ok(Some(json!({ "versions": versions, "nextCursor": next_cursor })))
}

pub fn update_version_label(c: &Conn, version_id: &str, query_id: &str, label: Option<String>) -> SqlResult<()> {
    c.execute(
        "UPDATE saved_query_versions SET label = ? WHERE id = ? AND query_id = ?",
        params![label, version_id, query_id],
    )?;
    Ok(())
}

// ── Collaborative chat ─────────────────────────

pub fn persist_message(c: &Conn, query_id: &str, user_id: &str, content: &str) -> SqlResult<()> {
    c.execute(
        "INSERT INTO collab_messages (id, query_id, user_id, content, created_at) VALUES (?, ?, ?, ?, ?)",
        params![uuid::Uuid::new_v4().to_string(), query_id, user_id, content, time::now_iso()],
    )?;
    Ok(())
}

pub fn list_messages(c: &Conn, query_id: &str, before: Option<&str>, limit: i64) -> SqlResult<Value> {
    let mut sql = String::from(
        "SELECT m.id, m.user_id, u.name, u.avatar_url, m.content, m.created_at
         FROM collab_messages m INNER JOIN users u ON m.user_id = u.id WHERE m.query_id = ?",
    );
    let mut p = vec![SqlValue::from(query_id)];
    if let Some(before) = before {
        sql.push_str(" AND m.created_at < ?");
        p.push(before.into());
    }
    sql.push_str(" ORDER BY m.created_at DESC LIMIT ?");
    p.push(SqlValue::Integer(limit.saturating_add(1)));
    let rows = c.query_all(&sql, &p, |s| {
        Ok(json!({
            "id": s.read::<String, _>(0)?,
            "userId": s.read::<String, _>(1)?,
            "userName": s.read::<String, _>(2)?,
            "avatarUrl": s.read::<Option<String>, _>(3)?,
            "content": s.read::<String, _>(4)?,
            "createdAt": s.read::<String, _>(5)?,
        }))
    })?;
    let (mut items, has_more) = page(rows, limit);
    items.reverse();
    Ok(json!({ "messages": items, "hasMore": has_more }))
}

#[cfg(test)]
mod tests {
    use super::page;

    #[test]
    fn pages_like_array_slice() {
        assert_eq!(page(vec![1, 2, 3], 2), (vec![1, 2], true));
        assert_eq!(page(vec![1, 2], 2), (vec![1, 2], false));
        assert_eq!(page(vec![1, 2, 3], 0), (vec![], true));
        assert_eq!(page(vec![1, 2, 3], -1), (vec![1, 2], true));
        assert_eq!(page(vec![1, 2, 3], -5), (vec![], true));
    }

    #[tokio::test]
    async fn keeps_the_database_of_a_saved_query() {
        use super::*;
        let db = dblumi_base::db::Db::open_test();
        let saved = db
            .call(|c| {
                c.execute("INSERT INTO users (id, email, name, role) VALUES ('u', 'u@x', 'U', 'editor')", &[])?;
                let new = |database: Option<&str>| NewSavedQuery {
                    name: "Q".into(),
                    sql: "select 1".into(),
                    description: None,
                    connection_id: None,
                    database: database.map(Into::into),
                    folder: None,
                    sort_order: SqlValue::Null,
                };
                let scoped = create(c, new(Some("sales")), "u")?.unwrap();
                let plain = create(c, new(None), "u")?.unwrap();
                let cleared = update(
                    c,
                    &scoped.id,
                    SavedQueryUpdate { database: Some(Field::Null), ..SavedQueryUpdate::default() },
                    "u",
                )?
                .unwrap();
                Ok((view(&scoped, None, None, None, None), view(&plain, None, None, None, None), cleared))
            })
            .await
            .unwrap();
        assert_eq!(saved.0["database"], "sales");
        assert!(saved.1.get("database").is_none());
        assert!(saved.2.get("database").is_none());
    }
}
