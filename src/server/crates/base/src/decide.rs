//! Who may do what: the groups of a user (the `admin` group has every right,
//! `all` implicitly holds everybody), their admin rights, and their access to
//! the data of a connection — per connection, database, schema or table, with
//! the column rules and row policies of a `restricted` access. Within a group
//! the most specific grant wins; across groups the most permissive one.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{json, Value};

use crate::db::{Conn, SqlResult, Value as SqlValue};
use crate::params;

pub const ADMIN_GROUP: &str = "grp-admin";
pub const ALL_GROUP: &str = "grp-all";

pub const CREATE_CONNECTIONS: &str = "create_connections";
pub const MANAGE_CONNECTIONS: &str = "manage_connections";
pub const MANAGE_USERS: &str = "manage_users";
pub const MANAGE_PERMISSIONS: &str = "manage_permissions";
pub const GENERATE_DATA: &str = "generate_data";

/// Every admin right, in display order.
pub const RIGHTS: &[&str] =
    &[CREATE_CONNECTIONS, MANAGE_CONNECTIONS, MANAGE_USERS, MANAGE_PERMISSIONS, GENERATE_DATA];

/// The operators of a row policy condition (`empty` / `not_empty` take no value).
pub const ROW_OPS: &[&str] = &["eq", "ne", "in", "not_in", "gt", "gte", "lt", "lte", "contains", "empty", "not_empty"];

/// Access to data, weakest first: `restricted` reads under the column rules and
/// row policies of the groups granting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Access {
    None,
    Restricted,
    Read,
    Write,
    Ddl,
}

impl Access {
    pub const NAMES: &'static [&'static str] = &["none", "restricted", "read", "write", "ddl"];

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "none" => Self::None,
            "restricted" => Self::Restricted,
            "read" => Self::Read,
            "write" => Self::Write,
            "ddl" => Self::Ddl,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Restricted => "restricted",
            Self::Read => "read",
            Self::Write => "write",
            Self::Ddl => "ddl",
        }
    }

    /// May read rows at all (`restricted` included).
    pub fn reads(self) -> bool {
        self >= Self::Restricted
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColumnAccess {
    Hidden,
    Masked,
    Read,
}

impl ColumnAccess {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "hidden" => Self::Hidden,
            "masked" => Self::Masked,
            "read" => Self::Read,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hidden => "hidden",
            Self::Masked => "masked",
            Self::Read => "read",
        }
    }
}

/// The user a request runs for, with what their groups give them.
#[derive(Debug, Clone, Default)]
pub struct Principal {
    pub id: String,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    /// Their groups, `all` included.
    pub groups: Vec<String>,
    pub rights: BTreeSet<String>,
}

impl Principal {
    pub fn has(&self, right: &str) -> bool {
        self.is_admin || self.rights.contains(right)
    }

