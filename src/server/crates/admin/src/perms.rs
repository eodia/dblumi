//! Permissions: admin rights of the groups, data permissions per connection,
//! database, schema or table, column rules and row policies, user attributes.
//! `inherit` removes a grant (the group then gets what a wider grant gives).

use std::collections::BTreeMap;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, put},
    Json, Router,
};
use dblumi_base::{
    auth::{AuthUser, UserManager},
    db::{Conn, SqlResult, Value as SqlValue},
    decide::{self, Access, ConnectionAccess},
    error::ApiResult,
    params, time,
    validate::JsonBody,
    ApiError, AppState,
};
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/permissions", get(overview))
        .route("/api/v1/permissions/data", put(data_put))
        .route("/api/v1/permissions/column", put(column_put))
        .route("/api/v1/permissions/rows", put(rows_put))
        .route("/api/v1/permissions/rows/{id}", delete(rows_delete))
        .route("/api/v1/permissions/admin", put(admin_put))
        .route("/api/v1/admin/users/{id}/attributes", get(attributes_get).put(attributes_put))
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(400, message)
}

fn forbidden() -> ApiError {
    ApiError::new(403, "Droit insuffisant.")
}

fn text(body: &Value, key: &str) -> Option<String> {
    body.get(key).and_then(Value::as_str).map(|s| s.trim().to_string())
}

fn required(body: &Value, key: &str) -> ApiResult<String> {
    text(body, key).filter(|s| !s.is_empty()).ok_or_else(|| bad(format!("{key} requis.")))
}

/// An optional scope part (`null`, absent or empty: any).
fn scope(body: &Value, key: &str) -> ApiResult<String> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) if s.len() <= 512 => Ok(s.trim().to_string()),
        _ => Err(bad(format!("{key} : chaîne attendue."))),
    }
}

/// Mirrors the driver list of `DbDriver::is_sql` without the engine.
fn is_sql_driver(driver: &str) -> bool {
    !matches!(driver, "mongodb" | "redis" | "http")
}

/// The target group and connection, checked: the group exists and is not the
/// administrators (who have everything), the user may grant on the connection.
fn check_target(c: &Conn, user: &AuthUser, group: &str, connection: &str) -> SqlResult<Result<String, ApiError>> {
    let kind = c.query_opt("SELECT kind FROM groups WHERE id = ?", params![group], |s| s.read::<String, _>(0))?;
    match kind.as_deref() {
        None => return Ok(Err(ApiError::new(404, "Groupe introuvable."))),
        Some("admin") => return Ok(Err(bad("Les administrateurs ont déjà tous les droits."))),
        _ => {}
    }
    let access = decide::connection_access(c, connection, &user.principal)?;
    if !access.as_ref().is_some_and(ConnectionAccess::can_grant) {
        return Ok(Err(ApiError::new(404, "Connexion introuvable.")));
    }
    let driver = c.query_opt("SELECT driver FROM connections WHERE id = ?", params![connection], |s| s.read::<String, _>(0))?;
    Ok(Ok(driver.unwrap_or_default()))
}

fn finer_rules_allowed(driver: &str) -> Result<(), ApiError> {
    if is_sql_driver(driver) {
        Ok(())
    } else {
        Err(bad("Ce type de connexion n'accepte que des droits sur la connexion entière."))
    }
}

// ── GET /permissions ─────────────────────────────

