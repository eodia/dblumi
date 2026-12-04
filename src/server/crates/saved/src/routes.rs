//! `routes/saved-queries.ts`: every endpoint under `/api/v1/saved-queries`,
//! all behind authentication.

use axum::{
    extract::{Path, RawQuery, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use dblumi_base::{auth::AuthUser, db::Value as SqlValue, error::ApiResult, validate::JsonBody, ApiError, AppState};
use serde_json::{json, Value};

use crate::{
    service::{self, NewSavedQuery, SavedQueryUpdate, NOT_FOUND},
    validate::{path, Field, Presence, Str, Zod},
};

fn not_found_error() -> ApiError {
    ApiError::new(404, NOT_FOUND)
}

/// A route matched with another method: Hono went on, after its auth
/// middleware, to the web app and then to its `404 Not Found`.
pub async fn not_found(_user: AuthUser) -> Response {
    (StatusCode::NOT_FOUND, "404 Not Found").into_response()
}

/// `c.req.query(name)`: the first value.
fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    url::form_urlencoded::parse(query?.as_bytes()).find(|(k, _)| k == name).map(|(_, v)| v.into_owned())
}

/// JavaScript's `Number(string)`.
pub fn js_number(raw: &str) -> f64 {
    let s = raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if s.is_empty() {
        return 0.0;
    }
    let radix = match s.get(..2) {
        Some("0x" | "0X") => 16,
        Some("0o" | "0O") => 8,
        Some("0b" | "0B") => 2,
        _ => 10,
    };
    if radix != 10 {
        let digits = &s[2..];
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
            return f64::NAN;
        }
        return digits.chars().fold(0.0, |n, c| n * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0)));
    }
    let (sign, unsigned) = match s.as_bytes()[0] {
        b'+' => (1.0, &s[1..]),
        b'-' => (-1.0, &s[1..]),
        _ => (1.0, s),
    };
    if unsigned == "Infinity" {
        return sign * f64::INFINITY;
    }
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(i) => (&unsigned[..i], Some(&unsigned[i + 1..])),
        None => (unsigned, None),
    };
    let mut parts = mantissa.splitn(2, '.');
    let int = parts.next().unwrap_or("");
    let frac = parts.next().unwrap_or("");
    let digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && digits(e)
    });
    if (int.is_empty() && frac.is_empty()) || !digits(int) || !digits(frac) || !exponent_ok {
        return f64::NAN;
    }
    sign * unsigned.parse::<f64>().unwrap_or(f64::NAN)
}

/// `Math.min(Number(raw ?? '50'), 100)`, given to SQL as `limit + 1`: libsql
/// refuses what is not an integer.
pub fn parse_limit(raw: Option<&str>) -> ApiResult<i64> {
    let limit = js_number(raw.unwrap_or("50"));
    let limit = if limit.is_nan() { limit } else { limit.min(100.0) };
    if !limit.is_finite() || limit.fract() != 0.0 || limit < -9.0e15 {
        return Err(ApiError::internal(format!("invalid limit {limit}")));
    }
    Ok(limit as i64)
}

struct QueryBody {
    name: Field<String>,
    sql: Field<String>,
    description: Field<String>,
    connection_id: Field<String>,
    database: Field<String>,
    folder: Field<String>,
    sort_order: Field<SqlValue>,
}

/// `CreateSchema`, or `CreateSchema.partial()` for an update.
fn parse_query_body(body: &Value, partial: bool) -> ApiResult<QueryBody> {
    let mut z = Zod::default();
    let Some(obj) = z.object(body, &[]) else { return Err(z.error()) };
    let required = if partial { Presence::Optional } else { Presence::Required };
    let name = z.string(obj.get("name"), path("name"), Str { min: Some(1), max: Some(200), uuid: false }, required);
    let sql = z.string(obj.get("sql"), path("sql"), Str { min: Some(1), max: Some(100_000), uuid: false }, required);
    let description = z.string(obj.get("description"), path("description"), Str { max: Some(1000), ..Str::default() }, Presence::Optional);
    let connection_id =
        z.string(obj.get("connectionId"), path("connectionId"), Str { uuid: true, ..Str::default() }, Presence::Optional);
    let database =
        z.string(obj.get("database"), path("database"), Str { max: Some(255), ..Str::default() }, Presence::NullableOptional);
    let folder = z.string(obj.get("folder"), path("folder"), Str { max: Some(100), ..Str::default() }, Presence::NullableOptional);
    let sort_order = z.int(obj.get("sortOrder"), path("sortOrder"), Presence::NullableOptional);
    z.finish()?;
    Ok(QueryBody {
        name: name.unwrap_or(Field::Absent),
        sql: sql.unwrap_or(Field::Absent),
        description: description.unwrap_or(Field::Absent),
        connection_id: connection_id.unwrap_or(Field::Absent),
        database: database.unwrap_or(Field::Absent),
        folder: folder.unwrap_or(Field::Absent),
        sort_order: sort_order.unwrap_or(Field::Absent),
    })
}

