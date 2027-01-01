import test from "node:test";
import assert from "node:assert/strict";
import { findStatementAtCursor, splitSqlStatementsWithRanges } from "./sqlStatement.ts";

test("splits multiple statements and locates statement under cursor", () => {
  const sql = "SELECT 1;\nSELECT * FROM users WHERE name = 'a;b';\nDELETE FROM temp;";
  const stmts = splitSqlStatementsWithRanges(sql, "mysql");
  assert.equal(stmts.length, 3);
  assert.equal(stmts[0].text, "SELECT 1");
  assert.equal(stmts[1].text, "SELECT * FROM users WHERE name = 'a;b'");
  assert.equal(stmts[2].text, "DELETE FROM temp");

  assert.equal(findStatementAtCursor(sql, 0, "mysql")?.text, "SELECT 1");
  assert.equal(findStatementAtCursor(sql, 8, "mysql")?.text, "SELECT 1"); // right on ';'
  assert.equal(findStatementAtCursor(sql, 9, "mysql")?.text, "SELECT 1"); // right after ';'
  assert.equal(findStatementAtCursor(sql, sql.indexOf("users"), "mysql")?.text, stmts[1].text);
  assert.equal(findStatementAtCursor(sql, sql.length, "mysql")?.text, "DELETE FROM temp");
});

test("ignores semicolons in comments, escapes, and backticks/brackets", () => {
  const mysql = "-- comment; ignored\n# hash; ignored\nSELECT `a;b`, 'it\\';s' FROM t; /* ; */ SELECT 2;";
  const mStmts = splitSqlStatementsWithRanges(mysql, "mysql");
  assert.equal(mStmts.length, 2);
  assert.ok(mStmts[0].text.includes("SELECT `a;b`, 'it\\';s' FROM t"));
  assert.equal(mStmts[1].text, "/* ; */ SELECT 2");

  const mssql = "SELECT [col;1] FROM [dbo].[t]; /* outer /* inner ; */ still comment */ SELECT 2;";
  const sStmts = splitSqlStatementsWithRanges(mssql, "mssql");
  assert.equal(sStmts.length, 2);
  assert.equal(sStmts[0].text, "SELECT [col;1] FROM [dbo].[t]");
  assert.equal(sStmts[1].text, "/* outer /* inner ; */ still comment */ SELECT 2");
});

test("keeps PostgreSQL dollar-quoted blocks intact", () => {
  const sql = `CREATE FUNCTION f() RETURNS void AS $body$
BEGIN
  PERFORM 1;
  PERFORM 2;
END;
$body$ LANGUAGE plpgsql;
SELECT f();`;
  const stmts = splitSqlStatementsWithRanges(sql, "postgres");
  assert.equal(stmts.length, 2);
  assert.ok(stmts[0].text.startsWith("CREATE FUNCTION f()"));
  assert.equal(stmts[1].text, "SELECT f()");
});

test("keeps compound BEGIN...END intact while splitting BEGIN TRANSACTION", () => {
  const triggerSql = `CREATE TRIGGER tr AFTER INSERT ON t
BEGIN
  INSERT INTO log VALUES (1);
  UPDATE stats SET c = c + 1;
END;
SELECT * FROM log;`;
  const tStmts = splitSqlStatementsWithRanges(triggerSql, "sqlite");
  assert.equal(tStmts.length, 2);
  assert.ok(tStmts[0].text.startsWith("CREATE TRIGGER tr"));
  assert.equal(tStmts[1].text, "SELECT * FROM log");

  const txnSql = "BEGIN TRANSACTION;\nINSERT INTO t VALUES (1);\nCOMMIT;";
  const txStmts = splitSqlStatementsWithRanges(txnSql, "sqlite");
  assert.equal(txStmts.length, 3);
  assert.equal(txStmts[0].text, "BEGIN TRANSACTION");
  assert.equal(txStmts[1].text, "INSERT INTO t VALUES (1)");
  assert.equal(txStmts[2].text, "COMMIT");
});

test("splits MSSQL standalone GO batch lines", () => {
  const sql = `SELECT 1
GO
SELECT 'GO' AS txt
  go 2 -- repeat
SELECT 3`;
  const stmts = splitSqlStatementsWithRanges(sql, "mssql");
  assert.equal(stmts.length, 3);
  assert.equal(stmts[0].text, "SELECT 1");
  assert.equal(stmts[1].text, "SELECT 'GO' AS txt");
  assert.equal(stmts[2].text, "SELECT 3");
});

test("returns null for empty or comment-only SQL", () => {
  assert.equal(findStatementAtCursor("   -- only comment\n/* block */", 5, "mysql"), null);
  assert.equal(findStatementAtCursor("", 0, "postgres"), null);
});

test("keeps CASE...END and END IF inside compound BEGIN...END blocks intact", () => {
  const sql = `CREATE TRIGGER tr AFTER INSERT ON t
BEGIN
  SELECT CASE WHEN NEW.x = 1 THEN 1 ELSE 0 END;
  IF NEW.x > 0 THEN
    INSERT INTO log VALUES (1);
  END IF;
  CASE NEW.x WHEN 1 THEN SELECT 1; END CASE;
END;
SELECT 2;`;
  const stmts = splitSqlStatementsWithRanges(sql, "mysql");
  assert.equal(stmts.length, 2);
  assert.ok(stmts[0].text.startsWith("CREATE TRIGGER tr"));
  assert.ok(stmts[0].text.endsWith("END"));
  assert.equal(stmts[1].text, "SELECT 2");
});