/// The matrix of the admin screen, limited to the connections the user may grant on.
async fn overview(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    let out = state
        .db
        .call(move |c| {
            let principal = &user.principal;
            let mut connections = Vec::new();
            let candidates = c.query_all(
                "SELECT id, name, driver, created_by FROM connections ORDER BY name",
                &[],
                |s| Ok((s.read::<String, _>(0)?, s.read::<String, _>(1)?, s.read::<String, _>(2)?, s.read::<String, _>(3)?)),
            )?;
            for (id, name, driver, owner) in candidates {
                let grantable = owner == principal.id
                    || (principal.has(decide::MANAGE_PERMISSIONS)
                        && decide::connection_access(c, &id, principal)?.is_some_and(|a| a.can_grant() && a.visible()));
                if grantable {
                    connections.push(json!({ "id": id, "name": name, "driver": driver, "isSql": is_sql_driver(&driver) }));
                }
            }
            let ids: Vec<SqlValue> = connections.iter().map(|c| SqlValue::from(c["id"].as_str().unwrap_or_default())).collect();
            let groups = c.query_all(
                "SELECT g.id, g.name, g.description, g.color, g.kind, (SELECT count(*) FROM user_groups ug WHERE ug.group_id = g.id) \
                 FROM groups g ORDER BY CASE g.kind WHEN 'admin' THEN 0 WHEN 'all' THEN 1 ELSE 2 END, g.name",
                &[],
                |s| {
                    Ok(json!({
                        "id": s.read::<String, _>(0)?,
                        "name": s.read::<String, _>(1)?,
                        "description": s.read::<Option<String>, _>(2)?,
                        "color": s.read::<Option<String>, _>(3)?,
                        "kind": s.read::<String, _>(4)?,
                        "memberCount": s.read::<i64, _>(5)?,
                    }))
                },
            )?;
            let rights = if principal.has(decide::MANAGE_PERMISSIONS) {
                c.query_all("SELECT group_id, right_name FROM admin_rights ORDER BY group_id, right_name", &[], |s| {
                    Ok(json!({ "group": s.read::<String, _>(0)?, "right": s.read::<String, _>(1)? }))
                })?
            } else {
                vec![]
            };
            let (data, columns, rows) = if ids.is_empty() {
                (vec![], vec![], vec![])
            } else {
                let marks = vec!["?"; ids.len()].join(", ");
                let data = c.query_all(
                    &format!(
                        "SELECT group_id, connection_id, database_name, schema_name, table_name, access FROM data_permissions \
                         WHERE connection_id IN ({marks}) ORDER BY connection_id, group_id, database_name, schema_name, table_name"
                    ),
                    &ids,
                    |s| {
                        Ok(json!({
                            "group": s.read::<String, _>(0)?,
                            "connection": s.read::<String, _>(1)?,
                            "database": nullable(s.read::<String, _>(2)?),
                            "schema": nullable(s.read::<String, _>(3)?),
                            "table": nullable(s.read::<String, _>(4)?),
                            "access": s.read::<String, _>(5)?,
                        }))
                    },
                )?;
                let columns = c.query_all(
                    &format!(
                        "SELECT group_id, connection_id, database_name, schema_name, table_name, column_name, access, mask \
                         FROM column_permissions WHERE connection_id IN ({marks}) \
                         ORDER BY connection_id, group_id, database_name, schema_name, table_name, column_name"
                    ),
                    &ids,
                    |s| {
                        Ok(json!({
                            "group": s.read::<String, _>(0)?,
                            "connection": s.read::<String, _>(1)?,
                            "database": nullable(s.read::<String, _>(2)?),
                            "schema": nullable(s.read::<String, _>(3)?),
                            "table": s.read::<String, _>(4)?,
                            "column": s.read::<String, _>(5)?,
                            "access": s.read::<String, _>(6)?,
                            "mask": s.read::<Option<String>, _>(7)?,
                        }))
                    },
                )?;
                let rows = c.query_all(
                    &format!(
                        "SELECT id, group_id, connection_id, database_name, schema_name, table_name, match, conditions, description \
                         FROM row_policies WHERE connection_id IN ({marks}) \
                         ORDER BY connection_id, group_id, database_name, schema_name, table_name"
                    ),
                    &ids,
                    |s| {
                        Ok(json!({
                            "id": s.read::<String, _>(0)?,
                            "group": s.read::<String, _>(1)?,
                            "connection": s.read::<String, _>(2)?,
                            "database": nullable(s.read::<String, _>(3)?),
                            "schema": nullable(s.read::<String, _>(4)?),
                            "table": s.read::<String, _>(5)?,
                            "match": s.read::<String, _>(6)?,
                            "conditions": decide::conditions_json(&decide::parse_conditions(&s.read::<String, _>(7)?)),
                            "description": s.read::<Option<String>, _>(8)?,
                        }))
                    },
                )?;
                (data, columns, rows)
            };
            let mut attributes = vec!["id".to_string(), "email".to_string(), "name".to_string()];
            for key in c.query_all("SELECT DISTINCT key FROM user_attributes ORDER BY key", &[], |s| s.read::<String, _>(0))? {
                if !attributes.contains(&key) {
                    attributes.push(key);
                }
            }
            Ok(json!({
                "groups": groups,
                "connections": connections,
                "rights": rights,
                "data": data,
                "columns": columns,
                "rows": rows,
                "attributes": attributes,
                "rightNames": decide::RIGHTS,
                "accessLevels": Access::NAMES,
                "rowOperators": decide::ROW_OPS,
            }))
        })
        .await?;
    Ok(Json(out))
}

