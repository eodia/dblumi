//! `detectMongoGuardrail` of mongo.ts: same five levels as the SQL guardrail.

use dblumi_driver::Guardrail;

use crate::shell::MongoCommand;
use crate::val::Val;

const READ_COLLECTION_METHODS: [&str; 10] = [
    "find",
    "findOne",
    "count",
    "countDocuments",
    "estimatedDocumentCount",
    "distinct",
    "getIndexes",
    "indexes",
    "getIndexSpecs",
    "stats",
];
const READ_DB_METHODS: [&str; 10] = [
    "getCollectionNames",
    "getCollectionInfos",
    "listCollections",
    "stats",
    "serverStatus",
    "version",
    "getName",
    "getUsers",
    "getRoles",
    "currentOp",
];
/// runCommand() documents whose first key names a read-only command.
const READ_COMMANDS: [&str; 28] = [
    "ping",
    "hello",
    "isMaster",
    "ismaster",
    "buildInfo",
    "buildinfo",
    "serverStatus",
    "dbStats",
    "dbstats",
    "collStats",
    "listCollections",
    "listIndexes",
    "listDatabases",
    "find",
    "count",
    "distinct",
    "explain",
    "connectionStatus",
    "hostInfo",
    "getParameter",
    "usersInfo",
    "rolesInfo",
    "currentOp",
    "top",
    "validate",
    "getLog",
    "replSetGetStatus",
    "dataSize",
];
/// Operators whose value is JavaScript executed by mongod.
const SERVER_JS_OPERATORS: [&str; 3] = ["$where", "$function", "$accumulator"];

fn guard(level: u8, message: impl Into<String>, details: &str) -> Guardrail {
    Guardrail::new(level, message, details)
}

pub(crate) fn is_empty_filter(v: Option<&Val>) -> bool {
    match v {
        None | Some(Val::Null) => true,
        Some(Val::Obj(o)) => o.is_empty(),
        _ => false,
    }
}

fn contains_server_js(value: &Val, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match value {
        Val::Arr(a) => a.iter().any(|v| contains_server_js(v, depth + 1)),
        Val::Obj(o) => o.iter().any(|(k, v)| SERVER_JS_OPERATORS.contains(&k.as_str()) || contains_server_js(v, depth + 1)),
        _ => false,
    }
}

pub fn detect_mongo_guardrail(cmd: &MongoCommand) -> Guardrail {
    let base = command_guardrail(cmd);
    // JavaScript runs inside mongod with the user's rights: never silently —
    // and never replayed behind the user's back by the grid's row count.
    if base.level == 0 {
        if let Some(call) = cmd.call() {
            let mut all = vec![Val::Arr(call.args.clone())];
            all.extend(cmd.chain().iter().map(|c| Val::Arr(c.args.clone())));
            if contains_server_js(&Val::Arr(all), 0) {
                return guard(
                    1,
                    "Code JavaScript côté serveur",
                    "Cette commande exécute du JavaScript ($where, $function ou $accumulator) sur le serveur MongoDB.",
                );
            }
        }
    }
    base
}

fn command_guardrail(cmd: &MongoCommand) -> Guardrail {
    match cmd {
        MongoCommand::Show(_) => Guardrail::SAFE,
        MongoCommand::Db { call, .. } => db_guardrail(&call.method, &call.args),
        MongoCommand::Collection { collection, call, .. } => collection_guardrail(collection, &call.method, &call.args),
    }
}

