import type { ServerMetricsSnapshot } from "./ipc";

export interface MonitorSamplePoint {
  timestampMs: number;
  qps: number;
  connectionsActive: number;
  connectionsTotal: number;
  memoryMb: number | null;
  cacheHitRatio: number | null;
  netInKbps: number | null;
  netOutKbps: number | null;
}

/**
 * Computes a single normalized chart point from consecutive `ServerMetricsSnapshot` readings.
 * Counter resets (negative deltas) safely clamp to `0`.
 */
export function computeMonitorPoint(
  prev: ServerMetricsSnapshot | null,
  curr: ServerMetricsSnapshot,
): MonitorSamplePoint {
  const dtSec =
    prev && curr.timestamp_ms > prev.timestamp_ms
      ? (curr.timestamp_ms - prev.timestamp_ms) / 1000
      : 0;

  let qps = 0;
  if (
    prev &&
    dtSec > 0 &&
    curr.queries_total !== null &&
    curr.queries_total !== undefined &&
    prev.queries_total !== null &&
    prev.queries_total !== undefined
  ) {
    const delta = curr.queries_total - prev.queries_total;
    qps = delta >= 0 ? delta / dtSec : 0;
  } else if (curr.instant_ops_per_sec !== null && curr.instant_ops_per_sec !== undefined) {
    qps = Math.max(0, curr.instant_ops_per_sec);
  }

  let netInKbps: number | null = null;
  if (
    prev &&
    dtSec > 0 &&
    curr.bytes_in_total !== null &&
    curr.bytes_in_total !== undefined &&
    prev.bytes_in_total !== null &&
    prev.bytes_in_total !== undefined
  ) {
    const delta = curr.bytes_in_total - prev.bytes_in_total;
    netInKbps = delta >= 0 ? delta / 1024 / dtSec : 0;
  }

  let netOutKbps: number | null = null;
  if (
    prev &&
    dtSec > 0 &&
    curr.bytes_out_total !== null &&
    curr.bytes_out_total !== undefined &&
    prev.bytes_out_total !== null &&
    prev.bytes_out_total !== undefined
  ) {
    const delta = curr.bytes_out_total - prev.bytes_out_total;
    netOutKbps = delta >= 0 ? delta / 1024 / dtSec : 0;
  }

  const memoryMb =
    curr.memory_used_bytes !== null && curr.memory_used_bytes !== undefined
      ? curr.memory_used_bytes / (1024 * 1024)
      : null;

  const cacheHitRatio =
    curr.cache_hit_ratio !== null && curr.cache_hit_ratio !== undefined
      ? Math.max(0, Math.min(100, curr.cache_hit_ratio))
      : null;

  return {
    timestampMs: curr.timestamp_ms,
    qps: Number.isFinite(qps) ? qps : 0,
    connectionsActive: curr.connections_active,
    connectionsTotal: curr.connections_total,
    memoryMb: memoryMb !== null && Number.isFinite(memoryMb) ? memoryMb : null,
    cacheHitRatio:
      cacheHitRatio !== null && Number.isFinite(cacheHitRatio) ? cacheHitRatio : null,
    netInKbps: netInKbps !== null && Number.isFinite(netInKbps) ? netInKbps : null,
    netOutKbps: netOutKbps !== null && Number.isFinite(netOutKbps) ? netOutKbps : null,
  };
}

/**
 * Appends a sample to an immutable bounded ring buffer (most recent `maxSamples` items).
 */
export function appendMonitorSample(
  history: MonitorSamplePoint[],
  next: MonitorSamplePoint,
  maxSamples = 60,
): MonitorSamplePoint[] {
  const cap = Math.max(2, maxSamples);
  const combined = [...history, next];
  if (combined.length <= cap) return combined;
  return combined.slice(combined.length - cap);
}

export function formatUptime(secs: number | null | undefined): string {
  if (secs === null || secs === undefined || !Number.isFinite(secs) || secs < 0) {
    return "—";
  }
  const s = Math.floor(secs);
  const days = Math.floor(s / 86400);
  const hrs = Math.floor((s % 86400) / 3600);
  const mins = Math.floor((s % 3600) / 60);
  if (days > 0) return `${days}d ${hrs}h ${mins}m`;
  if (hrs > 0) return `${hrs}h ${mins}m`;
  if (mins > 0) return `${mins}m ${s % 60}s`;
  return `${s}s`;
}
