//! The system prompt of `services/copilot.service.ts` (`buildSystemPrompt`)
//! and its translations (`i18n/copilot.i18n.ts`), copied verbatim.

use dblumi_engine::dblumi_driver::{
    value::{js_string, js_truthy},
    DbDriver, Row, SchemaItem,
};
use dblumi_engine::catalog::js_trim;
use serde_json::Value;

/// The active tab of the editor (`TabContext`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabContext {
    /// `query`, `table` or `function`.
    pub tab_kind: String,
    pub tab_name: String,
    pub sql: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    Fr,
    En,
}

/// `resolveLocale`: the first two letters of the user's language, `en` unless known.
pub fn resolve_locale(lang: Option<&str>) -> Locale {
    let units: Vec<u16> = lang.unwrap_or("en").encode_utf16().take(2).collect();
    match String::from_utf16_lossy(&units).to_lowercase().as_str() {
        "fr" => Locale::Fr,
        _ => Locale::En,
    }
}

// ── copilot.i18n.ts ──

struct Translations {
    role: &'static str,
    context_label: &'static str,
    db_label: &'static str,
    driver_label: &'static str,
    schema_knowledge: &'static str,
    schema_label: &'static str,
    functions_label: &'static str,
    active_tab_query: &'static str,
    active_tab_query_hint: &'static str,
    active_tab_function_hint: &'static str,
}

const FR: Translations = Translations {
    role: "Tu es le copilot SQL de dblumi, un assistant expert en bases de données.",
    context_label: "Contexte",
    db_label: "Base de données",
    driver_label: "Driver",
    schema_knowledge: "Tu connais le schéma exact de cette base de données, y compris ses fonctions et procédures stockées.",
    schema_label: "Schéma",
    functions_label: "Fonctions & Procédures",
    active_tab_query: "Onglet actif — Requête SQL",
    active_tab_query_hint: "L'utilisateur travaille sur cette requête :",
    active_tab_function_hint: "L'utilisateur consulte cette fonction/procédure :",
};

const EN: Translations = Translations {
    role: "You are the SQL copilot of dblumi, an expert database assistant.",
    context_label: "Context",
    db_label: "Database",
    driver_label: "Driver",
    schema_knowledge: "You know the exact schema of this database, including its stored functions and procedures.",
    schema_label: "Schema",
    functions_label: "Functions & Procedures",
    active_tab_query: "Active tab — SQL Query",
    active_tab_query_hint: "The user is working on this query:",
    active_tab_function_hint: "The user is viewing this function/procedure:",
};

fn tr(locale: Locale) -> &'static Translations {
    match locale {
        Locale::Fr => &FR,
        Locale::En => &EN,
    }
}

fn active_tab_table(locale: Locale, name: &str) -> String {
    match locale {
        Locale::Fr => format!("Onglet actif — Table \"{name}\""),
        Locale::En => format!("Active tab — Table \"{name}\""),
    }
}

fn active_tab_table_hint(locale: Locale, name: &str) -> String {
    match locale {
        Locale::Fr => format!("L'utilisateur explore la table `{name}`."),
        Locale::En => format!("The user is exploring the table `{name}`."),
    }
}

fn active_tab_function(locale: Locale, name: &str) -> String {
    match locale {
        Locale::Fr => format!("Onglet actif — Fonction \"{name}\""),
        Locale::En => format!("Active tab — Function \"{name}\""),
    }
}

