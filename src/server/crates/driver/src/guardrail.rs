//! SQL guardrail (port of `lib/guardrail.ts`).
//!
//! Levels: 0 safe, 1 caution (writes with WHERE, unknown statements),
//! 2 warning (UPDATE/DELETE without WHERE, MERGE, Trino USE),
//! 3 danger (DDL), 4 critical (DROP DATABASE/SCHEMA…).

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::scan::{main_keyword, scan_options_for, split_statements, top_level};
use crate::types::DbDriver;

/// `GuardrailResult`: `level` 0 has no message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Guardrail {
    pub level: u8,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub details: String,
}

impl Guardrail {
    pub const SAFE: Guardrail = Guardrail { level: 0, message: String::new(), details: String::new() };

    pub fn new(level: u8, message: impl Into<String>, details: impl Into<String>) -> Self {
        Self { level, message: message.into(), details: details.into() }
    }
}

impl Default for Guardrail {
    fn default() -> Self {
        Guardrail::SAFE
    }
}

const SAFE_STARTERS: [&str; 18] = [
    "SELECT", "EXPLAIN", "SHOW", "SET", "BEGIN", "COMMIT", "ROLLBACK", "SAVEPOINT", "RELEASE", "WITH", "DESCRIBE", "DESC",
    "VALUES", "PREPARE", "DEALLOCATE", "RESET", "LIST", "LS",
];

fn res(patterns: &[&str]) -> Vec<Regex> {
    patterns.iter().map(|p| Regex::new(&format!("(?i){p}")).unwrap()).collect()
}

static CRITICAL: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    res(&[r"\bDROP\s+(DATABASE|SCHEMA)\b", r"\bDROP\s+ALL\b", r"\bDROP\s+CATALOG\b", r"^SHUTDOWN\b"])
});

static DANGER: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    res(&[
        r"\bDROP\s+TABLE\b",
        r"\bDROP\s+VIEW\b",
        r"\bDROP\s+FUNCTION\b",
        r"\bDROP\s+INDEX\b",
        r"\bTRUNCATE\b",
        r"\bALTER\s+TABLE\b",
        r"\bCREATE\s+(OR\s+REPLACE\s+)?TABLE\b",
        r"\bCREATE\s+(OR\s+REPLACE\s+)?FUNCTION\b",
        r"\bCREATE\s+CATALOG\b",
        r"\bDROP\s+MATERIALIZED\s+VIEW\b",
        r"\bCREATE\s+(OR\s+REPLACE\s+)?MATERIALIZED\s+VIEW\b",
        r"\bREFRESH\s+MATERIALIZED\s+VIEW\b",
        r"\bALTER\s+(SCHEMA|VIEW|MATERIALIZED\s+VIEW)\b",
        r#"\bCALL\s+[\w."]*system\.\w+"#,
    ])
});

static EXPLAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^EXPLAIN\b(?:\s+(?:ANALYZE|VERBOSE|QUERY\s+PLAN(?:\s+FOR)?|PLAN\s+FOR))*\s*(?:\([^)]*\))?").unwrap()
});
static MERGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bMERGE\s+INTO\b").unwrap());
static WRITE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(INSERT|DELETE|UPSERT|REPLACE\s+INTO)\b").unwrap());
static UPDATE_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bUPDATE\b").unwrap());
static UPDATE_CLAUSE_BEFORE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:FOR|DO|ON|KEY)\s+$").unwrap());
static INTO_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+INTO$").unwrap());
static USE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^USE\b").unwrap());
static WHERE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bWHERE\b").unwrap());

/// Level of the most dangerous statement in `sql`. Literals, quoted identifiers
/// and comments are blanked first. `driver = None` is Node's `detectGuardrail(sql)`.
pub fn detect_guardrail(sql: &str, driver: Option<DbDriver>) -> Guardrail {
    let mut worst = Guardrail::SAFE;
    for statement in split_statements(sql, scan_options_for(driver)) {
        let result = detect_statement(&statement.masked, driver);
        if result.level > worst.level {
            worst = result;
        }
    }
    worst
}

