//! Port of `lib/sqlite-path.ts`: which files a SQLite connection may open.

use std::path::{Component, Path, PathBuf, MAIN_SEPARATOR_STR};

use dblumi_driver::{DriverError, DriverResult};

/// Error code of a refused path (`SqlitePathError` in Node); the engine maps it to a 400.
pub const FORBIDDEN_PATH: &str = "FORBIDDEN_PATH";

/// `path.resolve`: absolute, `.`/`..` resolved lexically.
fn resolve(p: &str) -> PathBuf {
    let p = Path::new(p);
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `fs.realpathSync.native`, falling back to the resolved path for files
/// that do not exist yet. Windows verbatim prefixes are removed so the result
/// reads like Node's.
fn real_path(p: &str) -> String {
    let abs = resolve(p);
    let real = std::fs::canonicalize(&abs).unwrap_or(abs);
    let s = real.to_string_lossy().into_owned();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s
    }
}

fn normalize(p: String) -> String {
    if cfg!(windows) {
        p.to_lowercase()
    } else {
        p
    }
}

/// `assertSqlitePathAllowed`: never dblumi's own database (nor its
/// WAL/SHM/journal files) and, when `allowed_dir` is set, only files inside it.
pub fn assert_path_allowed(file_path: &str, database_path: &str, allowed_dir: Option<&str>) -> DriverResult<()> {
    if file_path == ":memory:" {
        return Ok(());
    }
    let target = normalize(real_path(file_path));
    let internal = real_path(database_path);
    let forbidden = [
        internal.clone(),
        format!("{internal}-wal"),
        format!("{internal}-shm"),
        format!("{internal}-journal"),
    ];
    if forbidden.into_iter().map(normalize).any(|f| f == target) {
        return Err(DriverError::new(
            "Ce fichier est la base interne de dblumi : il ne peut pas être ouvert comme connexion.",
        )
        .with_code(FORBIDDEN_PATH));
    }
    if let Some(dir) = allowed_dir.filter(|d| !d.is_empty()) {
        let root = normalize(real_path(dir));
        let prefix = if root.ends_with(MAIN_SEPARATOR_STR) { root } else { format!("{root}{MAIN_SEPARATOR_STR}") };
        if !target.starts_with(&prefix) {
            return Err(DriverError::new(format!("Les fichiers SQLite doivent se trouver dans {dir}.")).with_code(FORBIDDEN_PATH));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_the_internal_database_and_paths_outside_the_allowed_dir() {
        let dir = std::env::current_dir().unwrap().join("target-sqlite-path-test");
        std::fs::create_dir_all(&dir).unwrap();
        let internal = dir.join("dblumi.db");
        std::fs::write(&internal, b"").unwrap();
        let internal_s = internal.to_string_lossy().to_string();

        assert!(assert_path_allowed(":memory:", &internal_s, None).is_ok());
        let err = assert_path_allowed(&internal_s, &internal_s, None).unwrap_err();
        assert_eq!(err.code.as_deref(), Some(FORBIDDEN_PATH));
        assert!(err.message.contains("base interne"));
        let wal = format!("{internal_s}-wal");
        assert!(assert_path_allowed(&wal, &internal_s, None).is_err());
        let dotted = dir.join("sub").join("..").join("dblumi.db");
        assert!(assert_path_allowed(&dotted.to_string_lossy(), &internal_s, None).is_err());
        if cfg!(windows) {
            assert!(assert_path_allowed(&internal_s.to_uppercase(), &internal_s, None).is_err());
        }

        let other = dir.join("data.db").to_string_lossy().to_string();
        assert!(assert_path_allowed(&other, &internal_s, None).is_ok());
        let allowed = dir.to_string_lossy().to_string();
        assert!(assert_path_allowed(&other, "nowhere.db", Some(&allowed)).is_ok());
        let outside = assert_path_allowed("elsewhere.db", "nowhere.db", Some(&allowed)).unwrap_err();
        assert_eq!(outside.message, format!("Les fichiers SQLite doivent se trouver dans {allowed}."));
        std::fs::remove_dir_all(&dir).ok();
    }
}