fn instructions(locale: Locale, dialect: &str) -> Vec<String> {
    let lines: [&str; 8] = match locale {
        Locale::Fr => [
            "Utilise les noms exacts des tables, colonnes et fonctions du schéma ci-dessus.",
            "Entoure le SQL dans un bloc ```sql ... ``` pour qu'il soit facilement identifiable.",
            "Si l'utilisateur pose une question sur l'onglet actif (requête, table ou fonction), réponds dans ce contexte.",
            "Si l'utilisateur demande une explication, explique de manière concise.",
            "Si la requête est ambiguë, demande des précisions plutôt que de deviner.",
            "Privilégie les requêtes performantes (index, LIMIT, etc.).",
            "Ne génère JAMAIS de requêtes destructives (DROP, TRUNCATE, DELETE sans WHERE) sauf demande explicite.",
            "Sois concis. Pas de préambule inutile.",
        ],
        Locale::En => [
            "Use the exact names of tables, columns and functions from the schema above.",
            "Wrap SQL in a ```sql ... ``` block so it is easy to identify.",
            "If the user asks a question about the active tab (query, table or function), answer in that context.",
            "If the user asks for an explanation, explain concisely.",
            "If the request is ambiguous, ask for clarification rather than guessing.",
            "Favour performant queries (indexes, LIMIT, etc.).",
            "NEVER generate destructive queries (DROP, TRUNCATE, DELETE without WHERE) unless explicitly asked.",
            "Be concise. No unnecessary preamble.",
        ],
    };
    let first = match locale {
        Locale::Fr => format!("Quand l'utilisateur demande une requête, génère du SQL valide pour {dialect}."),
        Locale::En => format!("When the user asks for a query, generate valid SQL for {dialect}."),
    };
    std::iter::once(first).chain(lines.iter().map(|s| s.to_string())).collect()
}

// ── copilot.service.ts ──

/// `DIALECT_LABELS`: the human-readable dialect announced to the model.
pub(crate) fn dialect_label(driver: DbDriver) -> &'static str {
    match driver {
        DbDriver::Postgresql => "PostgreSQL",
        DbDriver::Mysql => "MySQL",
        DbDriver::Oracle => "Oracle",
        DbDriver::Sqlite => "SQLite",
        DbDriver::Trino => "Trino (SQL ANSI, moteur fédéré)",
        DbDriver::Mongodb => "MongoDB (mongosh)",
        DbDriver::Mssql => "SQL Server (T-SQL)",
        DbDriver::Snowflake => "Snowflake",
        DbDriver::Redis => "Redis (redis-cli)",
        DbDriver::Http => "HTTP",
    }
}

struct DialectRules {
    title: &'static str,
    rules: &'static [&'static str],
}

