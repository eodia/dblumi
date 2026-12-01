//! Integration tests against a live server, run only when
//! `DBLUMI_TEST_MONGO_URL` is set (e.g. `mongodb://127.0.0.1:27017/`).

use std::sync::Arc;

use dblumi_driver::{
    ConnectContext, DbDriver, Driver, DriverError, DriverPool, ExecutionResult, PoolOptions, RunOptions,
    SortDirection, SortKey,
};
use dblumi_drv_mongodb::DRIVER;
use serde_json::{json, Value};

async fn pool(suffix: &str) -> Option<(Arc<dyn DriverPool>, String)> {
    let url = std::env::var("DBLUMI_TEST_MONGO_URL").ok().filter(|u| !u.is_empty())?;
    let opts = PoolOptions { host: Some(url), ..PoolOptions::new(DbDriver::Mongodb) };
    let ctx = ConnectContext { database_path: String::new(), sqlite_allowed_dir: None };
    let pool = DRIVER.connect(&opts, &ctx).await.expect("connect");
    Some((pool, format!("dblumi_it_{}_{suffix}", std::process::id())))
}

async fn try_run(pool: &Arc<dyn DriverPool>, db: &str, text: &str, limit: u32, offset: u64, sort: Vec<SortKey>) -> Result<ExecutionResult, DriverError> {
    let (statement, _) = DRIVER.prepare(text).unwrap_or_else(|e| panic!("{text}: {}", e.0));
    let opts = RunOptions { limit, offset, sort, target: Some(db.to_string()) };
    pool.run_statement(&statement, &opts).await
}

async fn run(pool: &Arc<dyn DriverPool>, db: &str, text: &str) -> ExecutionResult {
    try_run(pool, db, text, 100, 0, vec![]).await.unwrap_or_else(|e| panic!("{text}: {}", e.message))
}

fn col(r: &ExecutionResult, name: &str) -> Vec<Value> {
    r.rows.iter().map(|row| row.get(name).cloned().unwrap_or(Value::Null)).collect()
}

