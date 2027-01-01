import type { SqlDialect } from "./sqlParams";

export type StatementDialect = SqlDialect | "clickhouse";

export interface SqlStatementSlice {
  text: string;
  from: number;
  to: number;
}

const TXN_FOLLOW_KEYWORDS = new Set([
  "TRANSACTION",
  "TRAN",
  "WORK",
  "DEFERRED",
  "IMMEDIATE",
  "EXCLUSIVE",
  "ISOLATION",
  "READ",
]);

const END_CONTROL_KEYWORDS = new Set(["IF", "LOOP", "WHILE", "REPEAT"]);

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
    while (j < sql.length && isIdentPart(sql[j])) j += 1;
    if (sql[j] === "$") return sql.slice(pos, j + 1);
  }
  return null;
}

function peekNextSignificantWord(sql: string, pos: number, dialect: StatementDialect): string | null {
  const hashComments = dialect === "mysql" || dialect === "mariadb" || dialect === "clickhouse";
  const nestedBlock = dialect === "postgres" || dialect === "mssql";
  let i = pos;
  while (i < sql.length) {
    const ch = sql[i];
    const next = sql[i + 1];
    if (ch === " " || ch === "\t" || ch === "\r" || ch === "\n") {
      i += 1;
      continue;
    }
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
    if (ch === "/" && next === "*") {
      let depth = 1;
      i += 2;
      while (i < sql.length && depth > 0) {
        if (nestedBlock && sql[i] === "/" && sql[i + 1] === "*") {
          depth += 1;
          i += 2;
          continue;
        }
        if (sql[i] === "*" && sql[i + 1] === "/") {
          depth -= 1;
          i += 2;
          continue;
        }
        i += 1;
      }
      continue;
    }
    if (ch === ";") return ";";
    if (isIdentStart(ch)) {
      let j = i + 1;
      while (j < sql.length && isIdentPart(sql[j])) j += 1;
      return sql.slice(i, j).toUpperCase();
    }
    return null;
  }
  return null;
}

function hasExecutableCode(sql: string, from: number, to: number, dialect: StatementDialect): boolean {
  const hashComments = dialect === "mysql" || dialect === "mariadb" || dialect === "clickhouse";
  const nestedBlock = dialect === "postgres" || dialect === "mssql";
  let i = from;
  while (i < to) {
    const ch = sql[i];
    const next = sql[i + 1];
    if (ch === " " || ch === "\t" || ch === "\r" || ch === "\n") {
      i += 1;
      continue;
    }
    if (ch === "-" && next === "-") {
      i += 2;
      while (i < to && sql[i] !== "\n") i += 1;
      continue;
    }
    if (hashComments && ch === "#") {
      i += 1;
      while (i < to && sql[i] !== "\n") i += 1;
      continue;
    }
    if (ch === "/" && next === "*") {
      let depth = 1;
      i += 2;
      while (i < to && depth > 0) {
        if (nestedBlock && sql[i] === "/" && sql[i + 1] === "*") {
          depth += 1;
          i += 2;
          continue;
        }
        if (sql[i] === "*" && sql[i + 1] === "/") {
          depth -= 1;
          i += 2;
          continue;
        }
        i += 1;
      }
      continue;
    }
    return true;
  }
  return false;
}

function matchMssqlGoLine(sql: string, lineStart: number): { end: number } | null {
  let i = lineStart;
  while (i < sql.length && (sql[i] === " " || sql[i] === "\t")) i += 1;
  if (i + 2 > sql.length) return null;
  if ((sql[i] !== "g" && sql[i] !== "G") || (sql[i + 1] !== "o" && sql[i + 1] !== "O")) {
    return null;
  }
  i += 2;
  if (i < sql.length && isIdentPart(sql[i])) return null;
  // Optional horizontal whitespace + repeat count
  let j = i;
  while (j < sql.length && (sql[j] === " " || sql[j] === "\t")) j += 1;
  if (j > i && j < sql.length && /[0-9]/.test(sql[j])) {
    while (j < sql.length && /[0-9]/.test(sql[j])) j += 1;
    i = j;
  }
  while (i < sql.length && (sql[i] === " " || sql[i] === "\t")) i += 1;
  // Optional line comment to end of line
  if (sql[i] === "-" && sql[i + 1] === "-") {
    while (i < sql.length && sql[i] !== "\n" && sql[i] !== "\r") i += 1;
  }
  if (i >= sql.length) return { end: i };
  if (sql[i] === "\r" && sql[i + 1] === "\n") return { end: i + 2 };
  if (sql[i] === "\n" || sql[i] === "\r") return { end: i + 1 };
  return null;
}

