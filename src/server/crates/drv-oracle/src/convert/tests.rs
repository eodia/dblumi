use super::*;
use dblumi_driver::row;

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn builds_the_connect_string() {
    let mut opts = PoolOptions::new(DbDriver::Oracle);
    opts.host = Some("db".into());
    opts.port = Some(1521);
    assert_eq!(connect_string(&opts), "db:1521");
    opts.database = Some(String::new());
    assert_eq!(connect_string(&opts), "db:1521");
    opts.database = Some("FREEPDB1".into());
    assert_eq!(connect_string(&opts), "db:1521/FREEPDB1");
}

#[test]
fn renames_duplicate_columns_like_node_oracledb() {
    assert_eq!(dedup_names(&names(&["A", "B"])), names(&["A", "B"]));
    assert_eq!(dedup_names(&names(&["ID", "ID", "ID"])), names(&["ID", "ID_1", "ID_2"]));
    // An existing `ID_1` column keeps its name; the duplicate takes the next free suffix.
    assert_eq!(dedup_names(&names(&["ID", "ID_1", "ID"])), names(&["ID", "ID_1", "ID_2"]));
}

#[test]
fn parses_numbers_like_parse_float() {
    assert_eq!(number_value("42"), json!(42));
    assert_eq!(number_value(".5"), json!(0.5));
    assert_eq!(number_value("-1,25"), json!(-1.25));
    assert_eq!(number_value("1E+125"), json!(1e125));
    assert_eq!(number_value("~"), Value::Null);
}

#[test]
fn dates_follow_node_date_semantics() {
    let local = Local.with_ymd_and_hms(2024, 1, 15, 10, 30, 5).earliest().unwrap();
    let expected = format!("{}", local.with_timezone(&chrono::Utc).format("%Y-%m-%dT%H:%M:%S.123Z"));
    assert_eq!(local_date_json(2024, 1, 15, 10, 30, 5, 123), json!(expected));
    // `new Date(50, 0, 1)` is in 1950.
    assert!(local_date_json(50, 1, 1, 12, 0, 0, 0).as_str().unwrap().starts_with("1950-01-01"));
    assert_eq!(utc_date_json(2024, 1, 1, 0, 0, 0, 0, 60), json!("2023-12-31T23:00:00.000Z"));
    assert_eq!(utc_date_json(2024, 1, 1, 0, 0, 0, 7, 0), json!("2024-01-01T00:00:00.007Z"));
    assert_eq!(utc_date_json(2024, 2, 30, 0, 0, 0, 0, 0), Value::Null);
    assert_eq!(date_json(-62_198_755_200_000), json!("-000001-01-01T00:00:00.000Z"));
}