#[tokio::test]
async fn queries_and_writes() {
    let Some((pool, db)) = pool("q").await else {
        eprintln!("DBLUMI_TEST_MONGO_URL not set: skipped");
        return;
    };
    let target = Some(db.as_str());
    pool.ping(target).await.expect("ping");

    let r = run(
        &pool,
        &db,
        r#"db.people.insertMany([
            { _id: 1, name: "Ada", age: 36, born: ISODate("1815-12-10T00:00:00Z"), tags: ["math"] },
            { _id: 2, name: "Grace", age: 85, n: NumberLong("9007199254740993") },
            { _id: 3, name: "Alan", age: 41, d: NumberDecimal("1.50"), oid: ObjectId("65f1c0ffee0000000000abcd") },
            { _id: 4, name: "Edsger", age: 72 }
        ])"#,
    )
    .await;
    eprintln!("insertMany → {:?}", r.rows);
    assert_eq!(r.row_count, 4);
    assert_eq!(col(&r, "insertedIds"), vec![json!([1, 2, 3, 4])]);

    // Paging and grid sort.
    let sort = vec![SortKey { column: "age".into(), direction: SortDirection::Desc }];
    let r = try_run(&pool, &db, "db.people.find({})", 2, 1, sort).await.unwrap();
    assert_eq!(col(&r, "name"), vec![json!("Edsger"), json!("Alan")]);
    assert_eq!(r.columns.first().map(|c| c.name.as_str()), Some("_id"));

    // Value serialisation.
    let r = run(&pool, &db, "db.people.find({ _id: { $in: [1, 2, 3] } }).sort({ _id: 1 })").await;
    eprintln!("values → {:?}", r.rows);
    assert_eq!(col(&r, "born")[0], json!("1815-12-10T00:00:00.000Z"));
    assert_eq!(col(&r, "oid")[2], json!("65f1c0ffee0000000000abcd"));
    assert_eq!(col(&r, "d")[2], json!("1.50"));

    // User skip/limit combined with the page.
    let r = run(&pool, &db, "db.people.find().sort({ _id: 1 }).skip(1).limit(2)").await;
    assert_eq!(col(&r, "_id"), vec![json!(2), json!(3)]);
    let r = try_run(&pool, &db, "db.people.find().sort({ _id: 1 }).limit(3)", 100, 2, vec![]).await.unwrap();
    assert_eq!(col(&r, "_id"), vec![json!(3)]);

    let r = run(&pool, &db, "db.people.aggregate([{ $match: { age: { $gt: 40 } } }, { $sort: { age: 1 } }])").await;
    assert_eq!(col(&r, "name"), vec![json!("Alan"), json!("Edsger"), json!("Grace")]);

    // Grid totals.
    assert_eq!(pool.count("db.people.find()", target).await.unwrap(), Some(4.0));
    assert_eq!(pool.count("db.people.find({ age: { $gt: 40 } })", target).await.unwrap(), Some(3.0));
    assert_eq!(pool.count("db.people.aggregate([{ $match: { age: 36 } }])", target).await.unwrap(), Some(1.0));
    assert_eq!(pool.count("db.people.deleteMany({})", target).await.unwrap(), None);
    assert!(pool.count("db.people.find(", target).await.is_err());

    // Writes.
    let r = run(&pool, &db, "db.people.updateOne({ _id: 4 }, { $set: { age: 73 } })").await;
    eprintln!("updateOne → {:?}", r.rows);
    assert_eq!(col(&r, "modifiedCount"), vec![json!(1)]);
    let r = run(&pool, &db, "db.people.countDocuments({ age: 73 })").await;
    eprintln!("countDocuments → {:?}", r.rows);
    let r = run(&pool, &db, "db.people.findOne({ _id: 4 }, { name: 1 })").await;
    assert_eq!(r.rows, vec![json!({ "_id": 4, "name": "Edsger" }).as_object().unwrap().clone()]);
    let r = run(&pool, &db, "db.people.distinct('name')").await;
    eprintln!("distinct → {:?}", r.rows);
    let r = run(&pool, &db, "db.people.createIndex({ name: 1 }, { unique: true })").await;
    eprintln!("createIndex → {:?}", r.rows);
    let err = try_run(&pool, &db, "db.people.insertOne({ _id: 9, name: 'Ada' })", 100, 0, vec![]).await.unwrap_err();
    eprintln!("duplicate → {} ({:?})", err.message, err.code);
    assert!(err.message.contains("E11000"));
    let r = run(&pool, &db, "db.people.bulkWrite([{ insertOne: { document: { _id: 10 } } }, { deleteOne: { filter: { _id: 1 } } }])").await;
    eprintln!("bulkWrite → {:?}", r.rows);
    let r = run(&pool, &db, "db.people.getIndexes()").await;
    eprintln!("getIndexes → {:?}", r.rows);
    let r = run(&pool, &db, "db.people.find().explain()").await;
    assert!(!r.rows.is_empty());
    let r = run(&pool, &db, "db.getSiblingDB('admin').runCommand({ ping: 1 })").await;
    eprintln!("ping → {:?}", r.rows);

    run(&pool, &db, "db.dropDatabase()").await;
    pool.close().await;
}

#[tokio::test]
async fn introspection() {
    let Some((pool, db)) = pool("i").await else {
        eprintln!("DBLUMI_TEST_MONGO_URL not set: skipped");
        return;
    };
    let target = Some(db.as_str());
    run(&pool, &db, r#"db.items.insertMany([{ sku: "a", qty: 1, meta: { color: "red" } }, { sku: "b", qty: 2.5 }])"#).await;
    run(&pool, &db, r#"db.items.createIndex({ sku: 1 }, { name: "by_sku" })"#).await;

    let schema = pool.schema(target).await.expect("schema");
    let items = schema.tables.iter().find(|t| t.name == "items").expect("items collection");
    let fields: Vec<_> = items.columns.iter().map(|c| c.name.as_str()).collect();
    eprintln!("schema fields → {fields:?}");
    assert!(fields.contains(&"_id") && fields.contains(&"sku") && fields.contains(&"qty"));
    assert!(items.indexes.iter().any(|i| i.name == "by_sku"));

    assert_eq!(pool.table_count("items", target).await.unwrap(), 2.0);
    assert!(pool.list_databases(target).await.unwrap().contains(&db));
    eprintln!("stats → {}", pool.stats(target).await.unwrap());
    let dump = pool.dump_table("items", true, target).await.unwrap();
    eprintln!("dump →\n{dump}");
    assert!(dump.contains("items") && dump.contains("by_sku"));

    let r = run(&pool, &db, "show collections").await;
    eprintln!("show collections → {:?}", r.rows);
    let r = run(&pool, &db, "db.getCollectionInfos()").await;
    assert!(!r.rows.is_empty());
    let r = run(&pool, &db, "db.dropDatabase()").await;
    eprintln!("dropDatabase → {:?}", r.rows);
    pool.close().await;
}
