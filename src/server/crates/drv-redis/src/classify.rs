//! Command classes of `lib/redis.ts`: what is refused, what needs a dedicated
//! connection, what only reads, and the guardrail.

use dblumi_driver::value::js_to_number;
use dblumi_driver::Guardrail;
use serde_json::Value;

use crate::command::js_trim;

/// Would hijack or kill the shared connection (pub/sub, replication, protocol switch).
const REJECTED: &[&str] = &[
    "SUBSCRIBE", "PSUBSCRIBE", "SSUBSCRIBE", "UNSUBSCRIBE", "PUNSUBSCRIBE", "SUNSUBSCRIBE", "MONITOR", "SYNC", "PSYNC",
    "HELLO", "QUIT", "RESET", "AUTH",
];

/// Change the connection's state: they run on a dedicated connection, never on the shared one.
const SESSION: &[&str] = &["SELECT", "MULTI", "EXEC", "DISCARD", "WATCH", "UNWATCH", "READONLY", "READWRITE", "ASKING"];

const BLOCKING: &[&str] =
    &["BLPOP", "BRPOP", "BRPOPLPUSH", "BLMOVE", "BLMPOP", "BZPOPMIN", "BZPOPMAX", "BZMPOP", "WAIT", "WAITAOF"];

const READS: &[&str] = &[
    "GET", "MGET", "GETRANGE", "SUBSTR", "STRLEN", "LCS", "EXISTS", "TYPE", "TTL", "PTTL", "EXPIRETIME", "PEXPIRETIME",
    "SCAN", "HSCAN", "SSCAN", "ZSCAN", "RANDOMKEY", "DBSIZE", "INFO", "TIME", "PING", "ECHO", "LASTSAVE",
    "HGET", "HMGET", "HGETALL", "HKEYS", "HVALS", "HLEN", "HEXISTS", "HSTRLEN", "HRANDFIELD",
    "LRANGE", "LLEN", "LINDEX", "LPOS",
    "SMEMBERS", "SISMEMBER", "SMISMEMBER", "SCARD", "SRANDMEMBER", "SINTER", "SUNION", "SDIFF", "SINTERCARD",
    "ZRANGE", "ZRANGEBYSCORE", "ZRANGEBYLEX", "ZREVRANGE", "ZREVRANGEBYSCORE", "ZREVRANGEBYLEX", "ZSCORE", "ZMSCORE",
    "ZRANK", "ZREVRANK", "ZCARD", "ZCOUNT", "ZLEXCOUNT", "ZRANDMEMBER", "ZINTER", "ZUNION", "ZDIFF", "ZINTERCARD",
    "XRANGE", "XREVRANGE", "XLEN", "XINFO", "XPENDING", "XREAD",
    "GETBIT", "BITCOUNT", "BITPOS", "BITFIELD_RO", "PFCOUNT",
    "GEOPOS", "GEODIST", "GEOHASH", "GEOSEARCH", "GEORADIUS_RO", "GEORADIUSBYMEMBER_RO",
    "SORT_RO", "EVAL_RO", "EVALSHA_RO", "FCALL_RO", "DUMP", "TOUCH",
    "JSON.GET", "JSON.MGET", "JSON.TYPE", "JSON.OBJKEYS", "JSON.OBJLEN", "JSON.ARRLEN", "JSON.STRLEN",
    "FT.SEARCH", "FT.AGGREGATE", "FT.INFO", "FT._LIST", "FT.EXPLAIN", "TS.GET", "TS.MGET", "TS.RANGE", "TS.REVRANGE", "TS.INFO",
];

/// Read-only subcommands of administrative commands.
fn read_subcommands(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "CONFIG" => &["GET"],
        "CLIENT" => &["LIST", "INFO", "ID", "GETNAME"],
        "MEMORY" => &["USAGE", "STATS", "DOCTOR", "MALLOC-STATS"],
        "OBJECT" => &["ENCODING", "IDLETIME", "FREQ", "REFCOUNT"],
        "SLOWLOG" => &["GET", "LEN"],
        "COMMAND" => &["INFO", "COUNT", "DOCS", "LIST", "GETKEYS"],
        "LATENCY" => &["LATEST", "HISTORY", "DOCTOR"],
        "CLUSTER" => &["INFO", "NODES", "SLOTS", "SHARDS", "KEYSLOT", "COUNTKEYSINSLOT"],
        "ACL" => &["LIST", "USERS", "WHOAMI", "CAT", "GETUSER", "LOG"],
        "SCRIPT" => &["EXISTS"],
        "FUNCTION" => &["LIST", "STATS", "DUMP"],
        "XINFO" => &["STREAM", "GROUPS", "CONSUMERS"],
        _ => return None,
    })
}