/// `SQL_DIALECT_PROMPT`: the SQL engines whose syntax models most often get wrong.
fn sql_dialect_rules(driver: DbDriver, locale: Locale) -> Option<DialectRules> {
    Some(match (driver, locale) {
        (DbDriver::Mssql, Locale::Fr) => DialectRules {
            title: "Spécificités SQL Server (T-SQL)",
            rules: &[
                "Pas de LIMIT : utilise `SELECT TOP (n)`, ou `ORDER BY … OFFSET m ROWS FETCH NEXT n ROWS ONLY` (OFFSET exige un ORDER BY).",
                "Identifiants entre crochets (`[ma table]`), tables qualifiées `schema.table` (`dbo` par défaut).",
                "Chaînes Unicode préfixées de N (`N'texte'`). Concaténation avec `+` ou `CONCAT()`.",
                "`GETDATE()` / `SYSDATETIME()`, `DATEADD`, `DATEDIFF`, `FORMAT`, `ISNULL`/`COALESCE`, `STRING_AGG`, `TRY_CAST`.",
                "Types : `NVARCHAR(n)`/`NVARCHAR(MAX)`, `INT IDENTITY(1,1)`, `BIT`, `DATETIME2`, `DECIMAL(p,s)`, `UNIQUEIDENTIFIER`.",
                "Pas de booléen dans un SELECT : `CASE WHEN … THEN 1 ELSE 0 END`. Pas d'ILIKE : la collation décide de la casse.",
                "Upsert avec `MERGE`, ou `UPDATE` puis `INSERT … WHERE NOT EXISTS`.",
            ],
        },
        (DbDriver::Mssql, Locale::En) => DialectRules {
            title: "SQL Server (T-SQL) specifics",
            rules: &[
                "No LIMIT: use `SELECT TOP (n)`, or `ORDER BY … OFFSET m ROWS FETCH NEXT n ROWS ONLY` (OFFSET requires an ORDER BY).",
                "Quote identifiers with brackets (`[my table]`), qualify tables as `schema.table` (`dbo` by default).",
                "Prefix Unicode strings with N (`N'text'`). Concatenate with `+` or `CONCAT()`.",
                "`GETDATE()` / `SYSDATETIME()`, `DATEADD`, `DATEDIFF`, `FORMAT`, `ISNULL`/`COALESCE`, `STRING_AGG`, `TRY_CAST`.",
                "Types: `NVARCHAR(n)`/`NVARCHAR(MAX)`, `INT IDENTITY(1,1)`, `BIT`, `DATETIME2`, `DECIMAL(p,s)`, `UNIQUEIDENTIFIER`.",
                "No boolean in a SELECT list: `CASE WHEN … THEN 1 ELSE 0 END`. No ILIKE: the collation decides case sensitivity.",
                "Upsert with `MERGE`, or `UPDATE` then `INSERT … WHERE NOT EXISTS`.",
            ],
        },
        (DbDriver::Snowflake, Locale::Fr) => DialectRules {
            title: "Spécificités Snowflake",
            rules: &[
                "Les identifiants non quotés sont stockés en MAJUSCULES : ne mets des guillemets doubles que pour un nom en casse mixte ou avec des caractères spéciaux.",
                "Tables qualifiées `base.schema.table` quand elles sortent de la base et du schéma courants.",
                "`LIMIT n OFFSET m`, `QUALIFY` pour filtrer sur une fonction de fenêtre, `ILIKE` disponible.",
                "Données semi-structurées (VARIANT) : `col:champ::string`, `LATERAL FLATTEN(input => col)`, `PARSE_JSON`, `OBJECT_CONSTRUCT`.",
                "Dates : `CURRENT_TIMESTAMP()`, `DATEADD`, `DATEDIFF`, `DATE_TRUNC`, `TO_DATE`, `TO_TIMESTAMP_NTZ`.",
                "Chaque requête consomme des crédits de warehouse : évite les `SELECT *` sur de grandes tables et filtre au plus tôt.",
                "Pas d'index : ne propose ni CREATE INDEX ni indication de requête (hint).",
            ],
        },
        (DbDriver::Snowflake, Locale::En) => DialectRules {
            title: "Snowflake specifics",
            rules: &[
                "Unquoted identifiers are stored in UPPERCASE: only use double quotes for mixed-case names or names with special characters.",
                "Qualify tables as `database.schema.table` when they live outside the current database and schema.",
                "`LIMIT n OFFSET m`, `QUALIFY` to filter on a window function, `ILIKE` is available.",
                "Semi-structured data (VARIANT): `col:field::string`, `LATERAL FLATTEN(input => col)`, `PARSE_JSON`, `OBJECT_CONSTRUCT`.",
                "Dates: `CURRENT_TIMESTAMP()`, `DATEADD`, `DATEDIFF`, `DATE_TRUNC`, `TO_DATE`, `TO_TIMESTAMP_NTZ`.",
                "Every query spends warehouse credits: avoid `SELECT *` on large tables and filter as early as possible.",
                "No indexes: never suggest CREATE INDEX or query hints.",
            ],
        },
        _ => return None,
    })
}

struct RedisPrompt {
    role: &'static str,
    keys_label: &'static str,
    rules: DialectRules,
    instructions: &'static [&'static str],
}