    /// The rights to show: all of them for an administrator.
    pub fn effective_rights(&self) -> Vec<String> {
        RIGHTS.iter().filter(|r| self.has(r)).map(|r| r.to_string()).collect()
    }
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// The user's groups, rights and identity; `None` when the account is gone.
pub fn principal(c: &Conn, user_id: &str) -> SqlResult<Option<Principal>> {
    let Some((email, name)) = c.query_opt("SELECT email, name FROM users WHERE id = ?", params![user_id], |s| {
        Ok((s.read::<String, _>(0)?, s.read::<String, _>(1)?))
    })?
    else {
        return Ok(None);
    };
    let mut groups = vec![ALL_GROUP.to_string()];
    let mut is_admin = false;
    for (id, kind) in c.query_all(
        "SELECT g.id, g.kind FROM user_groups ug INNER JOIN groups g ON g.id = ug.group_id WHERE ug.user_id = ?",
        params![user_id],
        |s| Ok((s.read::<String, _>(0)?, s.read::<String, _>(1)?)),
    )? {
        is_admin |= kind == "admin";
        if !groups.contains(&id) {
            groups.push(id);
        }
    }
    let values: Vec<SqlValue> = groups.iter().map(|g| SqlValue::from(g.as_str())).collect();
    let rights = c
        .query_all(
            &format!("SELECT right_name FROM admin_rights WHERE group_id IN ({})", placeholders(groups.len())),
            &values,
            |s| s.read::<String, _>(0),
        )?
        .into_iter()
        .collect();
    Ok(Some(Principal { id: user_id.to_string(), email, name, is_admin, groups, rights }))
}

/// The attributes row policies may cite as `{{user.x}}`: `id`, `email`,
/// `name`, then the user's own (manual or from the identity provider).
pub fn attributes(c: &Conn, p: &Principal) -> SqlResult<HashMap<String, String>> {
    let mut out: HashMap<String, String> = c
        .query_all("SELECT key, value FROM user_attributes WHERE user_id = ?", params![p.id.as_str()], |s| {
            Ok((s.read::<String, _>(0)?, s.read::<String, _>(1)?))
        })?
        .into_iter()
        .collect();
    out.insert("id".into(), p.id.clone());
    out.insert("email".into(), p.email.clone());
    out.insert("name".into(), p.name.clone());
    Ok(out)
}

/// A data grant: empty `database` / `schema` / `table` mean "any".
#[derive(Debug, Clone)]
pub struct Grant {
    pub group_id: String,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub access: Access,
}

impl Grant {
    fn specificity(&self) -> u8 {
        (!self.table.is_empty() as u8) * 4 + (!self.schema.is_empty() as u8) * 2 + (!self.database.is_empty() as u8)
    }