fn nullable(s: String) -> Value {
    if s.is_empty() {
        Value::Null
    } else {
        Value::String(s)
    }
}

// ── PUT /permissions/data ────────────────────────

/// `{ group, connection, database?, schema?, table?, access }`: `inherit` removes
/// the grant; `none` on the whole connection also clears the finer rules.
async fn data_put(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let group = required(&body, "group")?;
    let connection = required(&body, "connection")?;
    let (database, schema, table) = (scope(&body, "database")?, scope(&body, "schema")?, scope(&body, "table")?);
    let access = required(&body, "access")?;
    if access != "inherit" && Access::parse(&access).is_none() {
        return Err(bad("access : none, restricted, read, write, ddl ou inherit attendu."));
    }
    let whole = database.is_empty() && schema.is_empty() && table.is_empty();
    state
        .db
        .call(move |c| {
            let driver = match check_target(c, &user, &group, &connection)? {
                Ok(d) => d,
                Err(e) => return Ok(Err(e)),
            };
            if (!whole || access == "restricted") && !is_sql_driver(&driver) {
                return Ok(finer_rules_allowed(&driver));
            }
            c.transaction(|tx| {
                tx.execute(
                    "DELETE FROM data_permissions WHERE group_id = ? AND connection_id = ? \
                     AND database_name = ? AND schema_name = ? AND table_name = ?",
                    params![group.as_str(), connection.as_str(), database.as_str(), schema.as_str(), table.as_str()],
                )?;
                if access != "inherit" {
                    tx.execute(
                        "INSERT INTO data_permissions (id, group_id, connection_id, database_name, schema_name, table_name, access, updated_at) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                        params![
                            uuid::Uuid::new_v4().to_string(),
                            group.as_str(),
                            connection.as_str(),
                            database.as_str(),
                            schema.as_str(),
                            table.as_str(),
                            access.as_str(),
                            time::now_iso()
                        ],
                    )?;
                }
                if access == "none" && whole {
                    tx.execute(
                        "DELETE FROM data_permissions WHERE group_id = ? AND connection_id = ? \
                         AND (database_name <> '' OR schema_name <> '' OR table_name <> '')",
                        params![group.as_str(), connection.as_str()],
                    )?;
                    for t in ["column_permissions", "row_policies"] {
                        tx.execute(
                            &format!("DELETE FROM {t} WHERE group_id = ? AND connection_id = ?"),
                            params![group.as_str(), connection.as_str()],
                        )?;
                    }
                }
                Ok(())
            })?;
            Ok(Ok(()))
        })
        .await??;
    Ok(Json(json!({ "success": true })).into_response())
}

// ── PUT /permissions/column ──────────────────────

/// `{ group, connection, database?, schema?, table, column, access, mask? }`:
/// `hidden` or `masked` (`mask`, an SQL expression, `'****'` by default);
/// `read` or `inherit` removes the rule. Applies under `restricted` access.
async fn column_put(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let group = required(&body, "group")?;
    let connection = required(&body, "connection")?;
    let (database, schema) = (scope(&body, "database")?, scope(&body, "schema")?);
    let table = required(&body, "table")?;
    let column = required(&body, "column")?;
    let access = required(&body, "access")?;
    if !["hidden", "masked", "read", "inherit"].contains(&access.as_str()) {
        return Err(bad("access : hidden, masked, read ou inherit attendu."));
    }
    let mask = text(&body, "mask").filter(|m| !m.is_empty() && access == "masked");
    if let Some(m) = &mask {
        if m.len() > 500 || m.contains(';') || m.contains("--") || m.contains("/*") {
            return Err(bad("Expression de masque invalide."));
        }
    }
    state
        .db
        .call(move |c| {
            let driver = match check_target(c, &user, &group, &connection)? {
                Ok(d) => d,
                Err(e) => return Ok(Err(e)),
            };
            if let Err(e) = finer_rules_allowed(&driver) {
                return Ok(Err(e));
            }
            c.execute(
                "DELETE FROM column_permissions WHERE group_id = ? AND connection_id = ? AND database_name = ? \
                 AND schema_name = ? AND table_name = ? AND column_name = ?",
                params![group.as_str(), connection.as_str(), database.as_str(), schema.as_str(), table.as_str(), column.as_str()],
            )?;
            if access == "hidden" || access == "masked" {
                c.execute(
                    "INSERT INTO column_permissions (id, group_id, connection_id, database_name, schema_name, table_name, column_name, access, mask, updated_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![
                        uuid::Uuid::new_v4().to_string(),
                        group.as_str(),
                        connection.as_str(),
                        database.as_str(),
                        schema.as_str(),
                        table.as_str(),
                        column.as_str(),
                        access.as_str(),
                        mask,
                        time::now_iso()
                    ],
                )?;
            }
            Ok(Ok(()))
        })
        .await??;
    Ok(Json(json!({ "success": true })).into_response())
}

