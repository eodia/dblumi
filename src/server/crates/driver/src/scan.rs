//! Lexical helpers for the guardrail and the pagination rewrite (port of
//! `lib/sql-scan.ts`). They never parse SQL; they only blank out what regexes
//! must ignore: comments and the content of literals / quoted identifiers.
//!
//! Unlike the Node version, which works on UTF-16 units, this one works on
//! bytes and blanks every byte of a blanked character: the masked text has the
//! same BYTE length as the input, so byte offsets found in the masked text are
//! valid offsets (and char boundaries) in the original.

use std::sync::LazyLock;

use regex::Regex;

use crate::types::DbDriver;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanOptions {
    /// MySQL / Snowflake: `\'` escapes a quote inside a string literal.
    pub backslash_escapes: bool,
    /// PostgreSQL / Snowflake: `$tag$ … $tag$` literals.
    pub dollar_quotes: bool,
    /// MySQL: `# …` line comments.
    pub hash_comments: bool,
    /// PostgreSQL: `E'…'` literals, where `\'` escapes a quote.
    pub e_strings: bool,
    /// Oracle: `q'[…]'` alternative-quoting literals.
    pub q_quotes: bool,
    /// SQL Server: `[bracketed identifiers]`, where `]]` escapes `]`.
    pub bracket_identifiers: bool,
    /// Snowflake: `// …` line comments.
    pub slash_comments: bool,
}

/// `scanOptionsFor(driver)`; `None` is the Node empty-string driver (no dialect).
pub fn scan_options_for(driver: Option<DbDriver>) -> ScanOptions {
    let is = |d: DbDriver| driver == Some(d);
    ScanOptions {
        backslash_escapes: is(DbDriver::Mysql) || is(DbDriver::Snowflake),
        dollar_quotes: is(DbDriver::Postgresql) || is(DbDriver::Snowflake),
        hash_comments: is(DbDriver::Mysql),
        e_strings: is(DbDriver::Postgresql),
        q_quotes: is(DbDriver::Oracle),
        bracket_identifiers: is(DbDriver::Mssql),
        slash_comments: is(DbDriver::Snowflake),
    }
}

