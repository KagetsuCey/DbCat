import type { CellValue, ColumnMeta } from "./ipc";

export type CopySqlDialect = "mysql" | "mariadb" | "postgres" | "sqlite" | "clickhouse" | "mssql";

const NUMBER_PATTERN = /^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/;

export function quoteSqlIdent(name: string, dialect: CopySqlDialect): string {
  switch (dialect) {
    case "mysql":
    case "mariadb":
    case "clickhouse":
      return `\`${name.replaceAll("`", "``")}\``;
    case "mssql":
      return `[${name.replaceAll("]", "]]")}]`;
    case "postgres":
    case "sqlite":
      return `"${name.replaceAll('"', '""')}"`;
  }
}

export function formatQualifiedTable(
  target: { table: string; schema?: string },
  dialect: CopySqlDialect,
): string {
  const tbl = quoteSqlIdent(target.table, dialect);
  const sch = target.schema?.trim();
  if (!sch) return tbl;
  return `${quoteSqlIdent(sch, dialect)}.${tbl}`;
}

function escapeSqlString(raw: string, dialect: CopySqlDialect): string {
  if (dialect === "mssql") {
    return `N'${raw.replaceAll("'", "''").replaceAll("\0", "'+CHAR(0)+N'")}'`;
  }
  if (dialect === "mysql" || dialect === "mariadb" || dialect === "clickhouse") {
    let out = "'";
    for (let i = 0; i < raw.length; i += 1) {
      const ch = raw[i];
      if (ch === "\\") out += "\\\\";
      else if (ch === "'") out += "\\'";
      else if (ch === "\n") out += "\\n";
      else if (ch === "\r") out += "\\r";
      else if (ch === "\0") out += "\\0";
      else if (ch === "\x1a" && dialect !== "clickhouse") out += "\\Z";
      else out += ch;
    }
    return `${out}'`;
  }
  return `'${raw.replaceAll("'", "''")}'`;
}

export function formatCellSqlLiteral(cell: CellValue, dialect: CopySqlDialect): string {
  switch (cell.type) {
    case "null":
      return "NULL";
    case "bool":
      if (dialect === "mssql" || dialect === "sqlite") return cell.value ? "1" : "0";
      return cell.value ? "TRUE" : "FALSE";
    case "int":
    case "decimal": {
      const trimmed = cell.value.trim();
      if (NUMBER_PATTERN.test(trimmed)) return trimmed;
      return escapeSqlString(cell.value, dialect);
    }
    case "float":
      return Number.isFinite(cell.value) ? String(cell.value) : "NULL";
    case "bytes": {
      const hexMatch = cell.value.trim().match(/^(?:0x)?([0-9a-fA-F]*)/i);
      const cleanHex = (hexMatch?.[1] ?? "").toUpperCase();
      if (dialect === "sqlite") return `X'${cleanHex}'`;
      if (dialect === "postgres") return `E'\\\\x${cleanHex}'`;
      if (dialect === "clickhouse") return `unhex('${cleanHex}')`;
      return `0x${cleanHex}`;
    }
    case "text":
    case "json":
    case "datetime":
      return escapeSqlString(cell.value, dialect);
  }
}

export function buildInsertSql(
  target: { table: string; schema?: string },
  columns: ColumnMeta[],
  rows: CellValue[][],
  dialect: CopySqlDialect,
): string {
  if (columns.length === 0 || rows.length === 0) return "";
  const fq = formatQualifiedTable(target, dialect);
  const colList = columns.map((c) => quoteSqlIdent(c.name, dialect)).join(", ");
  return rows
    .map((row) => {
      const vals = columns
        .map((_, i) => formatCellSqlLiteral(row[i] ?? { type: "null" }, dialect))
        .join(", ");
      return `INSERT INTO ${fq} (${colList}) VALUES (${vals});`;
    })
    .join("\n");
}

export function buildUpdateSql(
  target: { table: string; schema?: string },
  columns: ColumnMeta[],
  row: CellValue[],
  pkColumns: string[],
  dialect: CopySqlDialect,
): string {
  if (columns.length === 0) return "";
  const fq = formatQualifiedTable(target, dialect);
  const pkSet = new Set(pkColumns.filter((name) => columns.some((c) => c.name === name)));

  const setIndices = columns
    .map((c, i) => ({ col: c, i }))
    .filter(({ col }) => !pkSet.has(col.name));
  const effectiveSet =
    setIndices.length > 0 ? setIndices : columns.map((col, i) => ({ col, i }));

  const whereIndices =
    pkSet.size > 0
      ? columns.map((col, i) => ({ col, i })).filter(({ col }) => pkSet.has(col.name))
      : columns
          .map((col, i) => ({ col, i }))
          .filter(({ i }) => (row[i] ?? { type: "null" }).type !== "null");
  const effectiveWhere =
    whereIndices.length > 0 ? whereIndices : [{ col: columns[0], i: 0 }];

  const setClause = effectiveSet
    .map(
      ({ col, i }) =>
        `${quoteSqlIdent(col.name, dialect)} = ${formatCellSqlLiteral(row[i] ?? { type: "null" }, dialect)}`,
    )
    .join(", ");

  const whereClause = effectiveWhere
    .map(({ col, i }) => {
      const cell = row[i] ?? { type: "null" };
      const qCol = quoteSqlIdent(col.name, dialect);
      if (cell.type === "null") return `${qCol} IS NULL`;
      return `${qCol} = ${formatCellSqlLiteral(cell, dialect)}`;
    })
    .join(" AND ");

  return `UPDATE ${fq} SET ${setClause} WHERE ${whereClause};`;
}

export function buildInClauseSql(
  columnName: string,
  values: CellValue[],
  dialect: CopySqlDialect,
): string {
  const qCol = quoteSqlIdent(columnName, dialect);
  const seen = new Set<string>();
  const literals: string[] = [];
  for (const val of values) {
    if (val.type === "null") continue;
    const lit = formatCellSqlLiteral(val, dialect);
    if (!seen.has(lit)) {
      seen.add(lit);
      literals.push(lit);
    }
  }
  if (literals.length === 0) return `${qCol} IS NULL`;
  return `${qCol} IN (${literals.join(", ")})`;
}