/// JS `toUpperCase` of an optional argument (`''` when absent).
pub(crate) fn upper(s: Option<&String>) -> String {
    s.map(|s| s.to_uppercase()).unwrap_or_default()
}

pub fn redis_command_name(args: &[String]) -> String {
    upper(args.first())
}

pub(crate) fn is_blocking(args: &[String]) -> bool {
    let name = redis_command_name(args);
    if BLOCKING.contains(&name.as_str()) {
        return true;
    }
    (name == "XREAD" || name == "XREADGROUP") && args.iter().any(|a| a.to_uppercase() == "BLOCK")
}

pub(crate) fn needs_dedicated(args: &[String]) -> bool {
    let name = redis_command_name(args);
    if SESSION.contains(&name.as_str()) || is_blocking(args) {
        return true;
    }
    // CLIENT SETNAME / CLIENT REPLY… change the connection itself.
    name == "CLIENT" && !read_subcommands("CLIENT").is_some_and(|s| s.contains(&upper(args.get(1)).as_str()))
}

pub(crate) fn is_read(args: &[String]) -> bool {
    let name = redis_command_name(args);
    if READS.contains(&name.as_str()) {
        return true;
    }
    read_subcommands(&name).is_some_and(|s| s.contains(&upper(args.get(1)).as_str()))
}

/// `detectRedisGuardrail`: same five levels as the SQL guardrail.
pub fn detect_redis_guardrail(args: &[String]) -> Guardrail {
    let name = redis_command_name(args);
    let sub = upper(args.get(1));
    if name == "FLUSHALL" || name == "FLUSHDB" {
        return Guardrail::new(
            4,
            "Opération critique irréversible",
            if name == "FLUSHALL" {
                "Cette commande supprime toutes les clés de toutes les bases du serveur."
            } else {
                "Cette commande supprime toutes les clés de la base."
            },
        );
    }
    if name == "SHUTDOWN" || (name == "DEBUG" && sub != "OBJECT") {
        return Guardrail::new(4, "Arrêt ou plantage du serveur", "Cette commande peut arrêter le serveur Redis.");
    }
    if is_read(args) {
        return Guardrail::SAFE;
    }
    if name == "KEYS" {
        return Guardrail::new(
            2,
            "KEYS bloque le serveur",
            "KEYS parcourt toutes les clés en une fois et bloque Redis pendant ce temps. Préférez SCAN 0 MATCH motif.",
        );
    }
    const ADMIN: &[&str] =
        &["CONFIG", "SCRIPT", "FUNCTION", "CLUSTER", "ACL", "MODULE", "REPLICAOF", "SLAVEOF", "SWAPDB", "MIGRATE", "FAILOVER"];
    if ADMIN.contains(&name.as_str()) || (name == "CLIENT" && ["KILL", "PAUSE", "NO-EVICT"].contains(&sub.as_str())) {
        return Guardrail::new(
            3,
            "Commande d’administration",
            "Cette commande modifie la configuration ou l’état du serveur Redis.",
        );
    }
    if name == "EVAL" || name == "EVALSHA" || name == "FCALL" {
        return Guardrail::new(1, "Script côté serveur", "Ce script Lua peut lire et modifier n’importe quelle clé.");
    }
    Guardrail::new(1, format!("{name} — modification de données"), "Cette commande va modifier des données en base.")
}

/// `assertRunnable`: refuses what cannot run through the editor, with an explanation.
pub fn assert_runnable(args: &[String]) -> Result<(), String> {
    let name = redis_command_name(args);
    if REJECTED.contains(&name.as_str()) {
        let why = if name == "AUTH" || name == "HELLO" {
            "les identifiants se règlent dans la connexion"
        } else if name.ends_with("SUBSCRIBE") || name == "MONITOR" {
            "le résultat est un flux continu, pas une réponse"
        } else {
            "elle détournerait la connexion partagée"
        };
        return Err(format!("{name} n'est pas supporté dans l'éditeur : {why}."));
    }
    Ok(())
}

/// `redisDatabaseIndex`: the `database` field as a db index, 0 when invalid.
pub fn redis_database_index(database: Option<&str>) -> i64 {
    let t = js_trim(database.unwrap_or(""));
    let n = if t.is_empty() { 0.0 } else { js_to_number(&Value::String(t.to_string())) };
    if n.fract() == 0.0 && (0.0..100_000.0).contains(&n) {
        n as i64
    } else {
        0
    }
}

