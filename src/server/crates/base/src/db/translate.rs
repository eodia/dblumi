//! The catalog queries are written for SQLite; this rewrites one for
//! PostgreSQL:
//! - `?` / `?NNN` → `$n`;
//! - `` `name` `` → `"name"`;
//! - `LIKE` → `ILIKE` (SQLite's `LIKE` ignores case);
//! - `ORDER BY` items get SQLite's null ordering (first ascending, last
//!   descending) unless they say otherwise.
//!
//! Strings, quoted identifiers and comments are left as they are.

#[derive(Debug, PartialEq)]
enum Tok<'a> {
    /// Keyword, identifier or number.
    Word(&'a str),
    /// Whitespace or comment.
    Space(&'a str),
    /// `'…'` or `"…"`, kept verbatim.
    Quoted(&'a str),
    /// `` `…` ``, without the backticks.
    Backtick(&'a str),
    /// `?`, with its explicit number if any.
    Param(Option<&'a str>),
    Punct(&'a str),
}

fn tokenize(sql: &str) -> Vec<Tok<'_>> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let c = b[i];
        if c.is_ascii_whitespace() {
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            out.push(Tok::Space(&sql[start..i]));
        } else if c == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            out.push(Tok::Space(&sql[start..i]));
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = sql[i + 2..].find("*/").map_or(b.len(), |p| i + 2 + p + 2);
            out.push(Tok::Space(&sql[start..i]));
        } else if c == b'\'' || c == b'"' || c == b'`' {
            i += 1;
            loop {
                match b.get(i) {
                    None => break,
                    Some(&q) if q == c => {
                        i += 1;
                        if b.get(i) == Some(&c) {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    Some(_) => i += 1,
                }
            }
            if c == b'`' {
                let end = if i > start + 1 && b[i - 1] == b'`' { i - 1 } else { i };
                out.push(Tok::Backtick(&sql[start + 1..end]));
            } else {
                out.push(Tok::Quoted(&sql[start..i]));
            }
        } else if c == b'?' {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            out.push(Tok::Param((i > start + 1).then(|| &sql[start + 1..i])));
        } else if c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80 {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$' || b[i] >= 0x80) {
                i += 1;
            }
            out.push(Tok::Word(&sql[start..i]));
        } else {
            i += 1;
            out.push(Tok::Punct(&sql[start..i]));
        }
    }
    out
}

/// An `ORDER BY` item being written.
struct OrderItem {
    depth: usize,
    desc: bool,
    nulls: bool,
}

const CLAUSE_ENDS: &[&str] = &["LIMIT", "OFFSET", "UNION", "EXCEPT", "INTERSECT", "FETCH", "FOR", "RETURNING"];

pub fn translate(sql: &str) -> String {
    let toks = tokenize(sql);
    let mut out = String::with_capacity(sql.len() + 16);
    let mut param = 0usize;
    let mut depth = 0usize;
    let mut prev_word: Option<&str> = None;
    let mut order: Option<OrderItem> = None;
    // Whitespace after an `ORDER BY` item, held until we know whether the item ends.
    let mut pending = String::new();

    let close = |out: &mut String, item: &OrderItem| {
        if !item.nulls {
            out.push_str(if item.desc { " NULLS LAST" } else { " NULLS FIRST" });
        }
    };

    for tok in &toks {
        if let Tok::Space(s) = tok {
            if order.is_some() {
                pending.push_str(s);
            } else {
                out.push_str(s);
            }
            continue;
        }

        if let Some(item) = &mut order {
            let ends_item = match tok {
                Tok::Punct(",") => depth == item.depth,
                Tok::Punct(")") => depth == item.depth,
                Tok::Punct(";") => true,
                Tok::Word(w) => depth == item.depth && CLAUSE_ENDS.iter().any(|k| w.eq_ignore_ascii_case(k)),
                _ => false,
            };
            if ends_item {
                close(&mut out, item);
                out.push_str(&pending);
                pending.clear();
                let more = matches!(tok, Tok::Punct(",")) && depth == item.depth;
                if more {
                    *item = OrderItem { depth, desc: false, nulls: false };
                } else {
                    order = None;
                }
            } else {
                out.push_str(&pending);
                pending.clear();
                if depth == item.depth {
                    if let Tok::Word(w) = tok {
                        if w.eq_ignore_ascii_case("DESC") {
                            item.desc = true;
                        } else if w.eq_ignore_ascii_case("ASC") {
                            item.desc = false;
                        } else if w.eq_ignore_ascii_case("NULLS") {
                            item.nulls = true;
                        }
                    }
                }
            }
        }

        match tok {
            Tok::Word(w) => {
                if w.eq_ignore_ascii_case("LIKE") {
                    out.push_str("ILIKE");
                } else {
                    out.push_str(w);
                }
                if w.eq_ignore_ascii_case("BY") && prev_word.is_some_and(|p| p.eq_ignore_ascii_case("ORDER")) {
                    order = Some(OrderItem { depth, desc: false, nulls: false });
                }
                prev_word = Some(w);
                continue;
            }
            Tok::Quoted(q) => out.push_str(q),
            Tok::Backtick(name) => {
                out.push('"');
                out.push_str(name);
                out.push('"');
            }
            Tok::Param(n) => {
                let n = match n {
                    Some(n) => n.trim_start_matches('0').to_string(),
                    None => {
                        param += 1;
                        param.to_string()
                    }
                };
                if prev_word.is_some_and(|p| p.eq_ignore_ascii_case("LIMIT")) {
                    out.push_str(&format!("NULLIF(GREATEST(${n}::bigint, -1), -1)"));
                } else {
                    out.push('$');
                    out.push_str(&n);
                }
            }
            Tok::Punct(p) => {
                match *p {
                    "(" => depth += 1,
                    ")" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                out.push_str(p);
            }
            Tok::Space(_) => unreachable!(),
        }
        prev_word = None;
    }
    if let Some(item) = &order {
        close(&mut out, item);
    }
    out.push_str(&pending);
    out
}

#[cfg(test)]
mod tests {
    use super::translate;

    #[test]
    fn numbers_parameters_outside_strings() {
        assert_eq!(translate("SELECT a FROM t WHERE b = ? AND c = '?' AND d = ?"), "SELECT a FROM t WHERE b = $1 AND c = '?' AND d = $2");
        assert_eq!(translate("SELECT ?2, ?1"), "SELECT $2, $1");
        assert_eq!(translate("SELECT \"a?\" -- ?\n, ? /* ? */"), "SELECT \"a?\" -- ?\n, $1 /* ? */");
    }

    #[test]
    fn quotes_backticks_and_ignores_case_in_like() {
        assert_eq!(translate("SELECT `id` FROM `users` WHERE name like ?"), "SELECT \"id\" FROM \"users\" WHERE name ILIKE $1");
        assert_eq!(translate("SELECT 'it''s like' FROM t"), "SELECT 'it''s like' FROM t");
    }

    #[test]
    fn orders_nulls_like_sqlite() {
        assert_eq!(
            translate("SELECT * FROM q ORDER BY q.sort_order ASC, q.updated_at"),
            "SELECT * FROM q ORDER BY q.sort_order ASC NULLS FIRST, q.updated_at NULLS FIRST"
        );
        assert_eq!(
            translate("SELECT * FROM v ORDER BY v.created_at DESC LIMIT ?"),
            "SELECT * FROM v ORDER BY v.created_at DESC NULLS LAST LIMIT NULLIF(GREATEST($1::bigint, -1), -1)"
        );
        assert_eq!(
            translate("SELECT * FROM t ORDER BY coalesce(a, b) desc nulls first, lower(c)"),
            "SELECT * FROM t ORDER BY coalesce(a, b) desc nulls first, lower(c) NULLS FIRST"
        );
        assert_eq!(
            translate("SELECT * FROM (SELECT a FROM t ORDER BY a DESC) s ORDER BY a\n"),
            "SELECT * FROM (SELECT a FROM t ORDER BY a DESC NULLS LAST) s ORDER BY a NULLS FIRST\n"
        );
        assert_eq!(
            translate("SELECT row_number() OVER (ORDER BY a), b FROM t GROUP BY b"),
            "SELECT row_number() OVER (ORDER BY a NULLS FIRST), b FROM t GROUP BY b"
        );
    }
}
