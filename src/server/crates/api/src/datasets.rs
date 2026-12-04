//! `{BASE}/datasets`: the datasets of a collection ("jeux de données"), one
//! run iteration per row, each column a variable.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use dblumi_base::{
    auth::AuthUser,
    db::{Conn, SqlResult, Statement},
    params,
    time::now_iso,
    validate::JsonBody,
    ApiError, AppState,
};
use serde_json::{json, Value};

use crate::{routes::open, spec};

type ApiResult<T> = Result<T, ApiError>;

pub const MAX_COLUMNS: usize = 200;
pub const MAX_ROWS: usize = 10_000;
/// The JSON of the columns and rows, at most.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Dataset {
    pub id: String,
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub updated_at: String,
}

impl Dataset {
    pub fn to_json(&self) -> Value {
        json!({ "id": self.id, "name": self.name, "columns": self.columns, "rows": self.rows, "updatedAt": self.updated_at })
    }

    /// The variables of row `index`.
    pub fn row_vars(&self, index: usize) -> Vec<(String, String)> {
        let row = self.rows.get(index).map(Vec::as_slice).unwrap_or(&[]);
        self.columns.iter().enumerate().map(|(i, c)| (c.clone(), row.get(i).cloned().unwrap_or_default())).collect()
    }
}

fn read_dataset(s: &Statement) -> SqlResult<Dataset> {
    Ok(Dataset {
        id: s.read(0)?,
        name: s.read(1)?,
        columns: serde_json::from_str(&s.read::<String, _>(2)?).unwrap_or_default(),
        rows: serde_json::from_str(&s.read::<String, _>(3)?).unwrap_or_default(),
        updated_at: s.read(4)?,
    })
}

const SELECT: &str = r#"SELECT id, name, "columns", "rows", updated_at FROM api_datasets"#;

pub fn get(c: &Conn, cid: &str, id: &str) -> SqlResult<Option<Dataset>> {
    c.query_opt(
        &format!("{SELECT} WHERE connection_id = ? AND id = ?"),
        params![cid, id],
        read_dataset,
    )
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(400, message)
}

fn not_found() -> ApiError {
    ApiError::new(404, "Jeu de données introuvable.")
}

/// A cell: strings as they are, numbers and booleans as text, `null` empty.
fn cell(v: &Value) -> ApiResult<String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Null => Ok(String::new()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err(bad("rows : chaque cellule doit être une chaîne.")),
    }
}

pub fn parse_columns(v: &Value) -> ApiResult<Vec<String>> {
    let list = v.as_array().ok_or_else(|| bad("columns : tableau de noms attendu."))?;
    if list.len() > MAX_COLUMNS {
        return Err(bad(format!("Un jeu de données compte au plus {MAX_COLUMNS} colonnes.")));
    }
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for c in list {
        let name = c.as_str().map(str::trim).unwrap_or("");
        if name.is_empty() {
            return Err(bad("columns : chaque colonne doit avoir un nom."));
        }
        if name.chars().count() > 200 {
            return Err(bad("columns : un nom de colonne ne doit pas dépasser 200 caractères."));
        }
        if out.iter().any(|o| o == name) {
            return Err(bad(format!("columns : la colonne « {name} » est en double.")));
        }
        out.push(name.to_string());
    }
    Ok(out)
}

pub fn parse_rows(v: &Value, width: usize) -> ApiResult<Vec<Vec<String>>> {
    let list = v.as_array().ok_or_else(|| bad("rows : tableau de lignes attendu."))?;
    if list.len() > MAX_ROWS {
        return Err(bad(format!("Un jeu de données compte au plus {MAX_ROWS} lignes.")));
    }
    list.iter()
        .enumerate()
        .map(|(i, r)| {
            let cells = r.as_array().ok_or_else(|| bad(format!("rows : la ligne {} doit être un tableau.", i + 1)))?;
            if cells.len() != width {
                return Err(bad(format!("rows : la ligne {} doit compter {width} cellule(s), une par colonne.", i + 1)));
            }
            cells.iter().map(cell).collect()
        })
        .collect()
}

fn check_size(columns: &[String], rows: &[Vec<String>]) -> ApiResult<()> {
    let size = serde_json::to_string(columns).map(|s| s.len()).unwrap_or(0) + serde_json::to_string(rows).map(|s| s.len()).unwrap_or(0);
    if size > MAX_BYTES {
        return Err(bad("Le jeu de données dépasse 5 Mo."));
    }
    Ok(())
}

fn summary(d: &Dataset) -> Value {
    json!({ "id": d.id, "name": d.name, "columns": d.columns, "rowCount": d.rows.len(), "updatedAt": d.updated_at })
}

pub async fn list(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    open(&state, &user, &id).await?;
    let all = state
        .db
        .call(move |c| {
            c.query_all(
                &format!("{SELECT} WHERE connection_id = ? ORDER BY name, id"),
                params![id],
                read_dataset,
            )
        })
        .await?;
    Ok(Json(all.iter().map(summary).collect::<Vec<_>>()).into_response())
}