fn redis_prompt(locale: Locale) -> RedisPrompt {
    match locale {
        Locale::Fr => RedisPrompt {
            role: "Tu es le copilot de dblumi pour Redis, un assistant expert en bases de données.",
            keys_label: "Préfixes de clés",
            rules: DialectRules {
                title: "Spécificités Redis",
                rules: &[
                    "Les préfixes ci-dessus sont déduits d'un échantillon de clés (séparateur `:`) : Redis n'a ni tables ni colonnes.",
                    "Les commandes suivent la syntaxe redis-cli : `HGETALL user:42`, `SET \"clé avec espace\" valeur`. Une commande par ligne.",
                    "Pour parcourir des clés, utilise `SCAN 0 MATCH user:* COUNT 1000` — jamais `KEYS`, qui bloque le serveur.",
                    "Choisis la commande selon le type de la clé (`TYPE`) : GET, HGETALL/HGET, LRANGE, SMEMBERS, ZRANGE … WITHSCORES, XRANGE.",
                    "Pas de MULTI/EXEC, de SUBSCRIBE, de MONITOR ni de script Lua sauf demande explicite.",
                ],
            },
            instructions: &[
                "Quand l'utilisateur demande une opération, génère des commandes redis-cli valides.",
                "Utilise les préfixes de clés listés ci-dessus.",
                "Entoure les commandes d’un bloc ```redis ... ``` pour qu’elles soient facilement identifiables.",
                "Si l'utilisateur pose une question sur l'onglet actif, réponds dans ce contexte.",
                "Si l'utilisateur demande une explication, explique de manière concise.",
                "Si la demande est ambiguë, demande des précisions plutôt que de deviner.",
                "Ne génère JAMAIS de commandes destructives (FLUSHDB, FLUSHALL, DEL en masse, CONFIG SET) sauf demande explicite.",
                "Sois concis. Pas de préambule inutile.",
            ],
        },
        Locale::En => RedisPrompt {
            role: "You are the Redis copilot of dblumi, an expert database assistant.",
            keys_label: "Key prefixes",
            rules: DialectRules {
                title: "Redis specifics",
                rules: &[
                    "The prefixes above are inferred from a sample of keys (`:` separator): Redis has no tables and no columns.",
                    "Commands use redis-cli syntax: `HGETALL user:42`, `SET \"key with space\" value`. One command per line.",
                    "To browse keys, use `SCAN 0 MATCH user:* COUNT 1000` — never `KEYS`, which blocks the server.",
                    "Pick the command from the key type (`TYPE`): GET, HGETALL/HGET, LRANGE, SMEMBERS, ZRANGE … WITHSCORES, XRANGE.",
                    "No MULTI/EXEC, SUBSCRIBE, MONITOR or Lua scripts unless explicitly asked.",
                ],
            },
            instructions: &[
                "When the user asks for an operation, generate valid redis-cli commands.",
                "Use the key prefixes listed above.",
                "Wrap the commands in a ```redis ... ``` block so they are easy to identify.",
                "If the user asks a question about the active tab, answer in that context.",
                "If the user asks for an explanation, explain concisely.",
                "If the request is ambiguous, ask for clarification rather than guessing.",
                "NEVER generate destructive commands (FLUSHDB, FLUSHALL, mass DEL, CONFIG SET) unless explicitly asked.",
                "Be concise. No unnecessary preamble.",
            ],
        },
    }
}

/// `TRINO_PROMPT`: catalog/schema labels and the Trino dialect rules.
struct TrinoPrompt {
    catalog_label: &'static str,
    schema_label: &'static str,
    not_set: &'static str,
    /// Replaces the "you know the exact schema" claim when no catalog is pinned.
    no_catalog_note: &'static str,
    rules: DialectRules,
}