fn value<T>(f: Field<T>) -> Option<T> {
    match f {
        Field::Val(v) => Some(v),
        Field::Absent | Field::Null => None,
    }
}

/// A key given, possibly `null`.
fn present<T>(f: Field<T>) -> Option<Field<T>> {
    match f {
        Field::Absent => None,
        f => Some(f),
    }
}

pub async fn list(user: AuthUser, State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let list = state.db.call(move |c| service::list(c, &user.id)).await?;
    Ok(Json(json!({ "savedQueries": list })))
}

pub async fn get_one(user: AuthUser, State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let row = state.db.call(move |c| service::find_owned(c, &id, &user.id)).await?.ok_or_else(not_found_error)?;
    Ok(Json(json!({ "savedQuery": service::view(&row, None, None, None, None) })))
}

pub async fn create(user: AuthUser, State(state): State<AppState>, JsonBody(body): JsonBody) -> ApiResult<Response> {
    let body = parse_query_body(&body, false)?;
    let data = NewSavedQuery {
        name: value(body.name).unwrap_or_default(),
        sql: value(body.sql).unwrap_or_default(),
        description: value(body.description),
        connection_id: value(body.connection_id),
        database: value(body.database),
        folder: value(body.folder),
        sort_order: value(body.sort_order).unwrap_or(SqlValue::Null),
    };
    let row = state
        .db
        .call(move |c| service::create(c, data, &user.id))
        .await?
        .ok_or_else(|| ApiError::internal("saved query not found after insert"))?;
    Ok((StatusCode::CREATED, Json(json!({ "savedQuery": service::view(&row, None, None, None, None) })))
        .into_response())
}

pub async fn update(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let body = parse_query_body(&body, true)?;
    let data = SavedQueryUpdate {
        name: value(body.name),
        sql: value(body.sql),
        description: value(body.description),
        connection_id: value(body.connection_id),
        database: present(body.database),
        folder: present(body.folder),
        sort_order: present(body.sort_order),
    };
    let view = state.db.call(move |c| service::update(c, &id, data, &user.id)).await?.ok_or_else(not_found_error)?;
    Ok(Json(json!({ "savedQuery": view })))
}

pub async fn delete(user: AuthUser, State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    let deleted = state
        .db
        .call(move |c| {
            if service::find_owned(c, &id, &user.id)?.is_none() {
                return Ok(false);
            }
            service::delete(c, &id, &user.id)?;
            Ok(true)
        })
        .await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(not_found_error())
    }
}

// `/reorder` answers the `/:id` routes for the other methods, as in Hono.
pub async fn get_reorder(user: AuthUser, state: State<AppState>) -> ApiResult<Json<Value>> {
    get_one(user, state, Path("reorder".into())).await
}

pub async fn update_reorder(user: AuthUser, state: State<AppState>, body: JsonBody) -> ApiResult<Json<Value>> {
    update(user, state, Path("reorder".into()), body).await
}

pub async fn delete_reorder(user: AuthUser, state: State<AppState>) -> ApiResult<StatusCode> {
    delete(user, state, Path("reorder".into())).await
}