/// UPDATE as a statement — not `FOR UPDATE`, `DO UPDATE`, `ON UPDATE`, `KEY UPDATE`.
fn has_update_statement(s: &str) -> bool {
    UPDATE_WORD.find_iter(s).any(|m| !UPDATE_CLAUSE_BEFORE.is_match(&s[..m.start()]))
}

fn detect_statement(masked: &str, driver: Option<DbDriver>) -> Guardrail {
    let trimmed = masked.trim();
    let upper = trimmed.to_uppercase();
    // `EXPLAIN ANALYZE DELETE …` really deletes: judge the explained statement.
    let explained = EXPLAIN.replace(trimmed, "");
    let keyword = main_keyword(&explained);
    // WHERE of the statement itself, not of a subquery.
    let top = top_level(&explained.to_uppercase());

    if CRITICAL.iter().any(|p| p.is_match(trimmed)) {
        return Guardrail::new(
            4,
            "Opération critique irréversible",
            "Cette opération supprime définitivement une base de données ou un schéma entier.",
        );
    }
    if DANGER.iter().any(|p| p.is_match(trimmed)) {
        return Guardrail::new(
            3,
            "Opération structurelle dangereuse",
            "Cette opération modifie ou supprime des objets de la base de données.",
        );
    }
    if MERGE.is_match(trimmed) {
        return Guardrail::new(
            2,
            "MERGE — fusion de données",
            "Cette requête insère, met à jour ou supprime des lignes selon la source fusionnée.",
        );
    }
    let has_where = WHERE.is_match(&top);
    if keyword.as_deref() == Some("UPDATE") && !has_where {
        return Guardrail::new(2, "UPDATE sans clause WHERE", "Cette requête va modifier toutes les lignes de la table.");
    }
    if keyword.as_deref() == Some("DELETE") && !has_where {
        return Guardrail::new(2, "DELETE sans clause WHERE", "Cette requête va supprimer toutes les lignes de la table.");
    }

    let write = WRITE
        .captures(trimmed)
        .map(|c| c[1].to_string())
        .or_else(|| has_update_statement(trimmed).then(|| "UPDATE".to_string()));
    if let Some(write) = write {
        let op = INTO_SUFFIX.replace(&write.to_uppercase(), "").into_owned();
        return Guardrail::new(1, format!("{op} — modification de données"), "Cette requête va modifier des données en base.");
    }

    if USE.is_match(trimmed) {
        if driver.is_some_and(|d| d != DbDriver::Trino) {
            return Guardrail::SAFE;
        }
        return Guardrail::new(
            2,
            "USE — changement de catalogue/schéma",
            "Cette instruction re-cible la connexion partagée : les requêtes suivantes, y compris celles des autres utilisateurs de cette connexion, s'exécuteront sur le nouveau catalogue/schéma.",
        );
    }

    let first_word = upper.split(char::is_whitespace).next().unwrap_or("");
    if !SAFE_STARTERS.iter().any(|s| first_word.starts_with(s)) {
        return Guardrail::new(1, "Instruction non reconnue", "Le type de cette requête n'a pas pu être déterminé.");
    }
    Guardrail::SAFE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level_for(sql: &str, driver: DbDriver) -> u8 {
        detect_guardrail(sql, Some(driver)).level
    }
    fn level(sql: &str) -> u8 {
        level_for(sql, DbDriver::Postgresql)
    }

    #[test]
    fn keeps_reads_at_level_0() {
        assert_eq!(level("SELECT * FROM t"), 0);
        assert_eq!(level("WITH a AS (SELECT 1) SELECT * FROM a"), 0);
        assert_eq!(level("EXPLAIN SELECT * FROM t"), 0);
    }

    #[test]
    fn ignores_keywords_inside_literals_and_comments() {
        assert_eq!(level("SELECT * FROM notes WHERE body = 'drop table users'"), 0);
        assert_eq!(level("SELECT * FROM audit WHERE action = 'DELETE'"), 0);
        assert_eq!(level("SELECT 1 -- TRUNCATE t"), 0);
        assert_eq!(level("SELECT $$DROP DATABASE x$$"), 0);
    }

    #[test]
    fn judges_a_statement_hidden_behind_a_comment() {
        assert_eq!(level("-- harmless\nGRANT ALL ON t TO public"), 1);
        assert_eq!(level("/* note */ DROP TABLE t"), 3);
    }

    #[test]
    fn returns_the_worst_level_of_a_batch() {
        assert_eq!(level("SELECT 1; DROP TABLE t"), 3);
        assert_eq!(level("SELECT 1; DROP DATABASE prod"), 4);
    }

    #[test]
    fn for_update_and_do_update_are_not_updates_without_where() {
        assert_eq!(level("SELECT * FROM t WHERE id = 1 FOR UPDATE"), 0);
        assert_eq!(level("INSERT INTO t (id) VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 1"), 1);
    }

    #[test]
    fn only_counts_the_where_of_the_statement_itself() {
        assert_eq!(level("UPDATE t SET a = (SELECT max(b) FROM u WHERE u.id = 1)"), 2);
        assert_eq!(level("UPDATE t SET a = 1 WHERE id = 2"), 1);
    }

    #[test]
    fn catches_oracle_delete_and_deletes_behind_with_or_explain() {
        assert_eq!(level_for("DELETE emp", DbDriver::Oracle), 2);
        assert_eq!(level("WITH x AS (SELECT 1) DELETE FROM t"), 2);
        assert_eq!(level("EXPLAIN ANALYZE DELETE FROM t"), 2);
    }

    #[test]
    fn flags_ddl_and_destructive_statements() {
        assert_eq!(level("TRUNCATE t"), 3);
        assert_eq!(level("ALTER TABLE t ADD COLUMN c int"), 3);
        assert_eq!(level("DROP SCHEMA s CASCADE"), 4);
    }

    #[test]
    fn reads_the_where_behind_dialect_literals() {
        assert_eq!(level_for("DELETE FROM orders # don't touch\nWHERE id = 5", DbDriver::Mysql), 1);
        assert_eq!(level("DELETE FROM t WHERE name = E'O\\'Brien' AND tenant_id = 42"), 1);
        assert_eq!(level_for("UPDATE t SET note = q'[it's]' WHERE id = 5", DbDriver::Oracle), 1);
        assert_eq!(level_for("SELECT q'[DROP TABLE x]' FROM dual", DbDriver::Oracle), 0);
    }

    #[test]
    fn unknown_statements_are_level_1() {
        assert_eq!(level("DO $$ BEGIN PERFORM 1; END $$"), 1);
        assert_eq!(level("COPY t FROM PROGRAM 'id'"), 1);
    }

    #[test]
    fn mssql_brackets_are_names() {
        assert_eq!(level_for("SELECT [drop table], [delete] FROM [update]", DbDriver::Mssql), 0);
        assert_eq!(level_for("DELETE FROM [orders]", DbDriver::Mssql), 2);
        assert_eq!(level_for("SHUTDOWN WITH NOWAIT", DbDriver::Mssql), 4);
    }

    #[test]
    fn use_only_warns_on_trino() {
        assert_eq!(level_for("USE shop", DbDriver::Mssql), 0);
        assert_eq!(level_for("USE analytics", DbDriver::Mysql), 0);
        assert_eq!(level_for("USE tpch.sf1", DbDriver::Trino), 2);
        assert_eq!(detect_guardrail("USE x", None).level, 2);
    }

    #[test]
    fn snowflake_comments_and_stages() {
        assert_eq!(level_for("SELECT 1 // DROP TABLE t", DbDriver::Snowflake), 0);
        assert_eq!(level_for("LIST @my_stage", DbDriver::Snowflake), 0);
        assert_eq!(level_for("SELECT 'it\\'s; DROP TABLE t' AS x", DbDriver::Snowflake), 0);
    }

    #[test]
    fn messages() {
        let g = detect_guardrail("UPDATE t SET a = 1", Some(DbDriver::Postgresql));
        assert_eq!(g.message, "UPDATE sans clause WHERE");
        let g = detect_guardrail("REPLACE  INTO t VALUES (1)", Some(DbDriver::Mysql));
        assert_eq!(g.message, "REPLACE — modification de données");
        assert_eq!(serde_json::to_string(&Guardrail::SAFE).unwrap(), r#"{"level":0}"#);
    }
}