fn trino_prompt(locale: Locale) -> TrinoPrompt {
    match locale {
        Locale::Fr => TrinoPrompt {
            catalog_label: "Catalogue",
            schema_label: "Schéma",
            not_set: "non fixé",
            no_catalog_note: "Aucun catalogue n'est sélectionné sur cette connexion : tu ne connais AUCUNE table. \
N'invente jamais de nom de table ni de colonne. Demande d'abord à l'utilisateur de renseigner \
le catalogue dans la connexion, ou propose-lui `SHOW CATALOGS`, `SHOW SCHEMAS FROM <catalogue>` \
et `SHOW TABLES FROM <catalogue>.<schéma>` pour explorer.",
            rules: DialectRules {
                title: "Spécificités Trino",
                rules: &[
                    "Trino est un moteur fédéré : une table se qualifie en `catalogue.schema.table`. Si le schéma n'est pas fixé ci-dessus, les noms du schéma sont déjà au format `schema.table` — préfixe-les du catalogue.",
                    "Identifiants entre guillemets doubles (\"ma_table\"), en minuscules. Jamais de backticks ni de crochets.",
                    "Pagination : `OFFSET n` se place AVANT `LIMIT n`. `LIMIT n OFFSET m` est une erreur de syntaxe.",
                    "Pas de ROWNUM, pas de table DUAL, pas de NVL ni d'IFNULL : utilise `LIMIT`, `SELECT 1` sans FROM, et `COALESCE`.",
                    "Pas d'ILIKE : utilise `lower(x) LIKE lower(y)`.",
                    "Types : `VARCHAR` (non borné) plutôt que TEXT/CLOB/VARCHAR2, `TIMESTAMP(3)`, `DOUBLE`, `DECIMAL(p,s)`, `BOOLEAN`.",
                    "Ni séquences, ni auto-increment, ni index, ni clés étrangères, ni procédures stockées, ni triggers : n'en propose jamais.",
                    "Fonctions usuelles : `date_trunc`, `date_add`, `date_diff`, `from_unixtime`, `approx_distinct`, `array_agg`, `unnest`, `try_cast`, `cast(x AS type)`.",
                    "Le DDL et les écritures (INSERT/UPDATE/DELETE/MERGE) dépendent du connecteur : précise-le quand tu en proposes.",
                    "Une seule instruction SQL par requête, sans `;` final.",
                ],
            },
        },
        Locale::En => TrinoPrompt {
            catalog_label: "Catalog",
            schema_label: "Schema",
            not_set: "not set",
            no_catalog_note: "No catalog is selected on this connection: you know NO tables at all. \
Never invent a table or column name. First ask the user to fill in the catalog on the \
connection, or offer `SHOW CATALOGS`, `SHOW SCHEMAS FROM <catalog>` and \
`SHOW TABLES FROM <catalog>.<schema>` so they can explore.",
            rules: DialectRules {
                title: "Trino specifics",
                rules: &[
                    "Trino is a federated engine: a table is qualified as `catalog.schema.table`. When no schema is pinned above, the schema names are already in `schema.table` form — prefix them with the catalog.",
                    "Quote identifiers with double quotes (\"my_table\"), lowercase. Never backticks or brackets.",
                    "Pagination: `OFFSET n` comes BEFORE `LIMIT n`. `LIMIT n OFFSET m` is a parse error.",
                    "No ROWNUM, no DUAL table, no NVL or IFNULL: use `LIMIT`, `SELECT 1` without FROM, and `COALESCE`.",
                    "No ILIKE: use `lower(x) LIKE lower(y)`.",
                    "Types: `VARCHAR` (unbounded) instead of TEXT/CLOB/VARCHAR2, `TIMESTAMP(3)`, `DOUBLE`, `DECIMAL(p,s)`, `BOOLEAN`.",
                    "No sequences, no auto-increment, no indexes, no foreign keys, no stored procedures, no triggers: never suggest any.",
                    "Common functions: `date_trunc`, `date_add`, `date_diff`, `from_unixtime`, `approx_distinct`, `array_agg`, `unnest`, `try_cast`, `cast(x AS type)`.",
                    "DDL and writes (INSERT/UPDATE/DELETE/MERGE) depend on the connector: say so when you suggest them.",
                    "One single SQL statement per query, with no trailing `;`.",
                ],
            },
        },
    }
}

struct MongoPrompt {
    role: &'static str,
    optional: &'static str,
    rules: DialectRules,
    instructions: &'static [&'static str],
}