// ── PUT /permissions/rows ────────────────────────

/// `{ group, connection, database?, schema?, table, match, conditions, description? }`:
/// the group's row policy on the table (one per table, replaced).
async fn rows_put(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let group = required(&body, "group")?;
    let connection = required(&body, "connection")?;
    let (database, schema) = (scope(&body, "database")?, scope(&body, "schema")?);
    let table = required(&body, "table")?;
    let matching = text(&body, "match").unwrap_or_else(|| "all".into());
    if matching != "all" && matching != "any" {
        return Err(bad("match : all ou any attendu."));
    }
    let description = text(&body, "description").filter(|d| !d.is_empty());
    let Some(items) = body.get("conditions").and_then(Value::as_array) else {
        return Err(bad("conditions : tableau attendu."));
    };
    if items.len() > 50 {
        return Err(bad("conditions : 50 au plus."));
    }
    let mut conditions = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let column = text(item, "column").filter(|c| !c.is_empty()).ok_or_else(|| bad(format!("conditions[{i}].column requis.")))?;
        let op = text(item, "op").unwrap_or_default();
        if !decide::ROW_OPS.contains(&op.as_str()) {
            return Err(bad(format!("conditions[{i}].op : {} attendu.", decide::ROW_OPS.join(", "))));
        }
        let values = match item.get("values") {
            None | Some(Value::Null) => vec![],
            Some(Value::Array(a)) if a.iter().all(|v| v.is_string() || v.is_number() || v.is_boolean()) => a.clone(),
            _ => return Err(bad(format!("conditions[{i}].values : tableau de valeurs attendu."))),
        };
        if values.is_empty() && op != "empty" && op != "not_empty" {
            return Err(bad(format!("conditions[{i}].values : au moins une valeur.")));
        }
        conditions.push(json!({ "column": column, "op": op, "values": values }));
    }
    let conditions = Value::Array(conditions);
    let policy = state
        .db
        .call(move |c| {
            let driver = match check_target(c, &user, &group, &connection)? {
                Ok(d) => d,
                Err(e) => return Ok(Err(e)),
            };
            if let Err(e) = finer_rules_allowed(&driver) {
                return Ok(Err(e));
            }
            let id = uuid::Uuid::new_v4().to_string();
            c.transaction(|tx| {
                tx.execute(
                    "DELETE FROM row_policies WHERE group_id = ? AND connection_id = ? AND database_name = ? \
                     AND schema_name = ? AND table_name = ?",
                    params![group.as_str(), connection.as_str(), database.as_str(), schema.as_str(), table.as_str()],
                )?;
                tx.execute(
                    "INSERT INTO row_policies (id, group_id, connection_id, database_name, schema_name, table_name, match, conditions, description, updated_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![
                        id.as_str(),
                        group.as_str(),
                        connection.as_str(),
                        database.as_str(),
                        schema.as_str(),
                        table.as_str(),
                        matching.as_str(),
                        conditions.to_string(),
                        description.clone(),
                        time::now_iso()
                    ],
                )
            })?;
            Ok(Ok(json!({
                "id": id,
                "group": group,
                "connection": connection,
                "database": nullable(database),
                "schema": nullable(schema),
                "table": table,
                "match": matching,
                "conditions": conditions,
                "description": description,
            })))
        })
        .await??;
    Ok(Json(json!({ "policy": policy })).into_response())
}

