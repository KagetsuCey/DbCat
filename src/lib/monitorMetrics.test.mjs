import assert from 'node:assert/strict'
import test from 'node:test'
import { appendMonitorSample, computeMonitorPoint, formatUptime } from './monitorMetrics.ts'

test('computeMonitorPoint uses instant ops on first sample and delta QPS/network thereafter', () => {
  const s1 = {
    timestamp_ms: 1000,
    engine: 'redis',
    uptime_secs: 100,
    connections_active: 3,
    connections_total: 10,
    connections_max: 1000,
    queries_total: 500,
    instant_ops_per_sec: 42,
    memory_used_bytes: 10 * 1024 * 1024,
    cache_hit_ratio: 98.5,
    bytes_in_total: 2048,
    bytes_out_total: 4096,
    extra_kpis: [],
  }
  const p1 = computeMonitorPoint(null, s1)
  assert.equal(p1.qps, 42)
  assert.equal(p1.memoryMb, 10)
  assert.equal(p1.cacheHitRatio, 98.5)
  assert.equal(p1.netInKbps, null)

  const s2 = {
    ...s1,
    timestamp_ms: 3000, // +2s
    queries_total: 600, // +100 -> 50/s
    bytes_in_total: 2048 + 4096, // +4KB / 2s -> 2 KB/s
    bytes_out_total: 4096 + 8192, // +8KB / 2s -> 4 KB/s
    cache_hit_ratio: 105, // clamped to 100
  }
  const p2 = computeMonitorPoint(s1, s2)
  assert.equal(p2.qps, 50)
  assert.equal(p2.netInKbps, 2)
  assert.equal(p2.netOutKbps, 4)
  assert.equal(p2.cacheHitRatio, 100)
})

test('computeMonitorPoint clamps negative counter resets to 0', () => {
  const s1 = {
    timestamp_ms: 1000,
    engine: 'mysql',
    connections_active: 1,
    connections_total: 2,
    queries_total: 1000,
    bytes_in_total: 5000,
    bytes_out_total: 5000,
    extra_kpis: [],
  }
  const s2 = {
    ...s1,
    timestamp_ms: 2000,
    queries_total: 10,
    bytes_in_total: 100,
    bytes_out_total: 200,
  }
  const p = computeMonitorPoint(s1, s2)
  assert.equal(p.qps, 0)
  assert.equal(p.netInKbps, 0)
  assert.equal(p.netOutKbps, 0)
})

test('appendMonitorSample bounds ring buffer and formatUptime formats cleanly', () => {
  let hist = []
  for (let i = 0; i < 10; i++) {
    hist = appendMonitorSample(
      hist,
      {
        timestampMs: i,
        qps: i,
        connectionsActive: 1,
        connectionsTotal: 1,
        memoryMb: null,
        cacheHitRatio: null,
        netInKbps: null,
        netOutKbps: null,
      },
      4,
    )
  }
  assert.equal(hist.length, 4)
  assert.deepEqual(
    hist.map((x) => x.qps),
    [6, 7, 8, 9],
  )
  assert.equal(formatUptime(90061), '1d 1h 1m')
  assert.equal(formatUptime(45), '45s')
  assert.equal(formatUptime(null), '—')
})
