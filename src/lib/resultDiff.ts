import type { CellValue, QueryResultSet } from './ipc'

export interface PinnedResultSet {
  id: string
  label: string
  pinnedAt: number
  sql?: string
  result: QueryResultSet
}

export type ResultDiffStatus = 'same' | 'added' | 'removed' | 'changed'

export interface ResultDiffCell {
  column: string
  left: CellValue | undefined
  right: CellValue | undefined
  changed: boolean
}

export interface ResultDiffRow {
  keyLabel: string
  status: ResultDiffStatus
  leftIndex: number | null
  rightIndex: number | null
  cells: Record<string, ResultDiffCell>
  changedColumns: string[]
}

export interface ResultDiffSummary {
  total: number
  same: number
  added: number
  removed: number
  changed: number
  columns: string[]
  leftOnlyColumns: string[]
  rightOnlyColumns: string[]
  keyColumnUsed: string | null
  rows: ResultDiffRow[]
}

/**
 * Produces a canonical comparison key that preserves SQL type distinctions
 * (e.g. `NULL` vs text `"NULL"`, int `"1"` vs text `"1"`).
 */
export function cellValueSignature(cell: CellValue | undefined): string {
  if (!cell) return 'missing:'
  if (cell.type === 'null') return 'null:'
  if (cell.type === 'bool') return `bool:${cell.value ? '1' : '0'}`
  if (cell.type === 'float') return `float:${Number.isNaN(cell.value) ? 'NaN' : String(cell.value)}`
  return `${cell.type}:${cell.value}`
}

export function formatDiffKeyPart(cell: CellValue | undefined): string {
  if (!cell) return '<missing>'
  if (cell.type === 'null') return 'NULL'
  if (cell.type === 'bool') return cell.value ? 'true' : 'false'
  return String(cell.value)
}

function buildColumnIndexMap(rs: QueryResultSet): Map<string, number> {
  const map = new Map<string, number>()
  rs.columns.forEach((col, idx) => {
    if (!map.has(col.name)) {
      map.set(col.name, idx)
    }
  })
  return map
}

function buildDiffRow(
  keyLabel: string,
  leftIdx: number | null,
  rightIdx: number | null,
  left: QueryResultSet,
  right: QueryResultSet,
  columns: string[],
  leftMap: Map<string, number>,
  rightMap: Map<string, number>,
): ResultDiffRow {
  const leftRow = leftIdx !== null ? left.rows[leftIdx] : undefined
  const rightRow = rightIdx !== null ? right.rows[rightIdx] : undefined
  const cells: Record<string, ResultDiffCell> = {}
  const changedColumns: string[] = []

  for (const col of columns) {
    const li = leftMap.get(col)
    const ri = rightMap.get(col)
    const lVal = leftRow && li !== undefined ? leftRow[li] : undefined
    const rVal = rightRow && ri !== undefined ? rightRow[ri] : undefined
    const changed =
      leftRow !== undefined &&
      rightRow !== undefined &&
      cellValueSignature(lVal) !== cellValueSignature(rVal)
    cells[col] = { column: col, left: lVal, right: rVal, changed }
    if (changed) {
      changedColumns.push(col)
    }
  }

  let status: ResultDiffStatus
  if (leftIdx === null) {
    status = 'added'
  } else if (rightIdx === null) {
    status = 'removed'
  } else if (changedColumns.length > 0) {
    status = 'changed'
  } else {
    status = 'same'
  }

  return {
    keyLabel,
    status,
    leftIndex: leftIdx,
    rightIndex: rightIdx,
    cells,
    changedColumns,
  }
}

export function compareResultSets(
  left: QueryResultSet,
  right: QueryResultSet,
  keyColumn?: string | null,
): ResultDiffSummary {
  const leftMap = buildColumnIndexMap(left)
  const rightMap = buildColumnIndexMap(right)

  const columns: string[] = []
  const leftOnlyColumns: string[] = []
  const rightOnlyColumns: string[] = []

  for (const name of leftMap.keys()) {
    columns.push(name)
    if (!rightMap.has(name)) leftOnlyColumns.push(name)
  }
  for (const name of rightMap.keys()) {
    if (!leftMap.has(name)) {
      columns.push(name)
      rightOnlyColumns.push(name)
    }
  }

  const trimmedKey = keyColumn?.trim() || ''
  const useKey = Boolean(trimmedKey && leftMap.has(trimmedKey) && rightMap.has(trimmedKey))
  const rows: ResultDiffRow[] = []

  if (useKey) {
    const lKeyIdx = leftMap.get(trimmedKey)!
    const rKeyIdx = rightMap.get(trimmedKey)!

    const leftCounts = new Map<string, number>()
    const leftEntries = new Map<string, { label: string; idx: number }>()
    const order: string[] = []

    for (let i = 0; i < left.rows.length; i++) {
      const cell = left.rows[i]?.[lKeyIdx]
      const sig = cellValueSignature(cell)
      const occ = (leftCounts.get(sig) ?? 0) + 1
      leftCounts.set(sig, occ)
      const compKey = `${sig}#${occ}`
      const label = occ > 1 ? `${formatDiffKeyPart(cell)} (#${occ})` : formatDiffKeyPart(cell)
      leftEntries.set(compKey, { label, idx: i })
      order.push(compKey)
    }

    const rightCounts = new Map<string, number>()
    const rightEntries = new Map<string, { label: string; idx: number }>()

    for (let i = 0; i < right.rows.length; i++) {
      const cell = right.rows[i]?.[rKeyIdx]
      const sig = cellValueSignature(cell)
      const occ = (rightCounts.get(sig) ?? 0) + 1
      rightCounts.set(sig, occ)
      const compKey = `${sig}#${occ}`
      const label = occ > 1 ? `${formatDiffKeyPart(cell)} (#${occ})` : formatDiffKeyPart(cell)
      rightEntries.set(compKey, { label, idx: i })
      if (!leftEntries.has(compKey)) {
        order.push(compKey)
      }
    }

    for (const compKey of order) {
      const l = leftEntries.get(compKey)
      const r = rightEntries.get(compKey)
      rows.push(
        buildDiffRow(
          l?.label ?? r?.label ?? compKey,
          l ? l.idx : null,
          r ? r.idx : null,
          left,
          right,
          columns,
          leftMap,
          rightMap,
        ),
      )
    }
  } else {
    const maxLen = Math.max(left.rows.length, right.rows.length)
    for (let i = 0; i < maxLen; i++) {
      rows.push(
        buildDiffRow(
          `#${i + 1}`,
          i < left.rows.length ? i : null,
          i < right.rows.length ? i : null,
          left,
          right,
          columns,
          leftMap,
          rightMap,
        ),
      )
    }
  }

  let same = 0
  let added = 0
  let removed = 0
  let changed = 0
  for (const row of rows) {
    if (row.status === 'same') same++
    else if (row.status === 'added') added++
    else if (row.status === 'removed') removed++
    else changed++
  }

  return {
    total: rows.length,
    same,
    added,
    removed,
    changed,
    columns,
    leftOnlyColumns,
    rightOnlyColumns,
    keyColumnUsed: useKey ? trimmedKey : null,
    rows,
  }
}
