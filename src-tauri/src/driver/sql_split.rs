use crate::driver::{DbType, DestructiveWarning};
use crate::error::AppError;

/// Dialect-specific lexical options for SQL splitting, read-only guards, and risk analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqlLexOptions {
    pub hash_comments: bool,
    pub backslash_escapes: bool,
    pub nested_block_comments: bool,
    pub bracket_idents: bool,
}

impl SqlLexOptions {
    pub const fn mysql_default() -> Self {
        Self {
            hash_comments: true,
            backslash_escapes: true,
            nested_block_comments: false,
            bracket_idents: false,
        }
    }

    pub const fn for_db_type(db_type: DbType) -> Self {
        match db_type {
            DbType::Mysql | DbType::Mariadb => Self {
                hash_comments: true,
                backslash_escapes: true,
                nested_block_comments: false,
                bracket_idents: false,
            },
            DbType::Postgres => Self {
                hash_comments: false,
                backslash_escapes: false,
                nested_block_comments: true,
                bracket_idents: false,
            },
            DbType::Sqlite => Self {
                hash_comments: false,
                backslash_escapes: false,
                nested_block_comments: false,
                bracket_idents: true,
            },
            DbType::Mssql => Self {
                hash_comments: false,
                backslash_escapes: false,
                nested_block_comments: true,
                bracket_idents: true,
            },
            DbType::Clickhouse => Self {
                hash_comments: false,
                backslash_escapes: true,
                nested_block_comments: true,
                bracket_idents: false,
            },
            DbType::Redis | DbType::Mongo => Self::mysql_default(),
        }
    }
}

/// Matches a PostgreSQL dollar-quote delimiter (`$$` or `$tag$`) starting at `pos`.
/// Returns the delimiter text (e.g. `"$$"` or `"$body$"`) if valid.
fn match_dollar_quote(chars: &[char], pos: usize) -> Option<String> {
    if chars.get(pos).copied() != Some('$') {
        return None;
    }
    let mut j = pos + 1;
    if j < chars.len() && chars[j] == '$' {
        return Some("$$".to_string());
    }
    if j < chars.len() && (chars[j].is_ascii_alphabetic() || chars[j] == '_') {
        j += 1;
        while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
            j += 1;
        }
        if j < chars.len() && chars[j] == '$' {
            return Some(chars[pos..=j].iter().collect());
        }
    }
    None
}

