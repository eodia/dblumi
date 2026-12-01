//! Port of `lib/redis-command.ts`: redis-cli command line → argument list.
//! Nothing is evaluated: the arguments are sent as a raw command, like redis-cli does.
//!
//! Quoting follows redis-cli: "double quotes" understand \n \r \t \b \a \\ \"
//! and \xHH; 'single quotes' only \'. Lines starting with `#` or `//` are
//! comments (a dblumi convenience: one command per line in the editor).

/// JS `/\s/` (and the characters `String#trim` removes).
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// JS `String#trim`.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

pub fn is_redis_comment(line: &str) -> bool {
    let t = js_trim(line);
    t.is_empty() || t.starts_with('#') || t.starts_with("//")
}

fn escape(c: char) -> char {
    match c {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'b' => '\u{08}',
        'a' => '\u{07}',
        other => other,
    }
}

/// `parseRedisCommand`; the error is the `RedisCommandSyntaxError` message.
pub fn parse_redis_command(input: &str) -> Result<Vec<String>, String> {
    let joined = input.split('\n').filter(|l| !is_redis_comment(l)).collect::<Vec<_>>().join(" ");
    let text: Vec<char> = js_trim(&joined).chars().collect();
    if text.is_empty() {
        return Err("Commande Redis attendue — par exemple GET ma_cle".into());
    }
    let mut args = Vec::new();
    let mut i = 0;
    while i < text.len() {
        while i < text.len() && is_js_space(text[i]) {
            i += 1;
        }
        if i >= text.len() {
            break;
        }
        let mut arg = String::new();
        let quote = text[i];
        if quote == '"' || quote == '\'' {
            i += 1;
            let mut closed = false;
            while i < text.len() {
                let c = text[i];
                if c == '\\' && quote == '"' {
                    let next = text.get(i + 1).copied();
                    let hex = |k: usize| text.get(i + k).and_then(|h| h.to_digit(16));
                    if let (Some('x'), Some(hi), Some(lo)) = (next, hex(2), hex(3)) {
                        // String.fromCharCode(0xHH): a code point below U+0100.
                        arg.push(char::from((hi * 16 + lo) as u8));
                        i += 4;
                    } else if let Some(next) = next {
                        arg.push(escape(next));
                        i += 2;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                if c == '\\' && quote == '\'' && text.get(i + 1) == Some(&'\'') {
                    arg.push('\'');
                    i += 2;
                    continue;
                }
                if c == quote {
                    closed = true;
                    i += 1;
                    break;
                }
                arg.push(c);
                i += 1;
            }
            if !closed {
                return Err("Guillemets non fermés".into());
            }
            if i < text.len() && !is_js_space(text[i]) {
                return Err("Un argument entre guillemets doit être suivi d’un espace".into());
            }
        } else {
            while i < text.len() && !is_js_space(text[i]) {
                arg.push(text[i]);
                i += 1;
            }
        }
        args.push(arg);
    }
    Ok(args)
}

/// `quoteRedisArg`: bare when safe, double-quoted and escaped otherwise.
pub fn quote_redis_arg(arg: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_:.-*@/+=".contains(c);
    if !arg.is_empty() && arg.chars().all(safe) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    for ch in arg.chars() {
        let code = ch as u32;
        match ch {
            '"' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ if code < 0x20 || code == 0x7f => out.push_str(&format!("\\x{code:02x}")),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Vec<String> {
        parse_redis_command(s).unwrap()
    }

    #[test]
    fn splits_bare_arguments_on_whitespace() {
        assert_eq!(parse("  HGETALL   user:42 "), ["HGETALL", "user:42"]);
        assert_eq!(parse("SCAN 0 MATCH user:* COUNT 100"), ["SCAN", "0", "MATCH", "user:*", "COUNT", "100"]);
    }

    #[test]
    fn understands_redis_cli_double_quotes_and_their_escapes() {
        assert_eq!(parse(r#"SET "key with space" "a\"b\\c\n""#), ["SET", "key with space", "a\"b\\c\n"]);
        assert_eq!(parse(r#"SET k "\x41\x7a""#), ["SET", "k", "Az"]);
        assert_eq!(parse(r#"SET k """#), ["SET", "k", ""]);
        // \xHH above 0x7F is a code point, like String.fromCharCode.
        assert_eq!(parse(r#"SET k "\xe9\q\x4""#), ["SET", "k", "éqx4"]);
    }

    #[test]
    fn keeps_single_quoted_text_literal_except_for_escaped_quote() {
        assert_eq!(parse(r"SET k 'it\'s \n raw'"), ["SET", "k", "it's \\n raw"]);
    }

    #[test]
    fn skips_comment_and_blank_lines() {
        assert_eq!(parse("# first comment\n// second\n\nGET a"), ["GET", "a"]);
        assert_eq!(parse("SET a\n  1"), ["SET", "a", "1"]);
    }

    #[test]
    fn rejects_unclosed_quotes_glued_quoted_arguments_and_empty_input() {
        assert_eq!(parse_redis_command(r#"SET k "open"#).unwrap_err(), "Guillemets non fermés");
        assert_eq!(
            parse_redis_command(r#"SET k "a"b"#).unwrap_err(),
            "Un argument entre guillemets doit être suivi d’un espace"
        );
        assert_eq!(
            parse_redis_command("# only a comment").unwrap_err(),
            "Commande Redis attendue — par exemple GET ma_cle"
        );
    }

    #[test]
    fn leaves_safe_arguments_bare() {
        assert_eq!(quote_redis_arg("user:42"), "user:42");
        assert_eq!(quote_redis_arg("3.14"), "3.14");
        assert_eq!(quote_redis_arg("\u{1}é"), "\"\\x01é\"");
    }

    #[test]
    fn quotes_and_round_trips_through_the_parser() {
        for value in ["", "a b", "say \"hi\"", "back\\slash", "line\nbreak\ttab", "\u{1}bin", "accentué", "\u{7f}"] {
            let quoted = quote_redis_arg(value);
            assert_eq!(parse(&format!("SET k {quoted}")), ["SET", "k", value], "{value:?}");
        }
    }
}