    fn is_connection_level(&self) -> bool {
        self.database.is_empty() && self.schema.is_empty() && self.table.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct ColumnRule {
    pub group_id: String,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub column: String,
    pub access: ColumnAccess,
    pub mask: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RowCondition {
    pub column: String,
    pub op: String,
    pub values: Vec<Value>,
}

#[derive(Debug, Clone)]
pub struct RowPolicy {
    pub id: String,
    pub group_id: String,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub any: bool,
    pub conditions: Vec<RowCondition>,
}

pub fn parse_conditions(text: &str) -> Vec<RowCondition> {
    let parsed: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    parsed
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| RowCondition {
                    column: c.get("column").and_then(Value::as_str).unwrap_or_default().to_string(),
                    op: c.get("op").and_then(Value::as_str).unwrap_or_default().to_string(),
                    values: c.get("values").and_then(Value::as_array).cloned().unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn conditions_json(conditions: &[RowCondition]) -> Value {
    Value::Array(conditions.iter().map(|c| json!({ "column": c.column, "op": c.op, "values": c.values })).collect())
}

/// What one table gives a user: its level, and under `restricted` the
/// columns to hide or mask and the row policies (`None`: every row).
#[derive(Debug, Clone)]
pub struct TableAccess {
    pub level: Access,
    /// Lower-cased column → access and mask expression; absent columns read.
    pub columns: HashMap<String, (ColumnAccess, Option<String>)>,
    /// The policies of the restricted groups, any of which lets a row through.
    pub rows: Option<Vec<RowPolicy>>,
}

impl TableAccess {
    pub fn full(level: Access) -> Self {
        Self { level, columns: HashMap::new(), rows: None }
    }

    pub fn column(&self, name: &str) -> ColumnAccess {
        self.columns.get(&name.to_lowercase()).map(|(a, _)| *a).unwrap_or(ColumnAccess::Read)
    }

    /// Reads without rewriting: no hidden/masked column and every row.
    pub fn is_plain(&self) -> bool {
        self.level >= Access::Read || (self.columns.values().all(|(a, _)| *a == ColumnAccess::Read) && self.rows.is_none())
    }
}

/// Everything deciding a user's access to one connection.
#[derive(Debug, Clone, Default)]
pub struct ConnectionAccess {
    pub connection_id: String,
    pub principal: Principal,
    pub owner: bool,
    /// Shared directly with the user (`connection_users`).
    pub direct: bool,
    /// Shared at all (a non-`none` grant or a direct share): what administrators see.
    pub shared: bool,
    pub grants: Vec<Grant>,
    pub columns: Vec<ColumnRule>,
    pub rows: Vec<RowPolicy>,
    pub attributes: HashMap<String, String>,
}

fn eq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

fn scope_matches(want: &str, have: Option<&str>) -> bool {
    want.is_empty() || have.is_some_and(|h| eq(want, h))
}

impl ConnectionAccess {
    /// Owner, direct share, or administrator: the whole connection, as before permissions existed.
    pub fn full(&self) -> bool {
        self.owner || self.direct || (self.principal.is_admin && self.shared)
    }

    /// May see the connection at all.
    pub fn visible(&self) -> bool {
        self.full() || self.grants.iter().any(|g| g.access != Access::None)
    }

    /// Owner, administrator (any connection, as before), or holder of
    /// `manage_connections` on a connection they see.
    pub fn can_manage(&self) -> bool {
        self.owner || self.principal.is_admin || (self.principal.has(MANAGE_CONNECTIONS) && self.visible())
    }

    /// May change the permissions of this connection.
    pub fn can_grant(&self) -> bool {
        self.owner || self.principal.is_admin || (self.principal.has(MANAGE_PERMISSIONS) && self.visible())
    }

    /// The best connection-wide level across groups.
    pub fn connection_level(&self) -> Access {
        if self.full() {
            return Access::Ddl;
        }
        self.grants.iter().filter(|g| g.is_connection_level()).map(|g| g.access).max().unwrap_or(Access::None)
    }

    /// No grant at any scope lets the user write: the connection only reads.
    pub fn read_only(&self) -> bool {
        !self.full() && self.grants.iter().map(|g| g.access).max().unwrap_or(Access::None) < Access::Write
    }

    /// Nothing narrower than the connection, and DDL on it: the unchecked path.
    pub fn unrestricted(&self) -> bool {
        self.full()
            || (self.connection_level() == Access::Ddl
                && self.grants.iter().all(Grant::is_connection_level)
                && self.columns.is_empty()
                && self.rows.is_empty())
    }

    /// Grants narrower than the connection, or column/row rules, exist.
    pub fn has_finer_rules(&self) -> bool {
        !self.grants.iter().all(Grant::is_connection_level) || !self.columns.is_empty() || !self.rows.is_empty()
    }

    fn group_level(&self, group: &str, database: Option<&str>, schema: Option<&str>, table: Option<&str>) -> Access {
        self.grants
            .iter()
            .filter(|g| g.group_id == group)
            .filter(|g| {
                scope_matches(&g.database, database)
                    && scope_matches(&g.schema, schema)
                    && (g.table.is_empty() || table.is_some_and(|t| eq(&g.table, t)))
            })
            .max_by_key(|g| (g.specificity(), g.access))
            .map(|g| g.access)
            .unwrap_or(Access::None)
    }

    /// The access to one table (`schema` is `None` for drivers without schemas).
    pub fn table_access(&self, database: Option<&str>, schema: Option<&str>, table: &str) -> TableAccess {
        if self.full() {
            return TableAccess::full(Access::Ddl);
        }
        let levels: Vec<(&String, Access)> = self
            .principal
            .groups
            .iter()
            .map(|g| (g, self.group_level(g, database, schema, Some(table))))
            .collect();
        let level = levels.iter().map(|(_, a)| *a).max().unwrap_or(Access::None);
        if level != Access::Restricted {
            return TableAccess::full(level);
        }
        let restricted: Vec<&String> = levels.iter().filter(|(_, a)| *a == Access::Restricted).map(|(g, _)| *g).collect();
        let matches = |d: &str, s: &str, t: &str| scope_matches(d, database) && scope_matches(s, schema) && eq(t, table);

        // Per column, the most permissive rule across the restricted groups; a
        // group without a rule on a column reads it.
        let mut columns: HashMap<String, (ColumnAccess, Option<String>)> = HashMap::new();
        let mut names: BTreeSet<String> = BTreeSet::new();
        for r in self.columns.iter().filter(|r| matches(&r.database, &r.schema, &r.table)) {
            names.insert(r.column.to_lowercase());
        }
        for name in names {
            let mut best: Option<(ColumnAccess, Option<String>)> = None;
            for g in &restricted {
                let rule = self
                    .columns
                    .iter()
                    .filter(|r| &&r.group_id == g && matches(&r.database, &r.schema, &r.table) && eq(&r.column, &name))
                    .max_by_key(|r| (!r.schema.is_empty() as u8) * 2 + !r.database.is_empty() as u8);
                let this = rule.map(|r| (r.access, r.mask.clone())).unwrap_or((ColumnAccess::Read, None));
                if best.as_ref().is_none_or(|b| this.0 > b.0) {
                    best = Some(this);
                }
            }
            if let Some(b) = best.filter(|b| b.0 != ColumnAccess::Read) {
                columns.insert(name, b);
            }
        }

        // Rows: any restricted group without a policy sees them all.
        let mut policies = Vec::new();
        let mut all_rows = false;
        for g in &restricted {
            let policy = self
                .rows
                .iter()
                .filter(|p| &&p.group_id == g && matches(&p.database, &p.schema, &p.table))
                .max_by_key(|p| (!p.schema.is_empty() as u8) * 2 + !p.database.is_empty() as u8);
            match policy {
                Some(p) => policies.push(p.clone()),
                None => all_rows = true,
            }
        }
        TableAccess { level, columns, rows: (!all_rows).then_some(policies) }
    }

    /// May see a database of the switcher: some grant reaches it.
    pub fn database_visible(&self, database: &str) -> bool {
        if self.unrestricted() {
            return true;
        }
        self.principal.groups.iter().any(|g| {
            self.group_level(g, Some(database), None, None) != Access::None
                || self.grants.iter().any(|gr| &gr.group_id == g && eq(&gr.database, database) && gr.access != Access::None)
        }) || self.grants.iter().any(|g| g.database.is_empty() && !g.table.is_empty() && g.access != Access::None)
    }
}

/// Loads the access of a user to a connection; `None` when the connection does not exist.
pub fn connection_access(c: &Conn, connection_id: &str, p: &Principal) -> SqlResult<Option<ConnectionAccess>> {
    let Some(owner) =
        c.query_opt("SELECT created_by FROM connections WHERE id = ?", params![connection_id], |s| s.read::<String, _>(0))?
    else {
        return Ok(None);
    };
    let direct = c
        .query_opt(
            "SELECT 1 FROM connection_users WHERE connection_id = ? AND user_id = ?",
            params![connection_id, p.id.as_str()],
            |_| Ok(()),
        )?
        .is_some();
    let shared = direct
        || c.query_opt(
            "SELECT 1 FROM connection_users WHERE connection_id = ? \
             UNION ALL SELECT 1 FROM data_permissions WHERE connection_id = ? AND access <> 'none'",
            params![connection_id, connection_id],
            |_| Ok(()),
        )?
        .is_some();
    let mut values: Vec<SqlValue> = vec![SqlValue::from(connection_id)];
    values.extend(p.groups.iter().map(|g| SqlValue::from(g.as_str())));
    let in_groups = placeholders(p.groups.len());
    let grants = c.query_all(
        &format!(
            "SELECT group_id, database_name, schema_name, table_name, access FROM data_permissions \
             WHERE connection_id = ? AND group_id IN ({in_groups})"
        ),
        &values,
        |s| {
            Ok(Grant {
                group_id: s.read(0)?,
                database: s.read(1)?,
                schema: s.read(2)?,
                table: s.read(3)?,
                access: Access::parse(&s.read::<String, _>(4)?).unwrap_or(Access::None),
            })
        },
    )?;
    let columns = c.query_all(
        &format!(
            "SELECT group_id, database_name, schema_name, table_name, column_name, access, mask FROM column_permissions \
             WHERE connection_id = ? AND group_id IN ({in_groups})"
        ),
        &values,
        |s| {
            Ok(ColumnRule {
                group_id: s.read(0)?,
                database: s.read(1)?,
                schema: s.read(2)?,
                table: s.read(3)?,
                column: s.read(4)?,
                access: ColumnAccess::parse(&s.read::<String, _>(5)?).unwrap_or(ColumnAccess::Hidden),
                mask: s.read(6)?,
            })
        },
    )?;
    let rows = c.query_all(
        &format!(
            "SELECT id, group_id, database_name, schema_name, table_name, match, conditions FROM row_policies \
             WHERE connection_id = ? AND group_id IN ({in_groups})"
        ),
        &values,
        |s| {
            Ok(RowPolicy {
                id: s.read(0)?,
                group_id: s.read(1)?,
                database: s.read(2)?,
                schema: s.read(3)?,
                table: s.read(4)?,
                any: s.read::<String, _>(5)? == "any",
                conditions: parse_conditions(&s.read::<String, _>(6)?),
            })
        },
    )?;
    let attributes = if rows.is_empty() { HashMap::new() } else { attributes(c, p)? };
    Ok(Some(ConnectionAccess {
        connection_id: connection_id.to_string(),
        principal: p.clone(),
        owner: owner == p.id,
        direct,
        shared,
        grants,
        columns,
        rows,
        attributes,
    }))
}

/// The ids of the connections a user sees: own, shared with them, reached by a
/// grant of one of their groups, and every shared one for administrators.
pub fn visible_connection_ids(c: &Conn, p: &Principal) -> SqlResult<Vec<String>> {
    let mut values: Vec<SqlValue> = vec![SqlValue::from(p.id.as_str()), SqlValue::from(p.id.as_str())];
    values.extend(p.groups.iter().map(|g| SqlValue::from(g.as_str())));
    let mut sql = format!(
        "SELECT id FROM connections WHERE created_by = ? \
         OR id IN (SELECT connection_id FROM connection_users WHERE user_id = ?) \
         OR id IN (SELECT connection_id FROM data_permissions WHERE access <> 'none' AND group_id IN ({}))",
        placeholders(p.groups.len())
    );
    if p.is_admin {
        sql.push_str(
            " OR id IN (SELECT connection_id FROM connection_users) \
             OR id IN (SELECT connection_id FROM data_permissions WHERE access <> 'none')",
        );
    }
    c.query_all(&sql, &values, |s| s.read::<String, _>(0))
}

/// `{ isAdmin, rights, groups }` of `/auth/me`.
pub fn principal_json(p: &Principal, groups: &BTreeMap<String, (String, String)>) -> Value {
    json!({
        "isAdmin": p.is_admin,
        "rights": p.effective_rights(),
        "groups": p.groups.iter().filter_map(|g| groups.get(g).map(|(name, kind)| json!({ "id": g, "name": name, "kind": kind }))).collect::<Vec<_>>(),
    })
}

/// For tests: gives a user what a former role (`admin`, `editor`, `viewer`)
/// grants after migration 0021.
pub fn grant_legacy_role(c: &Conn, user_id: &str, role: &str) -> SqlResult<()> {
    let group = match role {
        "admin" => ADMIN_GROUP,
        "editor" => {
            c.execute(
                "INSERT INTO groups (id, name, kind, created_at, updated_at) SELECT 'grp-editors', 'Editeurs', 'custom', '', '' \
                 WHERE NOT EXISTS (SELECT 1 FROM groups WHERE id = 'grp-editors')",
                &[],
            )?;
            c.execute(
                "INSERT INTO admin_rights (group_id, right_name) SELECT 'grp-editors', ? \
                 WHERE NOT EXISTS (SELECT 1 FROM admin_rights WHERE group_id = 'grp-editors' AND right_name = ?)",
                params![GENERATE_DATA, GENERATE_DATA],
            )?;
            "grp-editors"
        }
        _ => return Ok(()),
    };
    c.execute("INSERT INTO user_groups (user_id, group_id) VALUES (?, ?)", params![user_id, group])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(group: &str, db: &str, schema: &str, table: &str, access: Access) -> Grant {
        Grant { group_id: group.into(), database: db.into(), schema: schema.into(), table: table.into(), access }
    }

    fn access(groups: &[&str], grants: Vec<Grant>) -> ConnectionAccess {
        ConnectionAccess {
            principal: Principal { groups: groups.iter().map(|g| g.to_string()).collect(), ..Default::default() },
            grants,
            ..Default::default()
        }
    }

    #[test]
    fn most_specific_wins_within_a_group() {
        let a = access(
            &["g"],
            vec![grant("g", "", "", "", Access::Ddl), grant("g", "", "public", "", Access::Read), grant("g", "", "public", "secret", Access::None)],
        );
        assert_eq!(a.table_access(None, Some("public"), "orders").level, Access::Read);
        assert_eq!(a.table_access(None, Some("public"), "SECRET").level, Access::None);
        assert_eq!(a.table_access(None, Some("other"), "x").level, Access::Ddl);
        assert!(!a.unrestricted());
    }

    #[test]
    fn most_permissive_wins_across_groups() {
        let a = access(&["g1", "g2"], vec![grant("g1", "", "", "t", Access::None), grant("g2", "", "", "", Access::Write)]);
        assert_eq!(a.table_access(None, None, "t").level, Access::Write);
        let b = access(&["g1"], vec![grant("g1", "", "", "", Access::Ddl)]);
        assert!(b.unrestricted());
        assert_eq!(access(&["g1"], vec![]).table_access(None, None, "t").level, Access::None);
    }

    #[test]
    fn read_only_when_no_grant_writes() {
        assert!(access(&["g"], vec![grant("g", "", "", "", Access::Read), grant("g", "", "", "t", Access::Restricted)]).read_only());
        assert!(!access(&["g"], vec![grant("g", "", "", "", Access::Read), grant("g", "", "", "t", Access::Write)]).read_only());
        assert!(!ConnectionAccess { owner: true, ..Default::default() }.read_only());
    }

    #[test]
    fn database_scoped_grants_match_only_their_database() {
        let a = access(&["g"], vec![grant("g", "sales", "", "", Access::Read)]);
        assert_eq!(a.table_access(Some("sales"), None, "t").level, Access::Read);
        assert_eq!(a.table_access(Some("hr"), None, "t").level, Access::None);
        assert!(a.database_visible("SALES"));
        assert!(!a.database_visible("hr"));
    }

    #[test]
    fn restricted_columns_and_rows_combine_across_groups() {
        let mut a = access(&["g1", "g2"], vec![grant("g1", "", "", "", Access::Restricted), grant("g2", "", "", "t", Access::Restricted)]);
        let col = |g: &str, c: &str, acc| ColumnRule {
            group_id: g.into(),
            database: String::new(),
            schema: String::new(),
            table: "t".into(),
            column: c.into(),
            access: acc,
            mask: None,
        };
        a.columns = vec![col("g1", "salary", ColumnAccess::Hidden), col("g2", "salary", ColumnAccess::Masked), col("g1", "ssn", ColumnAccess::Hidden), col("g2", "ssn", ColumnAccess::Hidden), col("g1", "x", ColumnAccess::Hidden)];
        a.rows = vec![RowPolicy {
            id: "p".into(),
            group_id: "g1".into(),
            database: String::new(),
            schema: String::new(),
            table: "t".into(),
            any: false,
            conditions: vec![],
        }];
        let t = a.table_access(None, None, "t");
        assert_eq!(t.level, Access::Restricted);
        assert_eq!(t.column("salary"), ColumnAccess::Masked);
        assert_eq!(t.column("SSN"), ColumnAccess::Hidden);
        assert_eq!(t.column("x"), ColumnAccess::Read);
        assert!(t.rows.is_none(), "g2 has no policy: every row");
        a.grants.push(grant("g2", "", "", "t", Access::Read));
        assert!(a.table_access(None, None, "t").is_plain());
    }
}