pub async fn reorder(user: AuthUser, State(state): State<AppState>, JsonBody(body): JsonBody) -> ApiResult<StatusCode> {
    let mut z = Zod::default();
    let Some(obj) = z.object(&body, &[]) else { return Err(z.error()) };
    let items = z.object_array(obj.get("items"), path("items"), |z, item, p| {
        let id = z.string(item.get("id"), [p.clone(), path("id")].concat(), Str { uuid: true, ..Str::default() }, Presence::Required);
        let sort_order = z.int(item.get("sortOrder"), [p, path("sortOrder")].concat(), Presence::Required);
        match (id?, sort_order?) {
            (Field::Val(id), Field::Val(order)) => Some((id, order)),
            _ => None,
        }
    });
    z.finish()?;
    let items = items.unwrap_or_default();
    state.db.call(move |c| service::reorder(c, &items, &user.id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn get_shares(user: AuthUser, State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let shares = state
        .db
        .call(move |c| match service::find_owned(c, &id, &user.id)? {
            Some(_) => service::shares(c, &id).map(Some),
            None => Ok(None),
        })
        .await?
        .ok_or_else(not_found_error)?;
    Ok(Json(shares))
}

pub async fn put_shares(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    JsonBody(body): JsonBody,
) -> ApiResult<Json<Value>> {
    let mut z = Zod::default();
    let Some(obj) = z.object(&body, &[]) else { return Err(z.error()) };
    let group_ids = z.uuid_array(obj.get("groupIds"), path("groupIds"), false);
    let user_ids = z.uuid_array(obj.get("userIds"), path("userIds"), false);
    let collab_group_ids = z.uuid_array(obj.get("collabGroupIds"), path("collabGroupIds"), true);
    let collab_user_ids = z.uuid_array(obj.get("collabUserIds"), path("collabUserIds"), true);
    z.finish()?;
    let (group_ids, user_ids) = (group_ids.unwrap_or_default(), user_ids.unwrap_or_default());
    let (collab_group_ids, collab_user_ids) = (collab_group_ids.unwrap_or_default(), collab_user_ids.unwrap_or_default());

    let read_only_groups: Vec<String> = group_ids.into_iter().filter(|g| !collab_group_ids.contains(g)).collect();
    let read_only_users: Vec<String> = user_ids.into_iter().filter(|u| !collab_user_ids.contains(u)).collect();
    let entries = |read_only: &[String], collab: &[String]| -> Vec<(String, bool)> {
        read_only.iter().map(|i| (i.clone(), false)).chain(collab.iter().map(|i| (i.clone(), true))).collect()
    };
    let groups = entries(&read_only_groups, &collab_group_ids);
    let users = entries(&read_only_users, &collab_user_ids);

    let found = state
        .db
        .call(move |c| {
            if service::find_owned(c, &id, &user.id)?.is_none() {
                return Ok(false);
            }
            service::set_shares(c, &id, &groups, &users)?;
            Ok(true)
        })
        .await?;
    if !found {
        return Err(not_found_error());
    }
    Ok(Json(json!({
        "groupIds": read_only_groups,
        "userIds": read_only_users,
        "collabGroupIds": collab_group_ids,
        "collabUserIds": collab_user_ids,
    })))
}

pub async fn versions(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    let cursor = query_param(query.as_deref(), "cursor").filter(|c| !c.is_empty());
    let limit = parse_limit(query_param(query.as_deref(), "limit").as_deref());
    let result = state
        .db
        .call(move |c| {
            if service::find_owned(c, &id, &user.id)?.is_none() {
                return Ok(Err(not_found_error()));
            }
            let limit = match limit {
                Ok(limit) => limit,
                Err(e) => return Ok(Err(e)),
            };
            Ok(service::list_versions(c, &id, cursor.as_deref(), limit)?
                .ok_or_else(|| ApiError::internal("versions: a next page after an empty one")))
        })
        .await??;
    Ok(Json(result))
}

pub async fn update_label(
    user: AuthUser,
    State(state): State<AppState>,
    Path((id, version_id)): Path<(String, String)>,
    JsonBody(body): JsonBody,
) -> ApiResult<StatusCode> {
    let mut z = Zod::default();
    let Some(obj) = z.object(&body, &[]) else { return Err(z.error()) };
    let label = z.string(obj.get("label"), path("label"), Str { max: Some(200), ..Str::default() }, Presence::Nullable);
    z.finish()?;
    let label = label.and_then(value);
    let found = state
        .db
        .call(move |c| {
            if service::find_owned(c, &id, &user.id)?.is_none() {
                return Ok(false);
            }
            service::update_version_label(c, &version_id, &id, label)?;
            Ok(true)
        })
        .await?;
    if found {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(not_found_error())
    }
}

pub async fn messages(
    user: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    let before = query_param(query.as_deref(), "before").filter(|b| !b.is_empty());
    let limit = parse_limit(query_param(query.as_deref(), "limit").as_deref());
    let result = state
        .db
        .call(move |c| {
            // The owner, or a collaborator.
            let access = service::find_owned(c, &id, &user.id)?.is_some() || service::is_collaborator(c, &id, &user.id)?;
            if !access {
                return Ok(Err(not_found_error()));
            }
            let limit = match limit {
                Ok(limit) => limit,
                Err(e) => return Ok(Err(e)),
            };
            service::list_messages(c, &id, before.as_deref(), limit).map(Ok)
        })
        .await??;
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_strings_like_javascript_number() {
        for (raw, n) in [("", 0.0), ("  ", 0.0), (" 12 ", 12.0), ("1e2", 100.0), ("-3", -3.0), (".5", 0.5), ("5.", 5.0)] {
            assert_eq!(js_number(raw), n, "{raw:?}");
        }
        assert_eq!(js_number("0x1A"), 26.0);
        assert_eq!(js_number("0b101"), 5.0);
        assert_eq!(js_number("-Infinity"), f64::NEG_INFINITY);
        for raw in ["abc", "inf", "NaN", "1e", "-0x1", ".", "1_0", "infinity", "12px"] {
            assert!(js_number(raw).is_nan(), "{raw:?}");
        }
    }

    #[test]
    fn parses_limits_like_the_node_route() {
        assert_eq!(parse_limit(None).unwrap(), 50);
        assert_eq!(parse_limit(Some("500")).unwrap(), 100);
        assert_eq!(parse_limit(Some("Infinity")).unwrap(), 100);
        assert_eq!(parse_limit(Some("")).unwrap(), 0);
        assert_eq!(parse_limit(Some("-2")).unwrap(), -2);
        assert!(parse_limit(Some("abc")).is_err());
        assert!(parse_limit(Some("2.5")).is_err());
        assert!(parse_limit(Some("-Infinity")).is_err());
    }
}
