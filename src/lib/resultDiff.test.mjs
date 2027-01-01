import assert from 'node:assert/strict'
import test from 'node:test'
import { compareResultSets, cellValueSignature } from './resultDiff.ts'

function makeRs(cols, rows) {
  return {
    statement_index: 0,
    columns: cols.map((name) => ({ name, data_type: 'TEXT', nullable: true, table: 't' })),
    rows,
    affected_rows: 0,
    last_insert_id: null,
    duration_ms: 1,
    truncated: false,
  }
}

test('cellValueSignature distinguishes NULL from text "NULL" and int vs text', () => {
  assert.notEqual(
    cellValueSignature({ type: 'null' }),
    cellValueSignature({ type: 'text', value: 'NULL' }),
  )
  assert.notEqual(
    cellValueSignature({ type: 'int', value: '1' }),
    cellValueSignature({ type: 'text', value: '1' }),
  )
  assert.equal(
    cellValueSignature({ type: 'bool', value: true }),
    cellValueSignature({ type: 'bool', value: true }),
  )
})

test('compareResultSets aligns by row index and detects added/removed/changed', () => {
  const left = makeRs(['id', 'name'], [
    [{ type: 'int', value: '1' }, { type: 'text', value: 'Alice' }],
    [{ type: 'int', value: '2' }, { type: 'null' }],
  ])
  const right = makeRs(['id', 'name'], [
    [{ type: 'int', value: '1' }, { type: 'text', value: 'Alice' }],
    [{ type: 'int', value: '2' }, { type: 'text', value: 'NULL' }],
    [{ type: 'int', value: '3' }, { type: 'text', value: 'Carol' }],
  ])

  const diff = compareResultSets(left, right, null)
  assert.equal(diff.keyColumnUsed, null)
  assert.equal(diff.total, 3)
  assert.equal(diff.same, 1)
  assert.equal(diff.changed, 1)
  assert.equal(diff.added, 1)
  assert.equal(diff.removed, 0)
  assert.deepEqual(diff.rows[1].changedColumns, ['name'])
  assert.equal(diff.rows[2].status, 'added')
})

test('compareResultSets aligns by key column preserving duplicate keys and union columns', () => {
  const left = makeRs(['id', 'name', 'old_col'], [
    [{ type: 'int', value: '1' }, { type: 'text', value: 'A' }, { type: 'text', value: 'x' }],
    [{ type: 'int', value: '2' }, { type: 'text', value: 'B1' }, { type: 'text', value: 'x' }],
    [{ type: 'int', value: '2' }, { type: 'text', value: 'B2' }, { type: 'text', value: 'x' }],
  ])
  const right = makeRs(['id', 'name', 'new_col'], [
    [{ type: 'int', value: '2' }, { type: 'text', value: 'B1' }, { type: 'text', value: 'y' }],
    [{ type: 'int', value: '2' }, { type: 'text', value: 'B2-mod' }, { type: 'text', value: 'y' }],
    [{ type: 'int', value: '3' }, { type: 'text', value: 'C' }, { type: 'text', value: 'y' }],
  ])

  const diff = compareResultSets(left, right, 'id')
  assert.equal(diff.keyColumnUsed, 'id')
  assert.deepEqual(diff.columns, ['id', 'name', 'old_col', 'new_col'])
  assert.deepEqual(diff.leftOnlyColumns, ['old_col'])
  assert.deepEqual(diff.rightOnlyColumns, ['new_col'])
  assert.equal(diff.removed, 1)
  assert.equal(diff.added, 1)
  assert.equal(diff.changed, 2)
  assert.equal(diff.rows.find((r) => r.keyLabel === '1')?.status, 'removed')
  assert.equal(diff.rows.find((r) => r.keyLabel === '2 (#2)')?.changedColumns.includes('name'), true)
  assert.equal(diff.rows.find((r) => r.keyLabel === '3')?.status, 'added')
})
