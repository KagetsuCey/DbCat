export type SqlDialect = "mysql" | "mariadb" | "postgres" | "sqlite" | "mssql";
export type SqlParamSyntax = "colon" | "brace";
export type SqlParamType = "string" | "number" | "boolean" | "null";

export interface SqlParamMatch {
  key: string;
  name: string;
  syntax: SqlParamSyntax;
  start: number;
  end: number;
}

export interface SqlParamDescriptor {
  key: string;
  name: string;
  syntax: SqlParamSyntax;
  count: number;
}

export interface SqlParamValue {
  value: string;
  type: SqlParamType;
  isNull: boolean;
}

const NUMBER_PATTERN = /^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/;

function isIdentStart(ch: string | undefined): boolean {
  return ch !== undefined && /[A-Za-z_]/.test(ch);
}

function isIdentPart(ch: string | undefined): boolean {
  return ch !== undefined && /[A-Za-z0-9_]/.test(ch);
}

function matchDollarQuote(sql: string, pos: number): string | null {
  if (sql[pos] !== "$") return null;
  let j = pos + 1;
  if (sql[j] === "$") return "$$";
  if (isIdentStart(sql[j])) {
    j += 1;
    while (j < sql.length && isIdentPart(sql[j])) {
      j += 1;
    }
    if (sql[j] === "$") {
      return sql.slice(pos, j + 1);
    }
  }
  return null;
}

/**
 * Lexically scans SQL for `:param` and `${var}` placeholders strictly outside
 * strings, quoted identifiers, comments, PostgreSQL `::type` casts, and
 * dollar-quoted blocks (`$$...$$` / `$tag$...$tag$`).
 */