fn find_from(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > hay.len() || needle.is_empty() {
        return None;
    }
    hay[from..].windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

static DOLLAR_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\$([A-Za-z_][A-Za-z0-9_]*)?\$").unwrap());

/// Same-length copy of `sql` where comments and the CONTENT of string literals /
/// quoted identifiers are replaced by spaces (quotes are kept, newlines too).
pub fn mask_sql(sql: &str, opts: ScanOptions) -> String {
    let s = sql.as_bytes();
    let n = s.len();
    let mut out = s.to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for b in out.iter_mut().take(to.min(n)).skip(from) {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    };
    let is_ident = |b: Option<&u8>| b.is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'$');
    let at = |k: usize| s.get(k).copied();
    let mut i = 0;
    while i < n {
        let c = s[i];
        let next = at(i + 1);
        let prev = if i == 0 { None } else { s.get(i - 1) };
        if (c == b'-' && next == Some(b'-'))
            || (c == b'#' && opts.hash_comments)
            || (c == b'/' && next == Some(b'/') && opts.slash_comments)
        {
            let stop = find_from(s, b"\n", i).unwrap_or(n);
            blank(&mut out, i, stop);
            i = stop;
        } else if (c == b'q' || c == b'Q') && next == Some(b'\'') && opts.q_quotes && !is_ident(prev) && i + 2 < n {
            // q'[ … ]' — the quote character is free inside; only `]'` ends it.
            let open = sql[i + 2..].chars().next().unwrap_or(' ');
            let closer = match open {
                '[' => ']',
                '{' => '}',
                '(' => ')',
                '<' => '>',
                other => other,
            };
            let terminator = format!("{closer}'");
            let from = i + 2 + open.len_utf8();
            match find_from(s, terminator.as_bytes(), from) {
                Some(end) => {
                    blank(&mut out, i + 2, end + closer.len_utf8());
                    i = end + terminator.len();
                }
                None => {
                    blank(&mut out, i + 2, n);
                    i = n;
                }
            }
        } else if c == b'[' && opts.bracket_identifiers {
            let mut j = i + 1;
            while j < n {
                if s[j] == b']' {
                    if at(j + 1) == Some(b']') {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            blank(&mut out, i + 1, j.min(n));
            i = j + 1;
        } else if (c == b'E' || c == b'e') && next == Some(b'\'') && opts.e_strings && !is_ident(prev) {
            let mut j = i + 2;
            while j < n {
                if s[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if s[j] == b'\'' {
                    if at(j + 1) == Some(b'\'') {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            blank(&mut out, i + 2, j.min(n));
            i = j + 1;
        } else if c == b'/' && next == Some(b'*') {
            let stop = find_from(s, b"*/", i + 2).map(|e| e + 2).unwrap_or(n);
            blank(&mut out, i, stop);
            i = stop;
        } else if c == b'\'' || c == b'"' || c == b'`' {
            let mut j = i + 1;
            while j < n {
                let d = s[j];
                if d == b'\\' && opts.backslash_escapes && c != b'`' {
                    j += 2;
                    continue;
                }
                if d == c {
                    if at(j + 1) == Some(c) {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            blank(&mut out, i + 1, j.min(n));
            i = j + 1;
        } else if c == b'$' && opts.dollar_quotes {
            let Some(m) = DOLLAR_TAG.find(&sql[i..]) else {
                i += 1;
                continue;
            };
            let tag = m.as_str().as_bytes();
            match find_from(s, tag, i + tag.len()) {
                Some(end) => {
                    blank(&mut out, i + tag.len(), end);
                    i = end + tag.len();
                }
                None => {
                    blank(&mut out, i + tag.len(), n);
                    i = n;
                }
            }
        } else {
            i += 1;
        }
    }
    // Blanked ranges always cover whole characters: the result is valid UTF-8.
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Masked text with everything nested inside parentheses blanked (parentheses kept).
pub fn top_level(masked: &str) -> String {
    let mut depth = 0usize;
    let mut out = Vec::with_capacity(masked.len());
    for &c in masked.as_bytes() {
        match c {
            b'(' => {
                depth += 1;
                out.push(if depth == 1 { b'(' } else { b' ' });
            }
            b')' => {
                out.push(if depth == 1 { b')' } else { b' ' });
                depth = depth.saturating_sub(1);
            }
            _ => out.push(if depth > 0 && c != b'\n' { b' ' } else { c }),
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// One statement of a script: its text and its masked text, both trimmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannedStatement {
    pub text: String,
    pub masked: String,
}

/// Splits on `;` outside literals and comments. Pieces made only of whitespace
/// and comments are dropped (`SELECT 1; -- done` is one statement).
pub fn split_statements(sql: &str, opts: ScanOptions) -> Vec<ScannedStatement> {
    let masked = mask_sql(sql, opts);
    let mut out = Vec::new();
    let mut start = 0;
    let mut push = |start: usize, end: usize| {
        let m = masked[start..end].trim();
        if !m.is_empty() {
            out.push(ScannedStatement { text: sql[start..end].trim().to_string(), masked: m.to_string() });
        }
    };
    for (i, b) in masked.bytes().enumerate() {
        if b == b';' {
            push(start, i);
            start = i + 1;
        }
    }
    push(start, masked.len());
    out
}

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z_][A-Za-z0-9_]*").unwrap());

const MAIN_KEYWORDS: [&str; 9] = ["SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "VALUES", "TABLE", "UPSERT", "REPLACE"];

/// Leading keyword of a (masked) statement, looking through a `WITH …` clause:
/// `WITH a AS (…) INSERT INTO …` is an INSERT, not a query.
pub fn main_keyword(masked: &str) -> Option<String> {
    let top = top_level(masked);
    let mut words = WORD.find_iter(&top).map(|m| m.as_str().to_ascii_uppercase());
    let first = words.next()?;
    if first != "WITH" {
        return Some(first);
    }
    words.find(|w| MAIN_KEYWORDS.contains(&w.as_str()))
}

/// Index where the trailing `;` and whitespace of a masked statement start.
pub fn effective_end(masked: &str) -> usize {
    masked.trim_end_matches(|c: char| c.is_whitespace() || c == ';').len()
}

static NOISE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:\s|;|--[^\n]*(?:\n|$)|#[^\n]*(?:\n|$)|/\*[\s\S]*?\*/)*$").unwrap());

/// Where `sql` can be cut to drop its trailing `;` and comments — but only if
/// what is cut really is whitespace, `;` and COMPLETE comments; otherwise only
/// the trailing `;`/whitespace of the raw text is cut.
pub fn safe_end(sql: &str, masked: &str) -> usize {
    let end = effective_end(masked);
    let tail = sql.get(end..).unwrap_or("");
    if NOISE.is_match(tail) {
        end
    } else {
        sql.trim_end_matches(|c: char| c.is_whitespace() || c == ';').len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pg() -> ScanOptions {
        scan_options_for(Some(DbDriver::Postgresql))
    }

    #[test]
    fn masks_literals_and_comments_keeping_offsets() {
        let sql = "SELECT 'a;b', \"c\" -- x;\nFROM t /* y */";
        let m = mask_sql(sql, pg());
        assert_eq!(m.len(), sql.len());
        assert_eq!(m, "SELECT '   ', \" \"      \nFROM t        ");
        let accents = "SELECT 'é;è' ; SELECT 2";
        assert_eq!(split_statements(accents, pg()).len(), 2);
        assert_eq!(split_statements(accents, pg())[0].text, "SELECT 'é;è'");
    }

    #[test]
    fn splits_and_finds_keywords() {
        let st = split_statements("SELECT 1; -- done", pg());
        assert_eq!(st.len(), 1);
        assert_eq!(main_keyword("WITH a AS (SELECT 1) DELETE FROM t").as_deref(), Some("DELETE"));
        assert_eq!(main_keyword("  select 1").as_deref(), Some("SELECT"));
        assert_eq!(main_keyword(""), None);
        let q = mask_sql("SELECT q'[it's]' FROM dual", scan_options_for(Some(DbDriver::Oracle)));
        assert_eq!(q, "SELECT q'      ' FROM dual");
        let d = mask_sql("SELECT $x$DROP$x$, 1", pg());
        assert_eq!(d, "SELECT $x$    $x$, 1");
    }

    #[test]
    fn safe_end_keeps_unknown_tails() {
        let sql = "SELECT 1; -- c";
        assert_eq!(&sql[..safe_end(sql, &mask_sql(sql, pg()))], "SELECT 1");
        let sql = "UPDATE t SET a = 'x WHERE id = 5;";
        assert_eq!(&sql[..safe_end(sql, &mask_sql(sql, pg()))], "UPDATE t SET a = 'x WHERE id = 5");
    }
}