function pushSlice(
  out: SqlStatementSlice[],
  sql: string,
  rawStart: number,
  rawEnd: number,
  dialect: StatementDialect,
) {
  let from = rawStart;
  let to = rawEnd;
  while (from < to && /\s/.test(sql[from])) from += 1;
  while (to > from && /\s/.test(sql[to - 1])) to -= 1;
  if (from >= to) return;
  if (!hasExecutableCode(sql, from, to, dialect)) return;
  out.push({ text: sql.slice(from, to), from, to });
}

/**
 * Splits a SQL script into statements with exact `[from, to]` character ranges,
 * respecting strings, quoted identifiers, comments, dollar-quoted blocks,
 * compound `BEGIN ... END` bodies, and MSSQL standalone `GO` batch separators.
 */
export function splitSqlStatementsWithRanges(
  sql: string,
  dialect: StatementDialect,
): SqlStatementSlice[] {
  const hashComments = dialect === "mysql" || dialect === "mariadb" || dialect === "clickhouse";
  const backslashInSingle =
    dialect === "mysql" || dialect === "mariadb" || dialect === "clickhouse";
  const backslashInDouble = dialect === "mysql" || dialect === "mariadb";
  const nestedBlock = dialect === "postgres" || dialect === "mssql";
  const allowBrackets = dialect === "sqlite" || dialect === "mssql";
  const allowDollar = dialect === "postgres";

  const out: SqlStatementSlice[] = [];
  let stmtStart = 0;
  let beginDepth = 0;
  let skipNextCase = false;
  let atLineStart = true;
  let i = 0;

  while (i < sql.length) {
    if (dialect === "mssql" && atLineStart && beginDepth === 0) {
      const goMatch = matchMssqlGoLine(sql, i);
      if (goMatch) {
        pushSlice(out, sql, stmtStart, i, dialect);
        i = goMatch.end;
        stmtStart = i;
        atLineStart = true;
        continue;
      }
    }

    const ch = sql[i];
    const next = sql[i + 1];

    if (ch === "\n") {
      atLineStart = true;
      i += 1;
      continue;
    }
    if (ch === "\r") {
      if (next === "\n") i += 2;
      else i += 1;
      atLineStart = true;
      continue;
    }
    if (ch === " " || ch === "\t") {
      i += 1;
      continue;
    }

    // Line comments
    if (ch === "-" && next === "-") {
      i += 2;
      while (i < sql.length && sql[i] !== "\n" && sql[i] !== "\r") i += 1;
      atLineStart = false;
      continue;
    }
    if (hashComments && ch === "#") {
      i += 1;
      while (i < sql.length && sql[i] !== "\n" && sql[i] !== "\r") i += 1;
      atLineStart = false;
      continue;
    }

    // Block comments
    if (ch === "/" && next === "*") {
      let depth = 1;
      i += 2;
      while (i < sql.length && depth > 0) {
        if (nestedBlock && sql[i] === "/" && sql[i + 1] === "*") {
          depth += 1;
          i += 2;
          continue;
        }
        if (sql[i] === "*" && sql[i + 1] === "/") {
          depth -= 1;
          i += 2;
          continue;
        }
        i += 1;
      }
      atLineStart = false;
      continue;
    }

    // PostgreSQL E'...' escape strings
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
      atLineStart = false;
      continue;
    }

    // Single-quoted string
    if (ch === "'") {
      i += 1;
      while (i < sql.length) {
        if (backslashInSingle && sql[i] === "\\" && i + 1 < sql.length) {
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
      atLineStart = false;
      continue;
    }

    // Double-quoted identifier / string
    if (ch === '"') {
      i += 1;
      while (i < sql.length) {
        if (backslashInDouble && sql[i] === "\\" && i + 1 < sql.length) {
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
      atLineStart = false;
      continue;
    }

    // Backtick identifier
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
      atLineStart = false;
      continue;
    }

    // Bracket identifier ([...])
    if (allowBrackets && ch === "[") {
      i += 1;
      while (i < sql.length) {
        if (sql[i] === "]") {
          if (sql[i + 1] === "]") {
            i += 2;
            continue;
          }
          i += 1;
          break;
        }
        i += 1;
      }
      atLineStart = false;
      continue;
    }

    // Dollar-quoted literal ($$...$$ or $tag$...$tag$)
    if (allowDollar && ch === "$") {
      const tag = matchDollarQuote(sql, i);
      if (tag) {
        const closeIdx = sql.indexOf(tag, i + tag.length);
        i = closeIdx === -1 ? sql.length : closeIdx + tag.length;
        atLineStart = false;
        continue;
      }
    }

    // Statement terminator `;`
    if (ch === ";" && beginDepth === 0) {
      pushSlice(out, sql, stmtStart, i, dialect);
      i += 1;
      stmtStart = i;
      atLineStart = false;
      continue;
    }

    // Track compound BEGIN ... END blocks (and nested CASE ... END inside them)
    if (isIdentStart(ch)) {
      let j = i + 1;
      while (j < sql.length && isIdentPart(sql[j])) j += 1;
      const word = sql.slice(i, j).toUpperCase();
      if (skipNextCase && word === "CASE") {
        skipNextCase = false;
      } else {
        skipNextCase = false;
        if (word === "BEGIN") {
          const nextWord = peekNextSignificantWord(sql, j, dialect);
          if (nextWord !== null && nextWord !== ";" && !TXN_FOLLOW_KEYWORDS.has(nextWord)) {
            beginDepth += 1;
          }
        } else if (word === "CASE" && beginDepth > 0) {
          beginDepth += 1;
        } else if (word === "END" && beginDepth > 0) {
          const nextWord = peekNextSignificantWord(sql, j, dialect);
          if (!nextWord || !END_CONTROL_KEYWORDS.has(nextWord)) {
            beginDepth -= 1;
            if (nextWord === "CASE") {
              skipNextCase = true;
            }
          }
        }
      }
      i = j;
      atLineStart = false;
      continue;
    }

    atLineStart = false;
    i += 1;
  }

  pushSlice(out, sql, stmtStart, sql.length, dialect);
  return out;
}

/**
 * Returns the SQL statement containing (or nearest to) the editor cursor offset.
 */
export function findStatementAtCursor(
  sql: string,
  cursorOffset: number,
  dialect: StatementDialect,
): SqlStatementSlice | null {
  const stmts = splitSqlStatementsWithRanges(sql, dialect);
  if (stmts.length === 0) return null;
  const pos = Math.max(0, Math.min(sql.length, cursorOffset));

  for (const stmt of stmts) {
    if (pos >= stmt.from && pos <= stmt.to) return stmt;
    if (pos === stmt.to + 1 && sql[stmt.to] === ";") return stmt;
  }

  // Prefer preceding statement when cursor sits on the same line after its delimiter.
  for (let idx = stmts.length - 1; idx >= 0; idx -= 1) {
    const stmt = stmts[idx];
    if (pos > stmt.to) {
      const between = sql.slice(stmt.to, pos);
      if (!between.includes("\n")) return stmt;
      break;
    }
  }

  for (const stmt of stmts) {
    if (stmt.from > pos) return stmt;
  }

  return stmts[stmts.length - 1];
}
