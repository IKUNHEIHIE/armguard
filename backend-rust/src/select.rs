//! Rebuild a small SELECT grammar. Never submit the original text to a CLI.
pub fn identifier(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && !s.as_bytes()[0].is_ascii_digit()
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
pub fn compile(text: &str, mysql: bool, postgres: bool) -> Option<(String, String)> {
    if text.len() > 1024 {
        return None;
    }
    let quote = |s: &str| {
        identifier(s).then(|| {
            if mysql {
                format!("`{s}`")
            } else {
                format!("\"{s}\"")
            }
        })
    };
    let sql = text.trim().strip_suffix(';').unwrap_or(text.trim());
    let mut tokens = sql.split_ascii_whitespace();
    if !tokens.next()?.eq_ignore_ascii_case("select") {
        return None;
    }
    let mut fields = String::new();
    for t in tokens.by_ref() {
        if t.eq_ignore_ascii_case("from") {
            break;
        }
        if !fields.is_empty() && !fields.ends_with(',') && !t.starts_with(',') {
            return None;
        }
        fields.push_str(t);
    }
    let columns = if fields == "*" || fields.eq_ignore_ascii_case("count(*)") {
        fields
    } else {
        fields
            .split(',')
            .map(quote)
            .collect::<Option<Vec<_>>>()?
            .join(",")
    };
    let table = tokens.next()?;
    let quoted = quote(table)?;
    let schema = if postgres { "public." } else { "" };
    let mut statement = format!("SELECT {columns} FROM {schema}{quoted}");
    let mut words = tokens.map(str::to_ascii_lowercase).peekable();
    if words.peek().is_some_and(|s| s == "where") {
        words.next();
        let col = quote(&words.next()?)?;
        let op = words.next()?;
        if !matches!(op.as_str(), "=" | "<" | ">" | "<=" | ">=" | "!=") {
            return None;
        }
        let value = words.next()?.parse::<i64>().ok()?;
        statement += &format!(" WHERE {col} {op} {value}");
    }
    if words.peek().is_some_and(|s| s == "order") {
        words.next();
        if words.next()? != "by" {
            return None;
        }
        let col = quote(&words.next()?)?;
        statement += &format!(" ORDER BY {col}");
        if words.peek().is_some_and(|s| s == "asc" || s == "desc") {
            statement += &format!(" {}", words.next()?);
        }
    }
    let limit = if let Some(word) = words.next() {
        if word != "limit" {
            return None;
        }
        words.next()?.parse::<u8>().ok()?
    } else {
        50
    };
    if words.next().is_some() || !(1..=100).contains(&limit) {
        return None;
    }
    Some((table.to_owned(), format!("{statement} LIMIT {limit}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_projection() {
        assert!(compile(
            "SELECT id, amount FROM invoices WHERE id = 3 ORDER BY id DESC LIMIT 10;",
            false,
            true
        )
        .unwrap()
        .1
        .ends_with("desc LIMIT 10"));
        for s in [
            "drop table orders",
            "select * from tbl; select * from tbl",
            "select * from tbl limit 101",
            "select * from db.other",
            "select now() from x",
            "select * from x where id = 1 or true",
            "select * from x join y",
        ] {
            assert!(compile(s, true, false).is_none())
        }
    }
}