async fn rows_delete(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    state
        .db
        .call(move |c| {
            let Some((group, connection)) = c.query_opt(
                "SELECT group_id, connection_id FROM row_policies WHERE id = ?",
                params![id.as_str()],
                |s| Ok((s.read::<String, _>(0)?, s.read::<String, _>(1)?)),
            )?
            else {
                return Ok(Err(ApiError::new(404, "Règle introuvable.")));
            };
            if let Err(e) = check_target(c, &user, &group, &connection)? {
                return Ok(Err(e));
            }
            c.execute("DELETE FROM row_policies WHERE id = ?", params![id.as_str()])?;
            Ok(Ok(()))
        })
        .await??;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ── PUT /permissions/admin ───────────────────────

/// `{ group, right, on }`: an admin right given to (or taken from) a group.
async fn admin_put(State(state): State<AppState>, user: AuthUser, JsonBody(body): JsonBody) -> ApiResult<Response> {
    user.require(decide::MANAGE_PERMISSIONS)?;
    let group = required(&body, "group")?;
    let right = required(&body, "right")?;
    if !decide::RIGHTS.contains(&right.as_str()) {
        return Err(bad(format!("right : {} attendu.", decide::RIGHTS.join(", "))));
    }
    let Some(on) = body.get("on").and_then(Value::as_bool) else {
        return Err(bad("on : booléen attendu."));
    };
    // Who could hand out rights they lack would be an administrator in all but name.
    if !user.is_admin() && [decide::MANAGE_PERMISSIONS, decide::MANAGE_USERS].contains(&right.as_str()) {
        return Err(forbidden());
    }
    state
        .db
        .call(move |c| {
            match c.query_opt("SELECT kind FROM groups WHERE id = ?", params![group.as_str()], |s| s.read::<String, _>(0))?.as_deref() {
                None => return Ok(Err(ApiError::new(404, "Groupe introuvable."))),
                Some("admin") => return Ok(Err(bad("Les administrateurs ont déjà tous les droits."))),
                _ => {}
            }
            if on {
                c.execute(
                    "INSERT INTO admin_rights (group_id, right_name) VALUES (?, ?) ON CONFLICT DO NOTHING",
                    params![group.as_str(), right.as_str()],
                )?;
            } else {
                c.execute("DELETE FROM admin_rights WHERE group_id = ? AND right_name = ?", params![group.as_str(), right.as_str()])?;
            }
            Ok(Ok(()))
        })
        .await??;
    Ok(Json(json!({ "success": true })).into_response())
}

// ── /admin/users/:id/attributes ──────────────────

const RESERVED: &[&str] = &["id", "email", "name"];

async fn attributes_get(_: UserManager, State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let attrs = state
        .db
        .call(move |c| {
            if c.query_opt("SELECT 1 FROM users WHERE id = ?", params![id.as_str()], |_| Ok(()))?.is_none() {
                return Ok(None);
            }
            let rows = c.query_all("SELECT key, value, source FROM user_attributes WHERE user_id = ? ORDER BY key", params![id], |s| {
                Ok(json!({ "key": s.read::<String, _>(0)?, "value": s.read::<String, _>(1)?, "source": s.read::<String, _>(2)? }))
            })?;
            Ok(Some(rows))
        })
        .await?;
    match attrs {
        Some(a) => Ok(Json(json!({ "attributes": a })).into_response()),
        None => Err(ApiError::new(404, "Utilisateur introuvable.")),
    }
}

/// `{ attributes: { key: value } }`: replaces the user's manual attributes.
async fn attributes_put(_: UserManager, State(state): State<AppState>, Path(id): Path<String>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let Some(map) = body.get("attributes").and_then(Value::as_object) else {
        return Err(bad("attributes : objet attendu."));
    };
    let key_ok = |k: &str| {
        !k.is_empty() && k.len() <= 64 && k.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let mut attrs = BTreeMap::new();
    for (k, v) in map {
        if !key_ok(k) || RESERVED.contains(&k.as_str()) {
            return Err(bad(format!("Attribut invalide : {k}.")));
        }
        let value = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            _ => return Err(bad(format!("Attribut {k} : valeur texte attendue."))),
        };
        if value.len() > 1000 {
            return Err(bad(format!("Attribut {k} : 1000 caractères au plus.")));
        }
        attrs.insert(k.clone(), value);
    }
    let found = state
        .db
        .call(move |c| {
            if c.query_opt("SELECT 1 FROM users WHERE id = ?", params![id.as_str()], |_| Ok(()))?.is_none() {
                return Ok(false);
            }
            c.transaction(|tx| {
                tx.execute("DELETE FROM user_attributes WHERE user_id = ? AND source = 'manual'", params![id.as_str()])?;
                for (k, v) in &attrs {
                    tx.execute(
                        "INSERT INTO user_attributes (user_id, key, value, source) VALUES (?, ?, ?, 'manual') \
                         ON CONFLICT (user_id, key) DO UPDATE SET value = excluded.value, source = 'manual'",
                        params![id.as_str(), k.as_str(), v.as_str()],
                    )?;
                }
                Ok(())
            })?;
            Ok(true)
        })
        .await?;
    if !found {
        return Err(ApiError::new(404, "Utilisateur introuvable."));
    }
    Ok(Json(json!({ "success": true })).into_response())
}