#[test]
fn intervals_keep_the_node_key_order() {
    assert_eq!(interval_ym_json(2, 3).to_string(), r#"{"months":3,"years":2}"#);
    assert_eq!(
        interval_ds_json(1, 2, 3, 4, 500_000_000).to_string(),
        r#"{"fseconds":500000000,"seconds":4,"minutes":3,"hours":2,"days":1}"#
    );
}

#[test]
fn binds_json_values() {
    assert_eq!(bind_value(&Value::Null), BindValue::Null);
    assert_eq!(bind_value(&json!(true)), BindValue::Int(1));
    assert_eq!(bind_value(&json!(7)), BindValue::Int(7));
    assert_eq!(bind_value(&json!(7.0)), BindValue::Int(7));
    assert_eq!(bind_value(&json!(-0.25)), BindValue::Decimal { text: "-0.25".into(), format: "9.99".into() });
    assert_eq!(bind_value(&json!(1.5e300)), BindValue::Double(1.5e300));
    assert_eq!(bind_value(&json!("x")), BindValue::Text("x".into()));
    assert_eq!(bind_value(&dblumi_driver::value::buffer_json(b"ab")), BindValue::Bytes(b"ab".to_vec()));
    assert_eq!(bind_value(&json!({"a": 1})), BindValue::Text(r#"{"a":1}"#.into()));
}

#[test]
fn pads_oracle_error_codes() {
    assert_eq!(ora_code(955), "ORA-00955");
    assert_eq!(ora_code(12541), "ORA-12541");
}

#[test]
fn builds_the_schema_from_user_views() {
    let cols = vec![
        row([("TABLE_NAME", json!("EMP")), ("COLUMN_NAME", json!("ID")), ("DATA_TYPE", json!("NUMBER")), ("NULLABLE", json!("N")), ("IS_PK", json!(1))]),
        row([("TABLE_NAME", json!("EMP")), ("COLUMN_NAME", json!("DEPT_ID")), ("DATA_TYPE", Value::Null), ("NULLABLE", json!("Y")), ("IS_PK", json!(0))]),
        row([("TABLE_NAME", json!("DEPT")), ("COLUMN_NAME", json!("ID")), ("DATA_TYPE", json!("NUMBER")), ("NULLABLE", json!("N")), ("IS_PK", json!(1))]),
        row([("TABLE_NAME", Value::Null), ("COLUMN_NAME", json!("X"))]),
    ];
    let fks = vec![
        row([("TABLE_NAME", json!("EMP")), ("CONSTRAINT_NAME", json!("FK_DEPT")), ("COLUMN_NAME", json!("DEPT_ID")), ("REF_TABLE", json!("DEPT")), ("REF_COLUMN", json!("ID")), ("DELETE_RULE", json!("CASCADE"))]),
        row([("TABLE_NAME", json!("NOPE")), ("CONSTRAINT_NAME", json!("FK_X"))]),
    ];
    let schema = build_schema(&cols, &fks);
    let v = serde_json::to_value(&schema).unwrap();
    assert_eq!(
        v,
        json!({
            "tables": [
                {
                    "name": "EMP", "type": "table", "comment": "",
                    "columns": [
                        {"name": "ID", "dataType": "NUMBER", "nullable": false, "primaryKey": true},
                        {"name": "DEPT_ID", "dataType": "unknown", "nullable": true, "primaryKey": false}
                    ],
                    "indexes": [],
                    "foreignKeys": [{
                        "name": "FK_DEPT", "fields": ["DEPT_ID"], "referencedDatabase": "",
                        "referencedTable": "DEPT", "referencedFields": ["ID"], "onDelete": "CASCADE", "onUpdate": "NO ACTION"
                    }]
                },
                {
                    "name": "DEPT", "type": "table", "comment": "",
                    "columns": [{"name": "ID", "dataType": "NUMBER", "nullable": false, "primaryKey": true}],
                    "indexes": [], "foreignKeys": []
                }
            ],
            "functions": []
        })
    );
}

#[test]
fn shapes_function_info_and_stats() {
    assert_eq!(
        function_json(&json!("GET_X"), &json!("FUNCTION"), &Value::Null),
        json!({"name": "GET_X", "kind": "function", "return_type": null, "source": "", "language": "plsql", "params": [], "arguments": ""})
    );
    assert_eq!(
        stats_json(Some(json!("Oracle Database 23ai")), Some(json!(5_242_880))),
        json!({"version": "Oracle Database 23ai", "encoding": null, "timezone": null, "sizePretty": "5.0 MB", "sizeBytes": 5_242_880})
    );
    assert_eq!(
        stats_json(None, Some(Value::Null)),
        json!({"version": null, "encoding": null, "timezone": null, "sizePretty": null, "sizeBytes": null})
    );
}

#[test]
fn dumps_ddl_and_rows() {
    let rows = vec![row([("ID", json!(1)), ("NAME", json!("it's"))]), row([("ID", json!(2)), ("NAME", Value::Null)])];
    let out = dump_text("EMP\nX", &json!("CREATE TABLE \"EMP\" (\"ID\" NUMBER)"), &names(&["ID", "NAME"]), &rows);
    assert_eq!(
        out,
        "-- Table: EMP X\nCREATE TABLE \"EMP\" (\"ID\" NUMBER);\n\
         INSERT INTO \"EMP\nX\" (\"ID\", \"NAME\") VALUES (1, 'it''s');\n\
         INSERT INTO \"EMP\nX\" (\"ID\", \"NAME\") VALUES (2, NULL);\n"
    );
    assert_eq!(dump_text("T", &Value::Null, &[], &[]), "-- Table: T\n;\n");
}