/// `keyGroup`: prefix group of a key, `user:42:profile` → `user:*`.
pub fn key_group(key: &str) -> String {
    match key.find(':') {
        Some(sep) if sep > 0 => format!("{}:*", &key[..sep]),
        _ => "*".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::parse_redis_command;

    fn level(cmd: &str) -> u8 {
        detect_redis_guardrail(&parse_redis_command(cmd).unwrap()).level
    }

    #[test]
    fn lets_reads_through() {
        for cmd in [
            "GET a",
            "HGETALL user:1",
            "SCAN 0 MATCH *",
            "CONFIG GET maxmemory",
            "CLIENT LIST",
            "INFO memory",
            "XREAD BLOCK 0 STREAMS s $",
        ] {
            assert_eq!(level(cmd), 0, "{cmd}");
        }
    }

    #[test]
    fn flags_writes_scripts_keys_administration_and_wipes() {
        assert_eq!(level("SET a 1"), 1);
        assert_eq!(level("DEL a b"), 1);
        assert_eq!(level("EVAL \"return 1\" 0"), 1);
        assert_eq!(level("KEYS *"), 2);
        assert_eq!(level("CONFIG SET maxmemory 1gb"), 3);
        assert_eq!(level("CLIENT KILL ID 12"), 3);
        assert_eq!(level("flushdb"), 4);
        assert_eq!(level("FLUSHALL ASYNC"), 4);
        assert_eq!(level("SHUTDOWN NOSAVE"), 4);
        assert_eq!(level("DEBUG OBJECT k"), 1);
        let g = detect_redis_guardrail(&["del".to_string()]);
        assert_eq!(g.message, "DEL — modification de données");
        assert_eq!(g.details, "Cette commande va modifier des données en base.");
    }

    #[test]
    fn refuses_commands_that_hijack_the_shared_connection() {
        for cmd in ["SUBSCRIBE news", "MONITOR", "AUTH secret", "QUIT"] {
            let err = assert_runnable(&parse_redis_command(cmd).unwrap()).unwrap_err();
            assert!(err.contains("n'est pas supporté"), "{cmd}");
        }
        assert_eq!(
            assert_runnable(&["auth".into(), "x".into()]).unwrap_err(),
            "AUTH n'est pas supporté dans l'éditeur : les identifiants se règlent dans la connexion."
        );
        assert_eq!(
            assert_runnable(&["MONITOR".into()]).unwrap_err(),
            "MONITOR n'est pas supporté dans l'éditeur : le résultat est un flux continu, pas une réponse."
        );
        assert_eq!(
            assert_runnable(&["QUIT".into()]).unwrap_err(),
            "QUIT n'est pas supporté dans l'éditeur : elle détournerait la connexion partagée."
        );
        assert!(assert_runnable(&["GET".into(), "a".into()]).is_ok());
    }

    #[test]
    fn classifies_dedicated_and_blocking_commands() {
        let args = |s: &str| parse_redis_command(s).unwrap();
        assert!(needs_dedicated(&args("select 2")));
        assert!(needs_dedicated(&args("BLPOP q 0")));
        assert!(needs_dedicated(&args("XREAD block 0 STREAMS s $")));
        assert!(needs_dedicated(&args("CLIENT SETNAME x")));
        assert!(!needs_dedicated(&args("CLIENT LIST")));
        assert!(!needs_dedicated(&args("GET a")));
        assert!(is_blocking(&args("XREADGROUP GROUP g c BLOCK 10 STREAMS s >")));
        assert!(!is_blocking(&args("XREAD STREAMS s 0")));
    }

    #[test]
    fn groups_keys_by_their_first_prefix() {
        assert_eq!(key_group("user:42:profile"), "user:*");
        assert_eq!(key_group("counter"), "*");
        assert_eq!(key_group(":odd"), "*");
    }

    #[test]
    fn reads_the_database_index_zero_when_invalid() {
        assert_eq!(redis_database_index(Some("3")), 3);
        assert_eq!(redis_database_index(Some(" 2 ")), 2);
        assert_eq!(redis_database_index(Some("")), 0);
        assert_eq!(redis_database_index(Some("abc")), 0);
        assert_eq!(redis_database_index(Some("1.5")), 0);
        assert_eq!(redis_database_index(Some("-1")), 0);
        assert_eq!(redis_database_index(Some("100000")), 0);
        assert_eq!(redis_database_index(None), 0);
    }
}