fn db_guardrail(method: &str, args: &[Val]) -> Guardrail {
    if method == "dropDatabase" {
        return guard(
            4,
            "Opération critique irréversible",
            "Cette opération supprime définitivement la base de données et toutes ses collections.",
        );
    }
    if READ_DB_METHODS.contains(&method) {
        return Guardrail::SAFE;
    }
    if method == "aggregate" {
        return aggregate_guard(args);
    }
    if method == "runCommand" || method == "adminCommand" {
        let empty = crate::val::Obj::new();
        let doc = args.first().and_then(Val::as_obj).unwrap_or(&empty);
        let first = doc.keys().next().map(String::as_str);
        match first {
            Some("dropDatabase") => {
                return guard(4, "Opération critique irréversible", "Cette commande supprime définitivement la base de données.")
            }
            Some("shutdown") => return guard(4, "Arrêt du serveur", "Cette commande arrête le serveur MongoDB."),
            Some("drop" | "dropIndexes" | "renameCollection") => {
                return guard(3, "Opération structurelle dangereuse", "Cette commande supprime ou renomme des objets de la base.")
            }
            Some("dropUser" | "dropRole" | "dropAllUsersFromDatabase" | "dropAllRolesFromDatabase") => {
                return guard(3, "Suppression de comptes", "Cette commande supprime des utilisateurs ou des rôles de la base.")
            }
            _ => {}
        }
        // The raw write commands behind deleteMany({}) / updateMany({}, …).
        let statements = |key: &str| -> Vec<&crate::val::Obj> {
            match doc.get(key) {
                Some(Val::Arr(a)) => a.iter().filter_map(Val::as_obj).collect(),
                _ => vec![],
            }
        };
        if first == Some("delete")
            && statements("deletes")
                .iter()
                .any(|d| is_empty_filter(d.get("q")) && !matches!(d.get("limit"), Some(Val::Num(n)) if *n == 1.0))
        {
            return guard(2, "delete sans filtre", "Cette commande va supprimer tous les documents de la collection.");
        }
        if first == Some("update")
            && statements("updates")
                .iter()
                .any(|u| is_empty_filter(u.get("q")) && matches!(u.get("multi"), Some(Val::Bool(true))))
        {
            return guard(2, "update multi sans filtre", "Cette commande va modifier tous les documents de la collection.");
        }
        if first == Some("aggregate") && args.first().is_some_and(|a| matches!(a, Val::Obj(_))) {
            return aggregate_guard(&[doc.get("pipeline").cloned().unwrap_or(Val::Arr(vec![]))]);
        }
        if first.is_some_and(|f| READ_COMMANDS.contains(&f)) {
            return Guardrail::SAFE;
        }
        return guard(1, "Commande non reconnue", "L'effet de cette commande n'a pas pu être déterminé.");
    }
    guard(1, format!("db.{method}() — modification"), "Cette commande modifie la base de données.")
}

fn collection_guardrail(collection: &str, method: &str, args: &[Val]) -> Guardrail {
    if READ_COLLECTION_METHODS.contains(&method) {
        return Guardrail::SAFE;
    }
    if method == "aggregate" {
        return aggregate_guard(args);
    }
    match method {
        "drop" => {
            return Guardrail::new(
                3,
                "Suppression de collection",
                format!("La collection {collection} et tous ses documents seront supprimés définitivement."),
            )
        }
        "dropIndex" | "dropIndexes" | "renameCollection" => {
            return guard(3, "Opération structurelle dangereuse", "Cette opération modifie ou supprime des objets de la collection.")
        }
        "updateMany" | "deleteMany" | "remove" => {
            if is_empty_filter(args.first()) {
                return if method == "updateMany" {
                    guard(2, "updateMany sans filtre", "Cette commande va modifier tous les documents de la collection.")
                } else {
                    guard(2, "deleteMany sans filtre", "Cette commande va supprimer tous les documents de la collection.")
                };
            }
        }
        "update" => {
            let multi = matches!(args.get(2), Some(Val::Obj(o)) if matches!(o.get("multi"), Some(Val::Bool(true))));
            if multi && is_empty_filter(args.first()) {
                return guard(2, "update multi sans filtre", "Cette commande va modifier tous les documents de la collection.");
            }
        }
        "bulkWrite" => {
            let ops: Vec<&crate::val::Obj> = match args.first() {
                Some(Val::Arr(a)) => a.iter().filter_map(Val::as_obj).collect(),
                _ => vec![],
            };
            let wipes = ops.iter().any(|op| {
                ["deleteMany", "updateMany"]
                    .iter()
                    .any(|k| matches!(op.get(k), Some(Val::Obj(inner)) if is_empty_filter(inner.get("filter"))))
            });
            if wipes {
                return guard(
                    2,
                    "bulkWrite sans filtre",
                    "Une opération du lot modifie ou supprime tous les documents de la collection.",
                );
            }
        }
        _ => {}
    }
    guard(1, format!("{method} — modification de données"), "Cette commande va modifier des données en base.")
}

