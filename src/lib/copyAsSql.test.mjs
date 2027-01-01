import test from "node:test";
import assert from "node:assert/strict";
import {
  buildInClauseSql,
  buildInsertSql,
  buildUpdateSql,
  formatCellSqlLiteral,
  quoteSqlIdent,
} from "./copyAsSql.ts";

const cols = [
  { name: "id", data_type: "bigint" },
  { name: "name", data_type: "varchar" },
  { name: "active", data_type: "bool" },
  { name: "raw", data_type: "varbinary" },
  { name: "note", data_type: "text" },
];

test("quotes identifiers per dialect", () => {
  assert.equal(quoteSqlIdent("a`b", "mysql"), "`a``b`");
  assert.equal(quoteSqlIdent("a`b", "clickhouse"), "`a``b`");
  assert.equal(quoteSqlIdent("a]b", "mssql"), "[a]]b]");
  assert.equal(quoteSqlIdent('a"b', "postgres"), '"a""b"');
  assert.equal(quoteSqlIdent('a"b', "sqlite"), '"a""b"');
});

test("escapes literals safely across all 6 dialects", () => {
  const txt = { type: "text", value: "O'Brien\\x\n\r\0\x1a" };
  assert.equal(formatCellSqlLiteral(txt, "mysql"), "'O\\'Brien\\\\x\\n\\r\\0\\Z'");
  assert.equal(formatCellSqlLiteral(txt, "clickhouse"), "'O\\'Brien\\\\x\\n\\r\\0\x1a'");
  assert.equal(formatCellSqlLiteral(txt, "mssql"), "N'O''Brien\\x\n\r'+CHAR(0)+N'\x1a'");
  assert.equal(formatCellSqlLiteral(txt, "postgres"), "'O''Brien\\x\n\r\0\x1a'");

  const bytes = { type: "bytes", value: "0x0aff" };
  assert.equal(formatCellSqlLiteral(bytes, "mysql"), "0x0AFF");
  assert.equal(formatCellSqlLiteral(bytes, "mssql"), "0x0AFF");
  assert.equal(formatCellSqlLiteral(bytes, "sqlite"), "X'0AFF'");
  assert.equal(formatCellSqlLiteral(bytes, "postgres"), "E'\\\\x0AFF'");
  assert.equal(formatCellSqlLiteral(bytes, "clickhouse"), "unhex('0AFF')");

  assert.equal(formatCellSqlLiteral({ type: "bool", value: true }, "mssql"), "1");
  assert.equal(formatCellSqlLiteral({ type: "bool", value: false }, "sqlite"), "0");
  assert.equal(formatCellSqlLiteral({ type: "bool", value: true }, "postgres"), "TRUE");
  assert.equal(formatCellSqlLiteral({ type: "float", value: Number.NaN }, "mysql"), "NULL");
  assert.equal(formatCellSqlLiteral({ type: "decimal", value: " 12345.6789 " }, "mysql"), "12345.6789");
  assert.equal(
    formatCellSqlLiteral({ type: "bytes", value: "0xDEAD... (truncated)" }, "mysql"),
    "0xDEAD",
  );
  assert.equal(
    formatCellSqlLiteral({ type: "text", value: "a\0b'c" }, "mssql"),
    "N'a'+CHAR(0)+N'b''c'",
  );
});

test("builds INSERT statements with qualified schema.table", () => {
  const row = [
    { type: "int", value: "9007199254740993" },
    { type: "text", value: "Alice" },
    { type: "bool", value: true },
    { type: "bytes", value: "01AB" },
    { type: "null" },
  ];
  assert.equal(
    buildInsertSql({ schema: "dbo", table: "users" }, cols, [row], "mssql"),
    "INSERT INTO [dbo].[users] ([id], [name], [active], [raw], [note]) VALUES (9007199254740993, N'Alice', 1, 0x01AB, NULL);",
  );
  assert.equal(
    buildInsertSql({ schema: "public", table: "users" }, cols, [row], "postgres"),
    'INSERT INTO "public"."users" ("id", "name", "active", "raw", "note") VALUES (9007199254740993, \'Alice\', TRUE, E\'\\\\x01AB\', NULL);',
  );
});

test("builds UPDATE statements for PK, nullable PK, and missing PK", () => {
  const row = [
    { type: "int", value: "42" },
    { type: "text", value: "Bob" },
    { type: "bool", value: false },
    { type: "null" },
    { type: "null" },
  ];
  assert.equal(
    buildUpdateSql({ table: "users" }, cols, row, ["id"], "mysql"),
    "UPDATE `users` SET `name` = 'Bob', `active` = FALSE, `raw` = NULL, `note` = NULL WHERE `id` = 42;",
  );
  assert.equal(
    buildUpdateSql({ table: "users" }, cols, row, ["id", "note"], "sqlite"),
    'UPDATE "users" SET "name" = \'Bob\', "active" = 0, "raw" = NULL WHERE "id" = 42 AND "note" IS NULL;',
  );
  assert.equal(
    buildUpdateSql({ table: "users" }, cols, row, [], "sqlite"),
    'UPDATE "users" SET "id" = 42, "name" = \'Bob\', "active" = 0, "raw" = NULL, "note" = NULL WHERE "id" = 42 AND "name" = \'Bob\' AND "active" = 0;',
  );
});

test("builds deduplicated IN (...) clauses and IS NULL fallback", () => {
  assert.equal(
    buildInClauseSql(
      "id",
      [
        { type: "int", value: "1" },
        { type: "null" },
        { type: "int", value: "2" },
        { type: "int", value: "1" },
      ],
      "postgres",
    ),
    '"id" IN (1, 2)',
  );
  assert.equal(
    buildInClauseSql("note", [{ type: "null" }, { type: "null" }], "mysql"),
    "`note` IS NULL",
  );
});