pub async fn read(State(state): State<AppState>, user: AuthUser, Path((id, dataset_id)): Path<(String, String)>) -> ApiResult<Response> {
    open(&state, &user, &id).await?;
    match state.db.call(move |c| get(c, &id, &dataset_id)).await? {
        Some(d) => Ok(Json(d.to_json()).into_response()),
        None => Err(not_found()),
    }
}

pub async fn create(State(state): State<AppState>, user: AuthUser, Path(id): Path<String>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let name = spec::name(body.get("name")).map_err(bad)?;
    let columns = parse_columns(body.get("columns").unwrap_or(&json!([])))?;
    let rows = parse_rows(body.get("rows").unwrap_or(&json!([])), columns.len())?;
    check_size(&columns, &rows)?;
    let dataset = Dataset { id: uuid::Uuid::new_v4().to_string(), name, columns, rows, updated_at: now_iso() };
    let d = dataset.clone();
    let user_id = user.id.clone();
    state
        .db
        .call(move |c| {
            c.execute(
                r#"INSERT INTO api_datasets (id, connection_id, name, "columns", "rows", created_by, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)"#,
                params![
                    d.id.as_str(),
                    id,
                    d.name.as_str(),
                    serde_json::to_string(&d.columns).unwrap_or_default(),
                    serde_json::to_string(&d.rows).unwrap_or_default(),
                    user_id,
                    d.updated_at.as_str(),
                    d.updated_at.as_str()
                ],
            )
        })
        .await?;
    Ok((StatusCode::CREATED, Json(dataset.to_json())).into_response())
}

pub async fn update(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, dataset_id)): Path<(String, String)>,
    JsonBody(body): JsonBody,
) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let name = body.get("name").map(|n| spec::name(Some(n)).map_err(bad)).transpose()?;
    let columns = body.get("columns").map(parse_columns).transpose()?;
    let (cid, did) = (id.clone(), dataset_id.clone());
    let Some(mut dataset) = state.db.call(move |c| get(c, &cid, &did)).await? else {
        return Err(not_found());
    };
    if let Some(n) = name {
        dataset.name = n;
    }
    match (columns, body.get("rows")) {
        (columns, Some(rows)) => {
            if let Some(c) = columns {
                dataset.columns = c;
            }
            dataset.rows = parse_rows(rows, dataset.columns.len())?;
        }
        (Some(columns), None) => {
            if columns.len() != dataset.columns.len() {
                return Err(bad("rows : les lignes sont requises quand le nombre de colonnes change."));
            }
            dataset.columns = columns;
        }
        (None, None) => {}
    }
    check_size(&dataset.columns, &dataset.rows)?;
    dataset.updated_at = now_iso();
    let d = dataset.clone();
    state
        .db
        .call(move |c| {
            c.execute(
                r#"UPDATE api_datasets SET name = ?, "columns" = ?, "rows" = ?, updated_at = ? WHERE id = ? AND connection_id = ?"#,
                params![
                    d.name.as_str(),
                    serde_json::to_string(&d.columns).unwrap_or_default(),
                    serde_json::to_string(&d.rows).unwrap_or_default(),
                    d.updated_at.as_str(),
                    dataset_id,
                    id
                ],
            )
        })
        .await?;
    Ok(Json(dataset.to_json()).into_response())
}

pub async fn delete(State(state): State<AppState>, user: AuthUser, Path((id, dataset_id)): Path<(String, String)>) -> ApiResult<Response> {
    open(&state, &user, &id).await?.require_write()?;
    let n = state
        .db
        .call(move |c| c.execute("DELETE FROM api_datasets WHERE connection_id = ? AND id = ?", params![id, dataset_id]))
        .await?;
    if n == 0 {
        return Err(not_found());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_and_rows_are_checked() {
        assert_eq!(parse_columns(&json!([" a ", "b"])).unwrap(), ["a", "b"]);
        assert!(parse_columns(&json!(["a", "a"])).is_err());
        assert!(parse_columns(&json!(["a", ""])).is_err());
        assert!(parse_columns(&json!((0..=MAX_COLUMNS).map(|i| format!("c{i}")).collect::<Vec<_>>())).is_err());
        assert_eq!(parse_rows(&json!([["1", 2], [true, null]]), 2).unwrap(), [["1", "2"], ["true", ""]]);
        assert!(parse_rows(&json!([["1"]]), 2).is_err());
        assert!(parse_rows(&json!([[["x"], "y"]]), 2).is_err());
        let d = Dataset { id: "d".into(), name: "D".into(), columns: vec!["a".into(), "b".into()], rows: vec![vec!["1".into()]], updated_at: String::new() };
        assert_eq!(d.row_vars(0), [("a".to_string(), "1".to_string()), ("b".to_string(), String::new())]);
    }
}
