use crate::error::AppError;

/// Splits a SQL script into individual statements on `;` while ignoring
/// semicolons inside quotes, backtick identifiers, and comments.
pub fn split_sql_statements(input: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut has_code = false;

    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;

    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();

        if in_line_comment {
            current.push(ch);
            if ch == '\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }

        if in_block_comment {
            current.push(ch);
            if ch == '*' && next == Some('/') {
                current.push('/');
                in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if in_single {
            current.push(ch);
            if ch == '\\' {
                if let Some(escaped) = next {
                    current.push(escaped);
                    i += 2;
                    continue;
                }
            }
            if ch == '\'' {
                if next == Some('\'') {
                    current.push('\'');
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }

        if in_double {
            current.push(ch);
            if ch == '\\' {
                if let Some(escaped) = next {
                    current.push(escaped);
                    i += 2;
                    continue;
                }
            }
            if ch == '"' {
                if next == Some('"') {
                    current.push('"');
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }

        if in_backtick {
            current.push(ch);
            if ch == '`' {
                if next == Some('`') {
                    current.push('`');
                    i += 2;
                    continue;
                }
                in_backtick = false;
            }
            i += 1;
            continue;
        }

        // Start of comments
        if ch == '-' && next == Some('-') {
            current.push(ch);
            current.push('-');
            in_line_comment = true;
            i += 2;
            continue;
        }
        if ch == '#' {
            current.push(ch);
            in_line_comment = true;
            i += 1;
            continue;
        }
        if ch == '/' && next == Some('*') {
            current.push(ch);
            current.push('*');
            in_block_comment = true;
            i += 2;
            continue;
        }

        // Start of quotes
        if ch == '\'' {
            in_single = true;
            has_code = true;
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '"' {
            in_double = true;
            has_code = true;
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '`' {
            in_backtick = true;
            has_code = true;
            current.push(ch);
            i += 1;
            continue;
        }

        if ch == ';' {
            if has_code {
                let trimmed = current.trim().to_string();
                if !trimmed.is_empty() {
                    statements.push(trimmed);
                }
            }
            current.clear();
            has_code = false;
            i += 1;
            continue;
        }

        if !ch.is_whitespace() {
            has_code = true;
        }
        current.push(ch);
        i += 1;
    }

    if has_code {
        let trimmed = current.trim().to_string();
        if !trimmed.is_empty() {
            statements.push(trimmed);
        }
    }

    statements
}

/// Checks whether a single SQL statement begins with a read-only keyword.
/// Used as a defense-in-depth guard when a connection is flagged `read_only`.
pub fn is_read_only_statement(sql: &str) -> bool {
    let keyword = leading_keyword(sql);
    matches!(
        keyword.as_deref(),
        Some(
            "SELECT"
                | "SHOW"
                | "DESCRIBE"
                | "DESC"
                | "EXPLAIN"
                | "WITH"
                | "VALUES"
                | "TABLE"
                | "USE"
                | "HELP"
        )
    )
}

fn leading_keyword(sql: &str) -> Option<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();

        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '-' && next == Some('-') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '#' {
            i += 1;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && next == Some('*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        break;
    }

    if i >= chars.len() {
        return None;
    }

    let mut word = String::new();
    while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
        word.push(chars[i].to_ascii_uppercase());
        i += 1;
    }
    if word.is_empty() {
        None
    } else {
        Some(word)
    }
}

/// Safely quotes a MySQL/MariaDB identifier with backticks.
pub fn quote_mysql_ident(ident: &str) -> Result<String, AppError> {
    if ident.is_empty() {
        return Err(AppError::InvalidInput("Identifier cannot be empty".into()));
    }
    if ident.contains('\0') {
        return Err(AppError::InvalidInput(
            "Identifier cannot contain NUL bytes".into(),
        ));
    }
    let escaped = ident.replace('`', "``");
    Ok(format!("`{escaped}`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_multiple_statements_with_quotes_and_comments() {
        let sql = r#"
            -- leading comment;
            SELECT 'a;b' AS s, "c;d" AS d, `col;name` FROM users;
            /* block ; comment */
            # hash ; comment
            SELECT 'it\'s;ok', 'double'';semi';
            -- trailing comment only
        "#;
        let stmts = split_sql_statements(sql);
        assert_eq!(stmts.len(), 2);
        assert!(stmts[0].contains("SELECT 'a;b'"));
        assert!(stmts[1].contains("SELECT 'it\\'s;ok'"));
    }

    #[test]
    fn handles_single_statement_without_semicolon() {
        assert_eq!(split_sql_statements("  SELECT 1  "), vec!["SELECT 1"]);
        assert!(split_sql_statements("   ; -- comment\n  ").is_empty());
    }

    #[test]
    fn read_only_guard_allows_reads_and_blocks_writes() {
        assert!(is_read_only_statement("SELECT * FROM users"));
        assert!(is_read_only_statement("  /* note */ show tables"));
        assert!(is_read_only_statement("-- comment\nEXPLAIN SELECT 1"));
        assert!(is_read_only_statement("WITH cte AS (SELECT 1) SELECT * FROM cte"));

        assert!(!is_read_only_statement("DELETE FROM users"));
        assert!(!is_read_only_statement("UPDATE users SET a = 1"));
        assert!(!is_read_only_statement("INSERT INTO users VALUES (1)"));
        assert!(!is_read_only_statement("DROP TABLE users"));
        assert!(!is_read_only_statement("TRUNCATE TABLE users"));
        assert!(!is_read_only_statement("ALTER TABLE users ADD c INT"));
        assert!(!is_read_only_statement("SET @x = 1"));
        assert!(!is_read_only_statement("CALL do_something()"));
    }

    #[test]
    fn quotes_mysql_identifiers_safely() {
        assert_eq!(quote_mysql_ident("users").unwrap(), "`users`");
        assert_eq!(quote_mysql_ident("my`table").unwrap(), "`my``table`");
        assert!(quote_mysql_ident("").is_err());
        assert!(quote_mysql_ident("bad\0name").is_err());
    }
}