/// Splits a SQL script into individual statements using explicit dialect lexing rules.
pub fn split_sql_statements_with_lex(input: &str, opts: SqlLexOptions) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut has_code = false;

    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    let mut in_single = false;
    let mut single_backslash_escape = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut in_bracket = false;
    let mut in_line_comment = false;
    let mut block_comment_depth: usize = 0;
    let mut dollar_tag: Option<Vec<char>> = None;

    // Compound DDL tracking for MySQL/MariaDB procedures/functions/triggers and SQLite triggers.
    let mut first_word: Option<String> = None;
    let mut saw_non_compound_target = false;
    let mut is_compound_ddl = false;
    let mut compound_depth: usize = 0;

    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();

        if let Some(ref tag) = dollar_tag {
            if i + tag.len() <= chars.len() && &chars[i..i + tag.len()] == tag.as_slice() {
                for &tc in tag {
                    current.push(tc);
                }
                i += tag.len();
                dollar_tag = None;
                continue;
            }
            current.push(ch);
            i += 1;
            continue;
        }

        if in_line_comment {
            current.push(ch);
            if ch == '\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }

        if block_comment_depth > 0 {
            current.push(ch);
            if opts.nested_block_comments && ch == '/' && next == Some('*') {
                current.push('*');
                block_comment_depth += 1;
                i += 2;
            } else if ch == '*' && next == Some('/') {
                current.push('/');
                block_comment_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if in_single {
            current.push(ch);
            if single_backslash_escape && ch == '\\' {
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
                single_backslash_escape = false;
            }
            i += 1;
            continue;
        }

        if in_double {
            current.push(ch);
            // Standard SQL & MySQL double-quoted identifiers/strings use "" escaping.
            // Only honor \" when backslash escapes are explicitly enabled in MySQL mode.
            if opts.backslash_escapes && ch == '\\' {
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

        if in_bracket {
            current.push(ch);
            if ch == ']' {
                if next == Some(']') {
                    current.push(']');
                    i += 2;
                    continue;
                }
                in_bracket = false;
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
        if opts.hash_comments && ch == '#' {
            current.push(ch);
            in_line_comment = true;
            i += 1;
            continue;
        }
        if ch == '/' && next == Some('*') {
            current.push(ch);
            current.push('*');
            block_comment_depth = 1;
            i += 2;
            continue;
        }

        // PostgreSQL escape string literal E'...' / e'...'
        if (ch == 'e' || ch == 'E')
            && next == Some('\'')
            && !chars
                .get(i.wrapping_sub(1))
                .filter(|_| i > 0)
                .is_some_and(|p| p.is_ascii_alphanumeric() || *p == '_' || *p == '$')
        {
            in_single = true;
            single_backslash_escape = true;
            has_code = true;
            current.push(ch);
            current.push('\'');
            i += 2;
            continue;
        }

        // Start of quotes
        if ch == '\'' {
            in_single = true;
            single_backslash_escape = opts.backslash_escapes;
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
        if opts.bracket_idents && ch == '[' {
            in_bracket = true;
            has_code = true;
            current.push(ch);
            i += 1;
            continue;
        }
        if ch == '$' {
            if let Some(tag) = match_dollar_quote(&chars, i) {
                let tag_chars: Vec<char> = tag.chars().collect();
                for &tc in &tag_chars {
                    current.push(tc);
                }
                i += tag_chars.len();
                dollar_tag = Some(tag_chars);
                has_code = true;
                continue;
            }
        }

        if ch == ';' {
            if compound_depth > 0 {
                current.push(ch);
                i += 1;
                continue;
            }
            if has_code {
                let trimmed = current.trim().to_string();
                if !trimmed.is_empty() {
                    statements.push(trimmed);
                }
            }
            current.clear();
            has_code = false;
            first_word = None;
            saw_non_compound_target = false;
            is_compound_ddl = false;
            compound_depth = 0;
            i += 1;
            continue;
        }

        if ch.is_ascii_alphabetic() || ch == '_' {
            let mut word = String::new();
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                current.push(chars[i]);
                word.push(chars[i].to_ascii_uppercase());
                i += 1;
            }
            has_code = true;
            if first_word.is_none() {
                first_word = Some(word);
            } else if first_word.as_deref() == Some("CREATE") {
                if !is_compound_ddl && !saw_non_compound_target {
                    if matches!(word.as_str(), "TABLE" | "VIEW" | "INDEX" | "DATABASE" | "SCHEMA") {
                        saw_non_compound_target = true;
                    } else if matches!(word.as_str(), "PROCEDURE" | "FUNCTION" | "TRIGGER") {
                        is_compound_ddl = true;
                    }
                } else if is_compound_ddl {
                    if word == "BEGIN" || (word == "CASE" && compound_depth > 0) {
                        compound_depth += 1;
                    } else if word == "END" && compound_depth > 0 {
                        let next_kw = peek_next_keyword(&chars, i, opts.hash_comments, opts.nested_block_comments);
                        if !matches!(
                            next_kw.as_deref(),
                            Some("IF") | Some("LOOP") | Some("WHILE") | Some("REPEAT")
                        ) {
                            compound_depth = compound_depth.saturating_sub(1);
                        }
                    }
                }
            }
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

/// Splits a SQL script into individual statements on `;` while ignoring
/// semicolons inside quotes, backtick identifiers, dollar-quoted strings, comments,
/// and `CREATE ... PROCEDURE/FUNCTION/TRIGGER ... BEGIN ... END` compound blocks.
/// Treats `#` as a line comment when `hash_comments` is `true` (MySQL/MariaDB).
pub fn split_sql_statements_with_options(input: &str, hash_comments: bool) -> Vec<String> {
    let opts = SqlLexOptions {
        hash_comments,
        backslash_escapes: hash_comments,
        nested_block_comments: !hash_comments,
        bracket_idents: false,
    };
    split_sql_statements_with_lex(input, opts)
}

/// Peeks the next unquoted ASCII keyword starting at `pos`, skipping whitespace and comments.
fn peek_next_keyword(
    chars: &[char],
    mut pos: usize,
    hash_comments: bool,
    nested_block_comments: bool,
) -> Option<String> {
    while pos < chars.len() {
        let ch = chars[pos];
        let next = chars.get(pos + 1).copied();
        if ch.is_whitespace() {
            pos += 1;
            continue;
        }
        if ch == '-' && next == Some('-') {
            pos += 2;
            while pos < chars.len() && chars[pos] != '\n' {
                pos += 1;
            }
            continue;
        }
        if hash_comments && ch == '#' {
            pos += 1;
            while pos < chars.len() && chars[pos] != '\n' {
                pos += 1;
            }
            continue;
        }
        if ch == '/' && next == Some('*') {
            pos += 2;
            let mut depth: usize = 1;
            while pos < chars.len() && depth > 0 {
                if nested_block_comments
                    && chars[pos] == '/'
                    && chars.get(pos + 1).copied() == Some('*')
                {
                    depth += 1;
                    pos += 2;
                } else if chars[pos] == '*' && chars.get(pos + 1).copied() == Some('/') {
                    depth -= 1;
                    pos += 2;
                } else {
                    pos += 1;
                }
            }
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let mut kw = String::new();
            while pos < chars.len() && (chars[pos].is_ascii_alphanumeric() || chars[pos] == '_') {
                kw.push(chars[pos].to_ascii_uppercase());
                pos += 1;
            }
            return Some(kw);
        }
        return None;
    }
    None
}

/// Splits a SQL script using MySQL-compatible comment rules (`#` as line comment).
pub fn split_sql_statements(input: &str) -> Vec<String> {
    split_sql_statements_with_lex(input, SqlLexOptions::mysql_default())
}

/// Returns the first uppercase SQL keyword after skipping leading comments.
pub fn leading_keyword_upper(sql: &str) -> Option<String> {
    extract_tokens_with_depth_opts(sql, SqlLexOptions::mysql_default())
        .into_iter()
        .next()
        .map(|(t, _)| t)
}

fn has_top_level_into(tokens: &[(String, usize)]) -> bool {
    tokens.iter().any(|(t, d)| *d == 0 && t == "INTO")
}

fn has_mutating_keyword_any_depth(tokens: &[(String, usize)]) -> bool {
    tokens.iter().any(|(tok, _)| {
        matches!(
            tok.as_str(),
            "INSERT"
                | "UPDATE"
                | "DELETE"
                | "REPLACE"
                | "DROP"
                | "ALTER"
                | "CREATE"
                | "TRUNCATE"
                | "CALL"
                | "SET"
                | "GRANT"
                | "REVOKE"
                | "LOCK"
                | "UNLOCK"
                | "RENAME"
                | "LOAD"
                | "DO"
                | "COPY"
                | "MERGE"
                | "EXEC"
                | "EXECUTE"
        )
    })
}

/// Checks whether a single SQL statement begins with a read-only keyword and
/// does not contain mutating keywords inside a CTE, executable comment, `EXPLAIN ANALYZE/ANALYSE`,
/// or `SELECT ... INTO` clause.
pub fn is_read_only_statement_with_opts(sql: &str, opts: SqlLexOptions) -> bool {
    let tokens = extract_tokens_with_depth_opts(sql, opts);
    let Some((first, _)) = tokens.first() else {
        return false;
    };
    match first.as_str() {
        "WITH" => {
            if has_top_level_into(&tokens) || has_mutating_keyword_any_depth(&tokens) {
                return false;
            }
            tokens
                .iter()
                .any(|(tok, depth)| *depth == 0 && matches!(tok.as_str(), "SELECT" | "TABLE" | "VALUES"))
        }
        "SELECT" | "TABLE" => !has_top_level_into(&tokens),
        "EXPLAIN" => {
            let has_analyze = tokens
                .iter()
                .any(|(t, _)| matches!(t.as_str(), "ANALYZE" | "ANALYSE"));
            if has_analyze {
                !has_mutating_keyword_any_depth(&tokens) && !has_top_level_into(&tokens)
            } else {
                true
            }
        }
        "SHOW" | "DESCRIBE" | "DESC" | "VALUES" | "USE" | "HELP" => true,
        _ => false,
    }
}

/// Checks whether a single SQL statement is read-only using default MySQL-compatible lexing.
pub fn is_read_only_statement(sql: &str) -> bool {
    is_read_only_statement_with_opts(sql, SqlLexOptions::mysql_default())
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

/// Safely quotes a PostgreSQL or SQLite identifier with double quotes.
pub fn quote_double_ident(ident: &str) -> Result<String, AppError> {
    if ident.is_empty() {
        return Err(AppError::InvalidInput("Identifier cannot be empty".into()));
    }
    if ident.contains('\0') {
        return Err(AppError::InvalidInput(
            "Identifier cannot contain NUL bytes".into(),
        ));
    }
    let escaped = ident.replace('"', "\"\"");
    Ok(format!("\"{escaped}\""))
}

/// Extracts uppercase SQL keywords paired with their parenthesis nesting depth,
/// stripping regular comments and string/identifier literal contents while still
/// lexing inside MySQL/MariaDB conditional executable comments (`/*!50000 ... */`, `/*M! ... */`).
fn extract_tokens_with_depth_opts(sql: &str, opts: SqlLexOptions) -> Vec<(String, usize)> {
    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0;
    let mut depth: usize = 0;
    let mut in_exec_comment = false;
    let mut tokens = Vec::new();

    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();

        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        // Closing marker of MySQL/MariaDB executable comment
        if in_exec_comment && ch == '*' && next == Some('/') {
            in_exec_comment = false;
            i += 2;
            continue;
        }
        // Comments
        if ch == '-' && next == Some('-') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if opts.hash_comments && ch == '#' && next != Some('>') {
            i += 1;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && next == Some('*') {
            let third = chars.get(i + 2).copied();
            let fourth = chars.get(i + 3).copied();
            if third == Some('!') {
                // MySQL conditional executable comment: skip `/*!` and optional version digits
                i += 3;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                in_exec_comment = true;
                continue;
            }
            if third == Some('M') && fourth == Some('!') {
                // MariaDB conditional executable comment: skip `/*M!` and optional version digits
                i += 4;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                in_exec_comment = true;
                continue;
            }
            i += 2;
            let mut bdepth: usize = 1;
            while i < chars.len() && bdepth > 0 {
                if opts.nested_block_comments
                    && chars[i] == '/'
                    && chars.get(i + 1).copied() == Some('*')
                {
                    bdepth += 1;
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1).copied() == Some('/') {
                    bdepth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // PostgreSQL escape string literal E'...' / e'...'
        if (ch == 'e' || ch == 'E')
            && next == Some('\'')
            && !chars
                .get(i.wrapping_sub(1))
                .filter(|_| i > 0)
                .is_some_and(|p| p.is_ascii_alphanumeric() || *p == '_' || *p == '$')
        {
            i += 2;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 2;
                    continue;
                }
                if chars[i] == '\'' {
                    if chars.get(i + 1).copied() == Some('\'') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        // String literals / double-quoted identifiers (skip content completely)
        if ch == '\'' || ch == '"' {
            let quote = ch;
            let allow_backslash =
                (quote == '\'' && opts.backslash_escapes) || (quote == '"' && opts.backslash_escapes);
            i += 1;
            while i < chars.len() {
                if allow_backslash && chars[i] == '\\' && i + 1 < chars.len() {
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    if chars.get(i + 1).copied() == Some(quote) {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        // Backtick identifier (skip content)
        if ch == '`' {
            i += 1;
            while i < chars.len() {
                if chars[i] == '`' {
                    if chars.get(i + 1).copied() == Some('`') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        // Bracket identifier (SQL Server / SQLite)
        if opts.bracket_idents && ch == '[' {
            i += 1;
            while i < chars.len() {
                if chars[i] == ']' {
                    if chars.get(i + 1).copied() == Some(']') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        // PostgreSQL dollar-quoted string literal (skip content)
        if ch == '$' {
            if let Some(tag) = match_dollar_quote(&chars, i) {
                let tag_chars: Vec<char> = tag.chars().collect();
                i += tag_chars.len();
                while i + tag_chars.len() <= chars.len() {
                    if &chars[i..i + tag_chars.len()] == tag_chars.as_slice() {
                        i += tag_chars.len();
                        break;
                    }
                    i += 1;
                }
                continue;
            }
        }

        if ch == '(' {
            depth += 1;
            i += 1;
            continue;
        }
        if ch == ')' {
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }

        if ch.is_ascii_alphabetic() || ch == '_' {
            let mut word = String::new();
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                word.push(chars[i].to_ascii_uppercase());
                i += 1;
            }
            tokens.push((word, depth));
            continue;
        }

        i += 1;
    }

    tokens
}

/// Detects potentially destructive SQL statements requiring explicit user confirmation.
pub fn analyze_destructive_statements_with_opts(
    statements: &[String],
    opts: SqlLexOptions,
) -> Vec<DestructiveWarning> {
    let mut warnings = Vec::new();
    for (idx, stmt) in statements.iter().enumerate() {
        let tokens = extract_tokens_with_depth_opts(stmt, opts);
        let Some((first, _)) = tokens.first() else {
            continue;
        };

        let has_top_level_where = tokens
            .iter()
            .any(|(t, d)| *d == 0 && t == "WHERE");

        let reason = match first.as_str() {
            "DELETE" if !has_top_level_where => Some("delete_without_where"),
            "UPDATE" if !has_top_level_where => Some("update_without_where"),
            "WITH" => {
                let main_action = tokens.iter().find_map(|(t, d)| {
                    if *d != 0 {
                        return None;
                    }
                    match t.as_str() {
                        "DELETE" => Some("DELETE"),
                        "UPDATE" => Some("UPDATE"),
                        "SELECT" | "TABLE" | "VALUES" | "INSERT" | "REPLACE" => Some("OTHER"),
                        _ => None,
                    }
                });
                match main_action {
                    Some("DELETE") if !has_top_level_where => Some("delete_without_where"),
                    Some("UPDATE") if !has_top_level_where => Some("update_without_where"),
                    _ => {
                        // Also check writable CTEs inside parentheses (PostgreSQL)
                        if tokens.iter().any(|(t, d)| *d > 0 && t == "DELETE") {
                            Some("delete_without_where")
                        } else if tokens.iter().any(|(t, d)| *d > 0 && t == "UPDATE") {
                            Some("update_without_where")
                        } else {
                            None
                        }
                    }
                }
            }
            "DROP"
                if tokens
                    .get(1)
                    .map(|(t, _)| {
                        matches!(
                            t.as_str(),
                            "TABLE"
                                | "DATABASE"
                                | "SCHEMA"
                                | "VIEW"
                                | "TRIGGER"
                                | "PROCEDURE"
                                | "FUNCTION"
                                | "EVENT"
                        )
                    })
                    .unwrap_or(false) =>
            {
                Some("drop_object")
            }
            "TRUNCATE" => Some("truncate_table"),
            "ALTER"
                if tokens.get(1).map(|(t, _)| t.as_str()) == Some("TABLE")
                    && tokens.iter().any(|(t, d)| *d == 0 && t == "DROP") =>
            {
                Some("alter_drop")
            }
            _ => None,
        };

        if let Some(reason) = reason {
            let compact: String = stmt
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(160)
                .collect();
            warnings.push(DestructiveWarning {
                statement_index: idx,
                statement_preview: compact,
                reason: reason.to_string(),
            });
        }
    }
    warnings
}

/// Detects potentially destructive SQL statements using default MySQL-compatible lexing.
pub fn analyze_destructive_statements(statements: &[String]) -> Vec<DestructiveWarning> {
    analyze_destructive_statements_with_opts(statements, SqlLexOptions::mysql_default())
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
        assert!(is_read_only_statement("SELECT 'INTO OUTFILE' AS s"));

        assert!(!is_read_only_statement("SELECT * FROM users INTO OUTFILE '/tmp/a'"));
        assert!(!is_read_only_statement("SELECT 1 INTO DUMPFILE '/tmp/b'"));
        assert!(!is_read_only_statement("WITH c AS (SELECT 1) SELECT * FROM c INTO OUTFILE '/tmp/c'"));
        assert!(!is_read_only_statement("DELETE FROM users"));
        assert!(!is_read_only_statement("UPDATE users SET a = 1"));
        assert!(!is_read_only_statement("INSERT INTO users VALUES (1)"));
        assert!(!is_read_only_statement("DROP TABLE users"));
        assert!(!is_read_only_statement("TRUNCATE TABLE users"));
        assert!(!is_read_only_statement("ALTER TABLE users ADD c INT"));
        assert!(!is_read_only_statement("SET @x = 1"));
        assert!(!is_read_only_statement("CALL do_something()"));
        assert!(!is_read_only_statement("WITH cte AS (SELECT 1) DELETE FROM users"));
        assert!(!is_read_only_statement("WITH cte AS (SELECT 1) UPDATE users SET a = 1"));
        assert!(!is_read_only_statement("/*!50000 DELETE FROM users */"));
    }

    #[test]
    fn quotes_mysql_identifiers_safely() {
        assert_eq!(quote_mysql_ident("users").unwrap(), "`users`");
        assert_eq!(quote_mysql_ident("my`table").unwrap(), "`my``table`");
        assert!(quote_mysql_ident("").is_err());
        assert!(quote_mysql_ident("bad\0name").is_err());
    }

    #[test]
    fn quotes_double_identifiers_safely() {
        assert_eq!(quote_double_ident("users").unwrap(), "\"users\"");
        assert_eq!(quote_double_ident("my\"table").unwrap(), "\"my\"\"table\"");
        assert!(quote_double_ident("").is_err());
        assert!(quote_double_ident("bad\0name").is_err());
    }

    #[test]
    fn splits_postgres_dollar_quoted_statements() {
        let sql = r#"
            CREATE FUNCTION add_one(x int) RETURNS int LANGUAGE plpgsql AS $$
            BEGIN
                RETURN x + 1;
            END;
            $$;
            DO $body$
            BEGIN
                PERFORM 1;
                PERFORM 2;
            END;
            $body$;
            SELECT '$not_a_tag;ok';
        "#;
        let stmts = split_sql_statements(sql);
        assert_eq!(stmts.len(), 3);
        assert!(stmts[0].contains("RETURN x + 1;"));
        assert!(stmts[1].contains("PERFORM 2;"));
        assert!(stmts[2].contains("'$not_a_tag;ok'"));
    }

    #[test]
    fn preserves_postgres_jsonb_hash_operators_when_hash_comments_disabled() {
        let sql = "SELECT data #>> '{a,b}' FROM tbl; SELECT 2;";
        let stmts = split_sql_statements_with_options(sql, false);
        assert_eq!(stmts.len(), 2);
        assert_eq!(stmts[0], "SELECT data #>> '{a,b}' FROM tbl");
        assert_eq!(stmts[1], "SELECT 2");
        assert!(!is_read_only_statement("WITH c AS (SELECT data #>> '{a}' FROM t) DELETE FROM t"));
    }

    #[test]
    fn blocks_explain_analyze_mutations_in_read_only() {
        assert!(is_read_only_statement("EXPLAIN SELECT * FROM users"));
        assert!(is_read_only_statement("EXPLAIN (ANALYZE, FORMAT JSON) SELECT * FROM users"));
        assert!(!is_read_only_statement("EXPLAIN ANALYZE DELETE FROM users WHERE id = 1"));
        assert!(!is_read_only_statement("EXPLAIN (ANALYZE) UPDATE users SET name = 'a'"));
        assert!(!is_read_only_statement("EXPLAIN ANALYZE INSERT INTO users VALUES (1)"));
    }

    #[test]
    fn analyzes_destructive_statements_accurately() {
        let safe = vec![
            "SELECT * FROM users".into(),
            "DELETE FROM users WHERE id = 1".into(),
            "UPDATE users SET name = 'bob' WHERE id = 2".into(),
            "WITH cte AS (SELECT 1) DELETE FROM users WHERE id IN (SELECT 1 FROM cte)".into(),
        ];
        assert!(analyze_destructive_statements(&safe).is_empty());

        let risky = vec![
            "DELETE FROM users".into(),
            "UPDATE users SET note = 'WHERE 1=1'".into(),
            "UPDATE users SET a = (SELECT b FROM t WHERE id = 1)".into(),
            "WITH cte AS (SELECT 1) DELETE FROM users".into(),
            "DROP TABLE users".into(),
            "/*!50000 DROP TABLE users */".into(),
            "DROP PROCEDURE p1".into(),
            "TRUNCATE TABLE logs".into(),
            "ALTER TABLE users DROP COLUMN old_col".into(),
        ];
        let warnings = analyze_destructive_statements(&risky);
        let reasons: Vec<&str> = warnings.iter().map(|w| w.reason.as_str()).collect();
        assert_eq!(
            reasons,
            vec![
                "delete_without_where",
                "update_without_where",
                "update_without_where",
                "delete_without_where",
                "drop_object",
                "drop_object",
                "drop_object",
                "truncate_table",
                "alter_drop"
            ]
        );
    }

    #[test]
    fn keeps_compound_procedure_and_trigger_bodies_intact() {
        let mysql_script = r#"
DROP PROCEDURE IF EXISTS `demo`;
CREATE PROCEDURE `demo`(IN x INT)
BEGIN
  IF x > 0 THEN
    SELECT 1;
  END IF;
  SELECT 2;
END;
SELECT 3;
"#;
        let stmts = split_sql_statements_with_options(mysql_script, true);
        assert_eq!(stmts.len(), 3);
        assert!(stmts[0].starts_with("DROP PROCEDURE IF EXISTS"));
        assert!(stmts[1].contains("SELECT 1;") && stmts[1].contains("SELECT 2;"));
        assert_eq!(stmts[2], "SELECT 3");

        let sqlite_trigger = r#"
DROP TRIGGER IF EXISTS "tr_log";
CREATE TRIGGER "tr_log" AFTER INSERT ON "users"
BEGIN
  UPDATE "users" SET "flag" = CASE WHEN NEW."id" > 0 THEN 1 ELSE 0 END WHERE "id" = NEW."id";
  INSERT INTO "audit"("msg") VALUES ('ok');
END;
"#;
        let stmts2 = split_sql_statements_with_options(sqlite_trigger, false);
        assert_eq!(stmts2.len(), 2);
        assert!(stmts2[1].contains("UPDATE \"users\"") && stmts2[1].contains("INSERT INTO \"audit\""));

        // Plain transaction BEGIN; must still split normally
        let tx_script = "BEGIN; SELECT 1; COMMIT;";
        assert_eq!(split_sql_statements_with_options(tx_script, false).len(), 3);
    }

    #[test]
    fn dialect_aware_lexing_blocks_bypasses_and_preserves_backslashes() {
        let pg = SqlLexOptions::for_db_type(DbType::Postgres);
        let stmts = split_sql_statements_with_lex("SELECT 'C:\\'; SELECT 2;", pg);
        assert_eq!(stmts.len(), 2);
        assert_eq!(stmts[0], "SELECT 'C:\\'");
        assert_eq!(stmts[1], "SELECT 2");

        // PG nested block comments (preserved intact, never split on inner semicolon)
        let nested = split_sql_statements_with_lex("/* outer /* inner */ still comment ; */ SELECT 1;", pg);
        assert_eq!(nested, vec!["/* outer /* inner */ still comment ; */ SELECT 1"]);

        // Writable CTEs must be rejected in read-only mode
        assert!(!is_read_only_statement_with_opts(
            "WITH d AS (DELETE FROM users RETURNING *) SELECT * FROM d",
            pg
        ));
        assert!(!is_read_only_statement_with_opts(
            "WITH u AS (UPDATE users SET a = 1 RETURNING *) SELECT * FROM u",
            pg
        ));
        // EXPLAIN ANALYSE (British spelling)
        assert!(!is_read_only_statement_with_opts(
            "EXPLAIN ANALYSE DELETE FROM users",
            pg
        ));
        // SELECT ... INTO new_table
        assert!(!is_read_only_statement_with_opts(
            "SELECT * INTO leaked FROM users",
            pg
        ));
        // MariaDB executable comment
        assert!(!is_read_only_statement_with_opts(
            "/*M!100000 DROP TABLE users */",
            SqlLexOptions::for_db_type(DbType::Mariadb)
        ));
        // PG # operator inside read-only WITH
        assert!(is_read_only_statement_with_opts(
            "WITH c AS (SELECT data #>> '{a}' AS x FROM t) SELECT x FROM c",
            pg
        ));
        // Destructive check catches writable CTEs
        let cte_warn = analyze_destructive_statements_with_opts(
            &["WITH d AS (DELETE FROM users RETURNING *) SELECT * FROM d".into()],
            pg,
        );
        assert_eq!(cte_warn.len(), 1);
        assert_eq!(cte_warn[0].reason, "delete_without_where");
    }
}
