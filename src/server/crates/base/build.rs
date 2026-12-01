//! Embeds the migrations of `src/server/migrations` (drizzle's layout: one
//! `.sql` per entry of `meta/_journal.json`, statements separated by
//! `--> statement-breakpoint`), and those of `migrations/postgres` (one
//! `.sql` per migration, run in name order).

use std::{env, fs, path::PathBuf};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let dir = manifest.join("../../migrations").canonicalize().expect("src/server/migrations");
    let journal_path = dir.join("meta/_journal.json");
    println!("cargo:rerun-if-changed={}", journal_path.display());

    let journal: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&journal_path).unwrap()).unwrap();
    let mut out = String::from("pub static MIGRATIONS: &[Migration] = &[\n");
    for entry in journal["entries"].as_array().unwrap() {
        let tag = entry["tag"].as_str().unwrap();
        let when = entry["when"].as_i64().unwrap();
        let file = dir.join(format!("{tag}.sql"));
        println!("cargo:rerun-if-changed={}", file.display());
        out.push_str(&format!(
            "    Migration {{ tag: {tag:?}, when: {when}, sql: include_str!({:?}) }},\n",
            file.display().to_string()
        ));
    }
    out.push_str("];\n");

    let pg_dir = dir.join("postgres");
    println!("cargo:rerun-if-changed={}", pg_dir.display());
    let mut files: Vec<PathBuf> = fs::read_dir(&pg_dir)
        .expect("src/server/migrations/postgres")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "sql"))
        .collect();
    files.sort();
    out.push_str("pub static PG_MIGRATIONS: &[Migration] = &[\n");
    for file in files {
        println!("cargo:rerun-if-changed={}", file.display());
        let tag = file.file_stem().unwrap().to_str().unwrap();
        out.push_str(&format!(
            "    Migration {{ tag: {tag:?}, when: 0, sql: include_str!({:?}) }},\n",
            file.display().to_string()
        ));
    }
    out.push_str("];\n");
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("migrations.rs"), out).unwrap();
}