fn mongo_prompt(locale: Locale) -> MongoPrompt {
    match locale {
        Locale::Fr => MongoPrompt {
            role: "Tu es le copilot de dblumi pour MongoDB, un assistant expert en bases de données.",
            optional: "absent de certains documents",
            rules: DialectRules {
                title: "Spécificités MongoDB",
                rules: &[
                    "Le schéma ci-dessus est déduit d'un échantillon de documents : un champ peut manquer ou changer de type d'un document à l'autre.",
                    "Les commandes suivent la syntaxe mongosh : `db.<collection>.find({…})`, `db.<collection>.aggregate([…])`, `db.<collection>.countDocuments({…})`, `db.<collection>.distinct(…)`.",
                    "Pour un nom de collection contenant des caractères spéciaux, utilise `db.getCollection('nom')`.",
                    "Types : `ObjectId(\"…\")`, `ISODate(\"…\")`, `NumberLong(\"…\")`, `NumberDecimal(\"…\")`, `UUID(\"…\")`, et les expressions régulières `/motif/i`.",
                    "Aucune variable, fonction, boucle, `use` ni `print` : une seule expression `db.…` par bloc.",
                    "Pour les regroupements, jointures (`$lookup`) et calculs, utilise un pipeline `aggregate`.",
                    "dblumi pagine lui-même les résultats : n'ajoute `.limit()` que si la question porte sur un nombre précis de documents.",
                ],
            },
            instructions: &[
                "Quand l’utilisateur demande une requête, génère une commande mongosh valide.",
                "Utilise les noms exacts des collections et des champs du schéma ci-dessus.",
                "Entoure chaque commande d’un bloc ```javascript ... ``` pour qu’elle soit facilement identifiable.",
                "Si l'utilisateur pose une question sur l'onglet actif, réponds dans ce contexte.",
                "Si l'utilisateur demande une explication, explique de manière concise.",
                "Si la requête est ambiguë, demande des précisions plutôt que de deviner.",
                "Privilégie les requêtes qui exploitent les index.",
                "Ne génère JAMAIS de commandes destructives (drop, dropDatabase, deleteMany({}), updateMany({}, …)) sauf demande explicite.",
                "Sois concis. Pas de préambule inutile.",
            ],
        },
        Locale::En => MongoPrompt {
            role: "You are the MongoDB copilot of dblumi, an expert database assistant.",
            optional: "missing from some documents",
            rules: DialectRules {
                title: "MongoDB specifics",
                rules: &[
                    "The schema above is inferred from a sample of documents: a field may be missing, or change type, from one document to the next.",
                    "Commands use mongosh syntax: `db.<collection>.find({…})`, `db.<collection>.aggregate([…])`, `db.<collection>.countDocuments({…})`, `db.<collection>.distinct(…)`.",
                    "For a collection name with special characters, use `db.getCollection('name')`.",
                    "Types: `ObjectId(\"…\")`, `ISODate(\"…\")`, `NumberLong(\"…\")`, `NumberDecimal(\"…\")`, `UUID(\"…\")`, and regular expressions `/pattern/i`.",
                    "No variables, functions, loops, `use` or `print`: exactly one `db.…` expression per block.",
                    "For grouping, joins (`$lookup`) and computations, use an `aggregate` pipeline.",
                    "dblumi paginates results itself: only add `.limit()` when the question asks for a specific number of documents.",
                ],
            },
            instructions: &[
                "When the user asks for a query, generate a valid mongosh command.",
                "Use the exact names of collections and fields from the schema above.",
                "Wrap each command in a ```javascript ... ``` block so it is easy to identify.",
                "If the user asks a question about the active tab, answer in that context.",
                "If the user asks for an explanation, explain concisely.",
                "If the request is ambiguous, ask for clarification rather than guessing.",
                "Favour queries that can use indexes.",
                "NEVER generate destructive commands (drop, dropDatabase, deleteMany({}), updateMany({}, …)) unless explicitly asked.",
                "Be concise. No unnecessary preamble.",
            ],
        },
    }
}

/// `parseTrinoTarget` of lib/trino.ts: `catalog[/.]schema`, quoted parts kept
/// as written, the others lowercased.
pub fn parse_trino_target(database: &str) -> (Option<String>, Option<String>) {
    let segments: Vec<String> = js_trim(database)
        .split(['/', '.'])
        .map(|raw| {
            let s = js_trim(raw);
            let quoted = s.encode_utf16().count() >= 2 && s.starts_with('"') && s.ends_with('"');
            if quoted {
                js_trim(&s[1..s.len() - 1]).to_string()
            } else {
                s.to_lowercase()
            }
        })
        .filter(|s| !s.is_empty())
        .collect();
    let mut it = segments.into_iter();
    (it.next(), it.next())
}