fn aggregate_guard(args: &[Val]) -> Guardrail {
    let stages: &[Val] = match args.first() {
        Some(Val::Arr(a)) => a,
        _ => args,
    };
    match stages.last() {
        Some(Val::Obj(last)) if last.has("$out") => guard(
            3,
            "Agrégation avec $out",
            "La collection cible de $out sera entièrement remplacée par le résultat du pipeline.",
        ),
        Some(Val::Obj(last)) if last.has("$merge") => {
            guard(2, "Agrégation avec $merge", "Le résultat du pipeline sera fusionné dans une collection existante.")
        }
        _ => Guardrail::SAFE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::parse_mongo_command;

    fn guard_of(src: &str) -> Guardrail {
        detect_mongo_guardrail(&parse_mongo_command(src).unwrap())
    }

    fn level(src: &str) -> u8 {
        guard_of(src).level
    }

    #[test]
    fn lets_reads_through() {
        assert_eq!(level("db.users.find({})"), 0);
        assert_eq!(level(r#"db.users.aggregate([{ $group: { _id: "$a" } }])"#), 0);
        assert_eq!(level("db.getCollectionNames()"), 0);
        assert_eq!(level("show dbs"), 0);
        assert_eq!(level("db.runCommand({ dbStats: 1 })"), 0);
    }

    #[test]
    fn asks_for_confirmation_on_writes() {
        assert_eq!(level("db.users.insertOne({ a: 1 })"), 1);
        assert_eq!(level("db.users.updateOne({ _id: 1 }, { $set: { a: 2 } })"), 1);
        assert_eq!(level("db.users.deleteMany({ a: 1 })"), 1);
        assert_eq!(level(r#"db.runCommand({ create: "x" })"#), 1);
        let g = guard_of("db.users.insertOne({ a: 1 })");
        assert_eq!(g.message, "insertOne — modification de données");
        assert_eq!(guard_of("db.createCollection(\"x\")").message, "db.createCollection() — modification");
    }

    #[test]
    fn warns_on_filterless_update_many_delete_many() {
        let g = guard_of("db.users.deleteMany({})");
        assert_eq!(g.level, 2);
        assert!(g.message.contains("deleteMany"));
        assert_eq!(level("db.users.updateMany({}, { $set: { a: 1 } })"), 2);
        assert_eq!(level("db.users.remove({})"), 2);
        assert_eq!(level(r#"db.users.aggregate([{ $match: {} }, { $merge: "other" }])"#), 2);
        assert_eq!(level("db.users.update({}, { $set: { a: 1 } }, { multi: true })"), 2);
        assert_eq!(level("db.users.update({}, { $set: { a: 1 } })"), 1);
    }

    #[test]
    fn flags_destructive_structure_changes() {
        assert_eq!(level("db.users.drop()"), 3);
        assert_eq!(
            guard_of("db.users.drop()").details,
            "La collection users et tous ses documents seront supprimés définitivement."
        );
        assert_eq!(level(r#"db.users.dropIndex("a_1")"#), 3);
        assert_eq!(level(r#"db.users.aggregate([{ $out: "users_copy" }])"#), 3);
        assert_eq!(level(r#"db.runCommand({ drop: "users" })"#), 3);
    }

    #[test]
    fn sees_wipes_and_account_removals_behind_raw_commands_and_bulk_write() {
        assert_eq!(level(r#"db.runCommand({ delete: "users", deletes: [{ q: {}, limit: 0 }] })"#), 2);
        assert_eq!(level(r#"db.runCommand({ delete: "users", deletes: [{ q: { a: 1 }, limit: 0 }] })"#), 1);
        assert_eq!(level(r#"db.runCommand({ update: "users", updates: [{ q: {}, u: { $set: { a: 1 } }, multi: true }] })"#), 2);
        assert_eq!(level(r#"db.runCommand({ dropUser: "bob" })"#), 3);
        assert_eq!(level("db.adminCommand({ shutdown: 1 })"), 4);
        assert_eq!(level("db.users.bulkWrite([{ insertOne: { document: {} } }, { deleteMany: { filter: {} } }])"), 2);
        assert_eq!(level(r#"db.runCommand({ aggregate: "c", pipeline: [{ $out: "x" }], cursor: {} })"#), 3);
        assert_eq!(level(r#"db.runCommand({ delete: "users", deletes: [{ q: {}, limit: 1 }] })"#), 1);
    }

    #[test]
    fn asks_before_running_server_side_javascript() {
        assert_eq!(level(r#"db.users.find({ $where: "this.a > 1" })"#), 1);
        assert_eq!(
            level(r#"db.users.aggregate([{ $match: { $expr: { $function: { body: "function() { return true }", args: [], lang: "js" } } } }])"#),
            1
        );
        assert_eq!(guard_of(r#"db.users.find({}).sort({ $where: 1 })"#).message, "Code JavaScript côté serveur");
    }

    #[test]
    fn treats_drop_database_as_critical_however_it_is_spelled() {
        assert_eq!(level("db.dropDatabase()"), 4);
        assert_eq!(level("db.runCommand({ dropDatabase: 1 })"), 4);
    }
}