export function scanSqlParamMatches(sql: string, dialect: SqlDialect): SqlParamMatch[] {
  const hashComments = dialect === "mysql" || dialect === "mariadb";
  const backslashInStrings = dialect === "mysql" || dialect === "mariadb";
  const matches: SqlParamMatch[] = [];
  let i = 0;

  while (i < sql.length) {
    const ch = sql[i];
    const next = sql[i + 1];

    // Line comments
    if (ch === "-" && next === "-") {
      i += 2;
      while (i < sql.length && sql[i] !== "\n") i += 1;
      continue;
    }
    if (hashComments && ch === "#") {
      i += 1;
      while (i < sql.length && sql[i] !== "\n") i += 1;
      continue;
    }
    // Block comments
    if (ch === "/" && next === "*") {
      i += 2;
      while (i + 1 < sql.length && !(sql[i] === "*" && sql[i + 1] === "/")) {
        i += 1;
      }
      i = i + 1 < sql.length ? i + 2 : sql.length;
      continue;
    }
    // PostgreSQL E'...' escape string literal
    if (
      dialect === "postgres" &&
      (ch === "e" || ch === "E") &&
      next === "'" &&
      !isIdentPart(sql[i - 1]) &&
      sql[i - 1] !== "$"
    ) {
      i += 2;
      while (i < sql.length) {
        if (sql[i] === "\\" && i + 1 < sql.length) {
          i += 2;
          continue;
        }
        if (sql[i] === "'") {
          if (sql[i + 1] === "'") {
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
    // Single-quoted string literal
    if (ch === "'") {
      i += 1;
      while (i < sql.length) {
        if (backslashInStrings && sql[i] === "\\" && i + 1 < sql.length) {
          i += 2;
          continue;
        }
        if (sql[i] === "'") {
          if (sql[i + 1] === "'") {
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
    // Double-quoted identifier / string literal
    if (ch === '"') {
      i += 1;
      while (i < sql.length) {
        if (backslashInStrings && sql[i] === "\\" && i + 1 < sql.length) {
          i += 2;
          continue;
        }
        if (sql[i] === '"') {
          if (sql[i + 1] === '"') {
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
    // Backtick-quoted identifier
    if (ch === "`") {
      i += 1;
      while (i < sql.length) {
        if (sql[i] === "`") {
          if (sql[i + 1] === "`") {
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
    // SQLite bracket-quoted identifier `[...]` (do not skip in PG/MySQL so `arr[:idx]` still matches)
    if ((dialect === "sqlite" || dialect === "mssql") && ch === "[") {
      const closeBracket = sql.indexOf("]", i + 1);
      i = closeBracket === -1 ? sql.length : closeBracket + 1;
      continue;
    }
    // Dollar-quoted literal ($$...$$ or $tag$...$tag$)
    if (ch === "$") {
      if (next === "{") {
        let j = i + 2;
        if (isIdentStart(sql[j])) {
          j += 1;
          while (j < sql.length && isIdentPart(sql[j])) {
            j += 1;
          }
          if (sql[j] === "}") {
            const name = sql.slice(i + 2, j);
            matches.push({
              key: sql.slice(i, j + 1),
              name,
              syntax: "brace",
              start: i,
              end: j + 1,
            });
            i = j + 1;
            continue;
          }
        }
      } else {
        const tag = matchDollarQuote(sql, i);
        if (tag) {
          const closeIdx = sql.indexOf(tag, i + tag.length);
          i = closeIdx === -1 ? sql.length : closeIdx + tag.length;
          continue;
        }
      }
    }
    // Colon parameter `:param`, skipping PostgreSQL `::type` casts and `:=` assignments
    if (ch === ":") {
      if (next === ":") {
        while (i < sql.length && sql[i] === ":") i += 1;
        continue;
      }
      if (isIdentStart(next)) {
        let j = i + 2;
        while (j < sql.length && isIdentPart(sql[j])) {
          j += 1;
        }
        const name = sql.slice(i + 1, j);
        matches.push({
          key: sql.slice(i, j),
          name,
          syntax: "colon",
          start: i,
          end: j,
        });
        i = j;
        continue;
      }
    }

    i += 1;
  }

  return matches;
}

export function scanSqlParams(sql: string, dialect: SqlDialect): SqlParamDescriptor[] {
  const matches = scanSqlParamMatches(sql, dialect);
  const seen = new Map<string, SqlParamDescriptor>();
  for (const m of matches) {
    const existing = seen.get(m.key);
    if (existing) {
      existing.count += 1;
    } else {
      seen.set(m.key, {
        key: m.key,
        name: m.name,
        syntax: m.syntax,
        count: 1,
      });
    }
  }
  return Array.from(seen.values());
}

export function formatSqlParamLiteral(entry: SqlParamValue, dialect: SqlDialect): string {
  if (entry.isNull || entry.type === "null") {
    return "NULL";
  }
  if (entry.type === "number") {
    const trimmed = entry.value.trim();
    if (!NUMBER_PATTERN.test(trimmed)) {
      throw new Error(`Invalid numeric value: "${entry.value}"`);
    }
    // Parenthesize signed numbers so `10-:x` with `-5` emits `10-(-5)` instead of `10--5` (comment).
    if (trimmed.startsWith("-") || trimmed.startsWith("+")) {
      return `(${trimmed})`;
    }
    return trimmed;
  }
  if (entry.type === "boolean") {
    const lower = entry.value.trim().toLowerCase();
    if (lower === "true" || lower === "1" || lower === "yes") {
      return dialect === "sqlite" || dialect === "mssql" ? "1" : "TRUE";
    }
    if (lower === "false" || lower === "0" || lower === "no") {
      return dialect === "sqlite" || dialect === "mssql" ? "0" : "FALSE";
    }
    throw new Error(`Invalid boolean value: "${entry.value}"`);
  }
  if (dialect === "mssql") {
    const escaped = entry.value.replaceAll("'", "''");
    return `N'${escaped}'`;
  }
  // String literal escaping per dialect
  if (dialect === "mysql" || dialect === "mariadb") {
    const escaped = entry.value
      .replaceAll("\\", "\\\\")
      .replaceAll("'", "''")
      .replaceAll("\0", "\\0")
      .replaceAll("\r", "\\r")
      .replaceAll("\n", "\\n")
      .replaceAll("\x1a", "\\Z");
    return `'${escaped}'`;
  }
  if (entry.value.includes("\0")) {
    throw new Error("String parameter cannot contain NUL bytes");
  }
  return `'${entry.value.replaceAll("'", "''")}'`;
}

/**
 * Performs a single-pass lexical replacement of detected parameters so values
 * containing `:other` or `${other}` are never re-substituted.
 */
export function substituteSqlParams(
  sql: string,
  values: Record<string, SqlParamValue>,
  dialect: SqlDialect,
): string {
  const matches = scanSqlParamMatches(sql, dialect);
  if (matches.length === 0) return sql;
  let out = "";
  let cursor = 0;
  for (const m of matches) {
    out += sql.slice(cursor, m.start);
    const val = values[m.key] ?? { value: "", type: "null", isNull: true };
    out += formatSqlParamLiteral(val, dialect);
    cursor = m.end;
  }
  out += sql.slice(cursor);
  return out;
}