/// Upper bound of the schema injected in the prompt. A large database used to
/// push the prompt past the model's context window (HTTP 400 on every message).
const MAX_SCHEMA_PROMPT_CHARS: usize = 60_000;

fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn cap_schema(descriptions: &[String]) -> String {
    let mut kept: Vec<String> = Vec::new();
    let mut size = 0;
    for d in descriptions {
        let len = js_len(d);
        if size + len > MAX_SCHEMA_PROMPT_CHARS {
            break;
        }
        kept.push(d.clone());
        size += len + 2;
    }
    let omitted = descriptions.len() - kept.len();
    if omitted > 0 {
        kept.push(format!("-- … {omitted} more not listed (schema too large)"));
    }
    kept.join("\n\n")
}

/// `${value}` of a JS template literal, for the raw function rows.
fn field(row: &Row, key: &str) -> String {
    match row.get(key) {
        None => "undefined".to_string(),
        Some(v) => js_string(v),
    }
}

fn truthy(row: &Row, key: &str) -> bool {
    row.get(key).is_some_and(js_truthy)
}

/// `buildSystemPrompt`.
pub fn build_system_prompt(
    schema: &[SchemaItem],
    functions: &[Row],
    driver: DbDriver,
    database: &str,
    lang: Option<&str>,
    context: Option<&TabContext>,
) -> String {
    let locale = resolve_locale(lang);
    let t = tr(locale);
    let dialect = dialect_label(driver);
    let is_trino = driver == DbDriver::Trino;
    let is_mongo = driver == DbDriver::Mongodb;
    let is_redis = driver == DbDriver::Redis;
    let fence = if is_mongo {
        "javascript"
    } else if is_redis {
        "redis"
    } else {
        "sql"
    };

    let described: Vec<String> = schema
        .iter()
        .map(|tbl| {
            // Redis "tables" are key prefixes whose columns never change: list the prefixes only.
            if is_redis {
                return if tbl.comment.is_empty() {
                    format!("KEYS {}", tbl.name)
                } else {
                    format!("KEYS {} — {}", tbl.name, tbl.comment)
                };
            }
            if is_mongo {
                // Fields are inferred from sampled documents: "optional" = absent from some.
                let optional = mongo_prompt(locale).optional;
                let fields = tbl
                    .columns
                    .iter()
                    .map(|c| {
                        let opt = if c.nullable { format!(" ({optional})") } else { String::new() };
                        format!("  {}: {}{}", c.name, c.data_type, opt)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                return format!("COLLECTION {} {{\n{}\n}}", tbl.name, fields);
            }
            let cols = tbl
                .columns
                .iter()
                .map(|c| {
                    let mut parts = vec![format!("  {} {}", c.name, c.data_type)];
                    if c.primary_key {
                        parts.push("PRIMARY KEY".into());
                    }
                    if !c.nullable {
                        parts.push("NOT NULL".into());
                    }
                    parts.join(" ")
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!("TABLE {} (\n{}\n)", tbl.name, cols)
        })
        .collect();
    let table_descriptions = cap_schema(&described);

    let func_descriptions = if functions.is_empty() {
        String::new()
    } else {
        let lines = functions
            .iter()
            .map(|f| {
                let is_procedure = f.get("kind").and_then(Value::as_str) == Some("procedure");
                let kind = if is_procedure { "PROCEDURE" } else { "FUNCTION" };
                let args = if truthy(f, "arguments") { format!("({})", field(f, "arguments")) } else { "()".into() };
                let ret = if !is_procedure && truthy(f, "return_type") {
                    format!(" RETURNS {}", field(f, "return_type"))
                } else {
                    String::new()
                };
                format!("{kind} {}{args}{ret}", field(f, "name"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!("\n\n## {}\n{}", t.functions_label, lines)
    };

    let mut context_section = String::new();
    if let Some(ctx) = context {
        if ctx.tab_kind == "query" && !js_trim(&ctx.sql).is_empty() {
            context_section =
                format!("\n\n## {}\n{}\n```{fence}\n{}\n```", t.active_tab_query, t.active_tab_query_hint, ctx.sql);
        } else if ctx.tab_kind == "table" {
            context_section = format!(
                "\n\n## {}\n{}",
                active_tab_table(locale, &ctx.tab_name),
                active_tab_table_hint(locale, &ctx.tab_name)
            );
        } else if ctx.tab_kind == "function" {
            context_section = format!(
                "\n\n## {}\n{}\n```sql\n{}\n```",
                active_tab_function(locale, &ctx.tab_name),
                t.active_tab_function_hint,
                ctx.sql
            );
        }
    }

    // Trino has no single "database": announce catalog and schema separately, otherwise
    // the model assumes one flat database and stops qualifying table names.
    let mut target_lines: Vec<String> = Vec::new();
    // A Trino connection with no catalog is a nominal state (the catalog switcher
    // lives there), but `fetchSchema` can then return nothing: never claim to know
    // the schema in that case, or the model invents table names with full confidence.
    let mut trino_without_catalog = false;
    if is_trino {
        let trino = trino_prompt(locale);
        let (catalog, schema) = parse_trino_target(database);
        trino_without_catalog = catalog.is_none();
        target_lines.push(format!("- {} : {}", trino.catalog_label, catalog.as_deref().unwrap_or(trino.not_set)));
        target_lines.push(format!("- {} : {}", trino.schema_label, schema.as_deref().unwrap_or(trino.not_set)));
    } else {
        target_lines.push(format!("- {} : {}", t.db_label, database));
    }

    let schema_knowledge_line =
        if trino_without_catalog { trino_prompt(locale).no_catalog_note } else { t.schema_knowledge };

    let dialect_rules: Option<DialectRules> = if is_trino {
        Some(trino_prompt(locale).rules)
    } else if is_mongo {
        Some(mongo_prompt(locale).rules)
    } else if is_redis {
        Some(redis_prompt(locale).rules)
    } else {
        sql_dialect_rules(driver, locale)
    };
    let dialect_section = match dialect_rules {
        Some(r) => format!(
            "\n\n## {}\n{}",
            r.title,
            r.rules.iter().map(|line| format!("- {line}")).collect::<Vec<_>>().join("\n")
        ),
        None => String::new(),
    };

    // MongoDB and Redis are not SQL: the generic "generate valid SQL" instructions would contradict their rules.
    let instructions: Vec<String> = if is_mongo {
        mongo_prompt(locale).instructions.iter().map(|s| s.to_string()).collect()
    } else if is_redis {
        redis_prompt(locale).instructions.iter().map(|s| s.to_string()).collect()
    } else {
        instructions(locale, dialect)
    };
    let instruction_lines = instructions.iter().map(|line| format!("- {line}")).collect::<Vec<_>>().join("\n");

    // An empty "## Schema" heading reads to the model as "this database has no
    // table". Trino/MongoDB/Redis only: every other driver keeps its exact former prompt.
    let schema_section = if (!is_trino && !is_mongo && !is_redis) || !table_descriptions.is_empty() {
        let label = if is_redis { redis_prompt(locale).keys_label } else { t.schema_label };
        format!("\n\n## {label}\n{table_descriptions}")
    } else {
        String::new()
    };

    let role = if is_mongo {
        mongo_prompt(locale).role
    } else if is_redis {
        redis_prompt(locale).role
    } else {
        t.role
    };

    format!(
        "{role}\n\n## {}\n{}\n- {} : {dialect}\n- {schema_knowledge_line}{schema_section}{func_descriptions}{context_section}{dialect_section}\n\n## Instructions\n{instruction_lines}",
        t.context_label,
        target_lines.join("\n"),
        t.driver_label,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_and_trino_target() {
        assert_eq!(resolve_locale(Some("FR-ca")), Locale::Fr);
        assert_eq!(resolve_locale(Some("de")), Locale::En);
        assert_eq!(resolve_locale(None), Locale::En);
        assert_eq!(parse_trino_target(" Hive/\"Sales\" "), (Some("hive".into()), Some("Sales".into())));
        assert_eq!(parse_trino_target(" . "), (None, None));
    }
}
