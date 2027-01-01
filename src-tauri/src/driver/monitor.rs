use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::driver::clickhouse::ClickHouseHandle;
use crate::driver::manager::{ActiveConnection, DriverBackend};
use crate::driver::mongo::{self, MongoHandle};
use crate::driver::mssql::{self, MssqlHandle};
use crate::driver::postgres::PostgresHandle;
use crate::driver::redis::{self, RedisHandle, RedisServerInfo};
use crate::driver::CellValue;
use crate::error::AppError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetricKv {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerMetricsSnapshot {
    pub timestamp_ms: u64,
    pub engine: String,
    pub uptime_secs: Option<u64>,
    pub connections_active: u64,
    pub connections_total: u64,
    pub connections_max: Option<u64>,
    pub queries_total: Option<u64>,
    pub instant_ops_per_sec: Option<f64>,
    pub memory_used_bytes: Option<u64>,
    pub cache_hit_ratio: Option<f64>,
    pub bytes_in_total: Option<u64>,
    pub bytes_out_total: Option<u64>,
    pub extra_kpis: Vec<MetricKv>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockWaitInfo {
    pub waiting_pid: String,
    pub waiting_user: String,
    pub waiting_query: String,
    pub blocking_pid: String,
    pub blocking_user: String,
    pub blocking_query: String,
    pub wait_duration_ms: u64,
    pub lock_type: String,
    pub object_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlowQueryEntry {
    pub digest: String,
    pub database: Option<String>,
    pub calls: u64,
    pub total_time_ms: f64,
    pub avg_time_ms: f64,
    pub max_time_ms: Option<f64>,
    pub rows_examined: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerDiagnosticsReport {
    pub locks: Vec<LockWaitInfo>,
    pub slow_queries: Vec<SlowQueryEntry>,
    pub locks_note: Option<String>,
    pub slow_queries_note: Option<String>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn cell_text(cell: Option<&CellValue>) -> String {
    match cell {
        Some(CellValue::Text(s))
        | Some(CellValue::Json(s))
        | Some(CellValue::DateTime(s))
        | Some(CellValue::Int(s))
        | Some(CellValue::Decimal(s))
        | Some(CellValue::Bytes(s)) => s.clone(),
        Some(CellValue::Bool(b)) => b.to_string(),
        Some(CellValue::Float(f)) => f.to_string(),
        Some(CellValue::Null) | None => String::new(),
    }
}

fn cell_u64(cell: Option<&CellValue>) -> u64 {
    match cell {
        Some(CellValue::Int(s)) => s.parse::<u64>().unwrap_or(0),
        Some(CellValue::Decimal(s)) => s.parse::<f64>().unwrap_or(0.0).max(0.0) as u64,
        Some(CellValue::Float(f)) if f.is_finite() => f.max(0.0) as u64,
        Some(CellValue::Text(s)) => s.trim().parse::<u64>().unwrap_or(0),
        _ => 0,
    }
}

fn cell_f64(cell: Option<&CellValue>) -> f64 {
    match cell {
        Some(CellValue::Float(f)) if f.is_finite() => *f,
        Some(CellValue::Int(s)) | Some(CellValue::Decimal(s)) | Some(CellValue::Text(s)) => {
            s.trim().parse::<f64>().unwrap_or(0.0)
        }
        _ => 0.0,
    }
}

fn parse_u64(map: &HashMap<String, String>, key: &str) -> Option<u64> {
    map.get(key).and_then(|v| v.trim().parse::<u64>().ok())
}

/// Computes a clamped cache hit percentage (`0.0..=100.0`).
/// When `hits_is_total_requests` is `true`, `second` is treated as misses/disk-reads to subtract from `first`.
pub fn compute_hit_ratio(first: u64, second: u64, hits_is_total_requests: bool) -> Option<f64> {
    if hits_is_total_requests {
        if first == 0 {
            return None;
        }
        let hits = first.saturating_sub(second);
        let pct = (hits as f64 / first as f64) * 100.0;
        Some(pct.clamp(0.0, 100.0))
    } else {
        let total = first.saturating_add(second);
        if total == 0 {
            return None;
        }
        let pct = (first as f64 / total as f64) * 100.0;
        Some(pct.clamp(0.0, 100.0))
    }
}

pub fn parse_mysql_status_metrics(
    status: &HashMap<String, String>,
    vars: &HashMap<String, String>,
    engine: &str,
) -> ServerMetricsSnapshot {
    let uptime_secs = parse_u64(status, "Uptime");
    let connections_active = parse_u64(status, "Threads_running").unwrap_or(0);
    let connections_total = parse_u64(status, "Threads_connected").unwrap_or(0);
    let connections_max = parse_u64(vars, "max_connections");
    let queries_total = parse_u64(status, "Questions").or_else(|| parse_u64(status, "Queries"));
    let memory_used_bytes = parse_u64(status, "Innodb_buffer_pool_bytes_data")
        .or_else(|| parse_u64(vars, "innodb_buffer_pool_size"));
    let bp_reads = parse_u64(status, "Innodb_buffer_pool_reads").unwrap_or(0);
    let bp_reqs = parse_u64(status, "Innodb_buffer_pool_read_requests").unwrap_or(0);
    let cache_hit_ratio = compute_hit_ratio(bp_reqs, bp_reads, true);
    let bytes_in_total = parse_u64(status, "Bytes_received");
    let bytes_out_total = parse_u64(status, "Bytes_sent");

    let mut extra_kpis = Vec::new();
    if let Some(slow) = status.get("Slow_queries") {
        extra_kpis.push(MetricKv {
            label: "Slow queries".into(),
            value: slow.clone(),
        });
    }
    if let Some(aborted) = status.get("Aborted_connects") {
        extra_kpis.push(MetricKv {
            label: "Aborted connects".into(),
            value: aborted.clone(),
        });
    }
    if let Some(ver) = vars.get("version") {
        extra_kpis.push(MetricKv {
            label: "Version".into(),
            value: ver.clone(),
        });
    }

    ServerMetricsSnapshot {
        timestamp_ms: now_ms(),
        engine: engine.to_string(),
        uptime_secs,
        connections_active,
        connections_total,
        connections_max,
        queries_total,
        instant_ops_per_sec: None,
        memory_used_bytes,
        cache_hit_ratio,
        bytes_in_total,
        bytes_out_total,
        extra_kpis,
    }
}

pub fn parse_redis_metrics(info: &RedisServerInfo) -> ServerMetricsSnapshot {
    let find = |section: &str, key: &str| -> Option<&str> {
        info.raw_sections
            .get(section)
            .and_then(|pairs| pairs.iter().find(|(k, _)| k == key))
            .map(|(_, v)| v.as_str())
    };
    let used_mem = find("Memory", "used_memory").and_then(|s| s.parse::<u64>().ok());
    let max_clients = find("Clients", "maxclients").and_then(|s| s.parse::<u64>().ok());
    let hits = find("Stats", "keyspace_hits")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let misses = find("Stats", "keyspace_misses")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let net_in = find("Stats", "total_net_input_bytes").and_then(|s| s.parse::<u64>().ok());
    let net_out = find("Stats", "total_net_output_bytes").and_then(|s| s.parse::<u64>().ok());
    let blocked = find("Clients", "blocked_clients").unwrap_or("0");

    let extra_kpis = vec![
        MetricKv {
            label: "Version".into(),
            value: info.version.clone(),
        },
        MetricKv {
            label: "Role".into(),
            value: info.role.clone(),
        },
        MetricKv {
            label: "Used / Peak".into(),
            value: format!("{} / {}", info.used_memory_human, info.used_memory_peak_human),
        },
        MetricKv {
            label: "Blocked clients".into(),
            value: blocked.to_string(),
        },
    ];

    ServerMetricsSnapshot {
        timestamp_ms: now_ms(),
        engine: "redis".into(),
        uptime_secs: Some(info.uptime_secs),
        connections_active: info.connected_clients,
        connections_total: info.connected_clients,
        connections_max: max_clients,
        queries_total: Some(info.total_commands_processed),
        instant_ops_per_sec: Some(info.instantaneous_ops_per_sec as f64),
        memory_used_bytes: used_mem,
        cache_hit_ratio: compute_hit_ratio(hits, misses, false),
        bytes_in_total: net_in,
        bytes_out_total: net_out,
        extra_kpis,
    }
}

fn json_as_u64(v: Option<&JsonValue>) -> Option<u64> {
    let val = v?;
    if let Some(n) = val.as_u64() {
        return Some(n);
    }
    if let Some(n) = val.as_i64() {
        return if n >= 0 { Some(n as u64) } else { None };
    }
    if let Some(obj) = val.as_object() {
        if let Some(s) = obj.get("$numberLong").and_then(|x| x.as_str()) {
            return s.parse::<u64>().ok();
        }
        if let Some(s) = obj.get("$numberInt").and_then(|x| x.as_str()) {
            return s.parse::<u64>().ok();
        }
        if let Some(s) = obj.get("$numberDouble").and_then(|x| x.as_str()) {
            return s.parse::<f64>().ok().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f as u64);
        }
    }
    val.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f as u64)
}

pub fn parse_mongo_server_status(status_json: &str) -> Result<ServerMetricsSnapshot, AppError> {
    let doc: JsonValue = serde_json::from_str(status_json)
        .map_err(|e| AppError::Driver(format!("Invalid MongoDB serverStatus JSON: {e}")))?;
    let uptime_secs = json_as_u64(doc.get("uptime"));
    let conns = doc.get("connections");
    let current = json_as_u64(conns.and_then(|c| c.get("current"))).unwrap_or(0);
    let active = json_as_u64(conns.and_then(|c| c.get("active"))).unwrap_or(current);
    let avail = json_as_u64(conns.and_then(|c| c.get("available")));
    let max_conns = avail.map(|a| current.saturating_add(a));

    let op = doc.get("opcounters");
    let queries_total = op.map(|o| {
        ["query", "insert", "update", "delete", "getmore", "command"]
            .iter()
            .filter_map(|k| json_as_u64(o.get(*k)))
            .sum::<u64>()
    });
    let resident_mb = json_as_u64(doc.get("mem").and_then(|m| m.get("resident")));
    let memory_used_bytes = resident_mb.map(|mb| mb.saturating_mul(1024 * 1024));
    let net_in = json_as_u64(doc.get("network").and_then(|n| n.get("bytesIn")));
    let net_out = json_as_u64(doc.get("network").and_then(|n| n.get("bytesOut")));

    let mut extra_kpis = Vec::new();
    if let Some(ver) = doc.get("version").and_then(|v| v.as_str()) {
        extra_kpis.push(MetricKv {
            label: "Version".into(),
            value: ver.to_string(),
        });
    }
    if let Some(wt_bytes) = json_as_u64(
        doc.get("wiredTiger")
            .and_then(|w| w.get("cache"))
            .and_then(|c| c.get("bytes currently in the cache")),
    ) {
        extra_kpis.push(MetricKv {
            label: "WiredTiger cache".into(),
            value: format!("{:.1} MB", wt_bytes as f64 / (1024.0 * 1024.0)),
        });
    }

    Ok(ServerMetricsSnapshot {
        timestamp_ms: now_ms(),
        engine: "mongodb".into(),
        uptime_secs,
        connections_active: active,
        connections_total: current,
        connections_max: max_conns,
        queries_total,
        instant_ops_per_sec: None,
        memory_used_bytes,
        cache_hit_ratio: None,
        bytes_in_total: net_in,
        bytes_out_total: net_out,
        extra_kpis,
    })
}

pub async fn collect_server_metrics(
    active: &ActiveConnection,
) -> Result<ServerMetricsSnapshot, AppError> {
    match &active.backend {
        DriverBackend::Mysql(pool) => {
            collect_mysql_metrics(pool, active.db_type.as_str()).await
        }
        DriverBackend::Postgres(handle) => collect_postgres_metrics(handle).await,
        DriverBackend::Redis(handle) => {
            let info = redis::get_server_info(handle).await?;
            Ok(parse_redis_metrics(&info))
        }
        DriverBackend::ClickHouse(handle) => collect_clickhouse_metrics(handle).await,
        DriverBackend::Mssql(handle) => collect_mssql_metrics(handle).await,
        DriverBackend::Mongo(handle) => {
            let resp = mongo::run_command(handle, true, "admin", r#"{"serverStatus": 1}"#, true).await?;
            parse_mongo_server_status(&resp.result_json)
        }
        DriverBackend::Sqlite(_) => Err(AppError::InvalidInput(
            "Real-time server monitor is not applicable to local SQLite files".into(),
        )),
    }
}

pub async fn collect_server_diagnostics(
    active: &ActiveConnection,
    limit: Option<usize>,
) -> Result<ServerDiagnosticsReport, AppError> {
    let lim = limit.unwrap_or(50).clamp(1, 200);
    match &active.backend {
        DriverBackend::Mysql(pool) => collect_mysql_diagnostics(pool, lim).await,
        DriverBackend::Postgres(handle) => collect_postgres_diagnostics(handle, lim).await,
        DriverBackend::Redis(handle) => collect_redis_diagnostics(handle, lim).await,
        DriverBackend::ClickHouse(handle) => collect_clickhouse_diagnostics(handle, lim).await,
        DriverBackend::Mssql(handle) => collect_mssql_diagnostics(handle, lim).await,
        DriverBackend::Mongo(handle) => collect_mongo_diagnostics(handle, lim).await,
        DriverBackend::Sqlite(_) => Err(AppError::InvalidInput(
            "Server diagnostics are not applicable to local SQLite files".into(),
        )),
    }
}

async fn collect_mysql_metrics(
    pool: &mysql_async::Pool,
    engine: &str,
) -> Result<ServerMetricsSnapshot, AppError> {
    use mysql_async::prelude::Queryable;
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;
    let status_rows: Vec<(String, String)> = conn
        .query("SHOW GLOBAL STATUS")
        .await
        .map_err(|e| AppError::Driver(format!("SHOW GLOBAL STATUS failed: {e}")))?;
    let var_rows: Vec<(String, String)> = conn
        .query(
            "SHOW GLOBAL VARIABLES WHERE Variable_name IN ('max_connections', 'innodb_buffer_pool_size', 'version')",
        )
        .await
        .unwrap_or_default();
    let status: HashMap<String, String> = status_rows.into_iter().collect();
    let vars: HashMap<String, String> = var_rows.into_iter().collect();
    Ok(parse_mysql_status_metrics(&status, &vars, engine))
}

async fn collect_mysql_diagnostics(
    pool: &mysql_async::Pool,
    limit: usize,
) -> Result<ServerDiagnosticsReport, AppError> {
    use mysql_async::prelude::Queryable;
    let mut conn = pool
        .get_conn()
        .await
        .map_err(|e| AppError::Driver(format!("Connection error: {e}")))?;

    let mut locks = Vec::new();
    let mut locks_note = None;
    let lock_sql = format!(
        "SELECT CAST(r.PROCESSLIST_ID AS CHAR), COALESCE(r.PROCESSLIST_USER, ''), \
                COALESCE(r.PROCESSLIST_INFO, ''), \
                CAST(b.PROCESSLIST_ID AS CHAR), COALESCE(b.PROCESSLIST_USER, ''), \
                COALESCE(b.PROCESSLIST_INFO, ''), \
                CAST(COALESCE(r.PROCESSLIST_TIME, 0) * 1000 AS UNSIGNED), \
                COALESCE(dl.LOCK_TYPE, 'ROW'), \
                CONCAT(COALESCE(dl.OBJECT_SCHEMA, ''), '.', COALESCE(dl.OBJECT_NAME, '')) \
         FROM performance_schema.data_lock_waits w \
         JOIN performance_schema.threads r ON r.THREAD_ID = w.REQUESTING_THREAD_ID \
         JOIN performance_schema.threads b ON b.THREAD_ID = w.BLOCKING_THREAD_ID \
         LEFT JOIN performance_schema.data_locks dl ON dl.ENGINE_LOCK_ID = w.REQUESTING_ENGINE_LOCK_ID \
         LIMIT {limit}"
    );
    match conn
        .query::<(String, String, String, String, String, String, u64, String, String), _>(&lock_sql)
        .await
    {
        Ok(rows) => {
            for (wp, wu, wq, bp, bu, bq, ms, ltype, obj) in rows {
                locks.push(LockWaitInfo {
                    waiting_pid: wp,
                    waiting_user: wu,
                    waiting_query: wq,
                    blocking_pid: bp,
                    blocking_user: bu,
                    blocking_query: bq,
                    wait_duration_ms: ms,
                    lock_type: ltype,
                    object_name: if obj == "." { None } else { Some(obj) },
                });
            }
        }
        Err(_) => {
            locks_note = Some(
                "performance_schema.data_lock_waits unavailable; showing active waiting sessions from PROCESSLIST".into(),
            );
            let fallback: Vec<(u64, String, String, i64, String)> = conn
                .query(
                    "SELECT ID, COALESCE(USER, ''), COALESCE(STATE, ''), COALESCE(TIME, 0), COALESCE(INFO, '') \
                     FROM information_schema.PROCESSLIST \
                     WHERE LOWER(COALESCE(STATE, '')) LIKE '%lock%' OR LOWER(COALESCE(STATE, '')) LIKE '%waiting%' \
                     LIMIT 50",
                )
                .await
                .unwrap_or_default();
            for (id, user, state, secs, info) in fallback {
                locks.push(LockWaitInfo {
                    waiting_pid: id.to_string(),
                    waiting_user: user,
                    waiting_query: info,
                    blocking_pid: "?".into(),
                    blocking_user: String::new(),
                    blocking_query: String::new(),
                    wait_duration_ms: secs.max(0) as u64 * 1000,
                    lock_type: state,
                    object_name: None,
                });
            }
        }
    }

    let mut slow_queries = Vec::new();
    let mut slow_queries_note = None;
    let slow_sql = format!(
        "SELECT COALESCE(DIGEST_TEXT, ''), SCHEMA_NAME, COUNT_STAR, \
                SUM_TIMER_WAIT / 1000000000.0, AVG_TIMER_WAIT / 1000000000.0, \
                MAX_TIMER_WAIT / 1000000000.0, SUM_ROWS_EXAMINED \
         FROM performance_schema.events_statements_summary_by_digest \
         WHERE DIGEST_TEXT IS NOT NULL \
         ORDER BY SUM_TIMER_WAIT DESC LIMIT {limit}"
    );
    match conn
        .query::<(String, Option<String>, u64, f64, f64, f64, u64), _>(&slow_sql)
        .await
    {
        Ok(rows) => {
            for (digest, db, calls, total_ms, avg_ms, max_ms, examined) in rows {
                slow_queries.push(SlowQueryEntry {
                    digest,
                    database: db,
                    calls,
                    total_time_ms: total_ms,
                    avg_time_ms: avg_ms,
                    max_time_ms: Some(max_ms),
                    rows_examined: Some(examined),
                });
            }
        }
        Err(_) => {
            slow_queries_note = Some(
                "performance_schema digest summary unavailable; showing longest active queries from PROCESSLIST".into(),
            );
            let fallback: Vec<(Option<String>, i64, String)> = conn
                .query(
                    "SELECT DB, COALESCE(TIME, 0), COALESCE(INFO, '') \
                     FROM information_schema.PROCESSLIST \
                     WHERE COMMAND <> 'Sleep' AND INFO IS NOT NULL \
                     ORDER BY TIME DESC LIMIT 50",
                )
                .await
                .unwrap_or_default();
            for (db, secs, info) in fallback {
                let ms = secs.max(0) as f64 * 1000.0;
                slow_queries.push(SlowQueryEntry {
                    digest: info,
                    database: db,
                    calls: 1,
                    total_time_ms: ms,
                    avg_time_ms: ms,
                    max_time_ms: Some(ms),
                    rows_examined: None,
                });
            }
        }
    }

    Ok(ServerDiagnosticsReport {
        locks,
        slow_queries,
        locks_note,
        slow_queries_note,
    })
}

async fn collect_postgres_metrics(
    handle: &PostgresHandle,
) -> Result<ServerMetricsSnapshot, AppError> {
    let client = handle.get_client(None).await?;
    let row = client
        .query_one(
            "SELECT \
                EXTRACT(EPOCH FROM (now() - pg_postmaster_start_time()))::bigint, \
                (SELECT count(*)::bigint FROM pg_stat_activity WHERE state = 'active'), \
                (SELECT count(*)::bigint FROM pg_stat_activity), \
                (SELECT setting::bigint FROM pg_settings WHERE name = 'max_connections'), \
                (SELECT COALESCE(sum(xact_commit + xact_rollback), 0)::bigint FROM pg_stat_database), \
                (SELECT COALESCE(sum(blks_hit), 0)::bigint FROM pg_stat_database), \
                (SELECT COALESCE(sum(blks_read), 0)::bigint FROM pg_stat_database), \
                (SELECT setting FROM pg_settings WHERE name = 'server_version')",
            &[],
        )
        .await
        .map_err(|e| AppError::Driver(format!("PostgreSQL metrics failed: {e}")))?;

    let uptime: i64 = row.get(0);
    let active: i64 = row.get(1);
    let total: i64 = row.get(2);
    let max_c: i64 = row.get(3);
    let xacts: i64 = row.get(4);
    let blks_hit: i64 = row.get(5);
    let blks_read: i64 = row.get(6);
    let version: String = row.get(7);

    let shared_buf_bytes = client
        .query_one(
            "SELECT pg_size_bytes(setting || unit)::bigint FROM pg_settings WHERE name = 'shared_buffers'",
            &[],
        )
        .await
        .ok()
        .map(|r| r.get::<_, i64>(0).max(0) as u64);

    Ok(ServerMetricsSnapshot {
        timestamp_ms: now_ms(),
        engine: "postgres".into(),
        uptime_secs: Some(uptime.max(0) as u64),
        connections_active: active.max(0) as u64,
        connections_total: total.max(0) as u64,
        connections_max: Some(max_c.max(0) as u64),
        queries_total: Some(xacts.max(0) as u64),
        instant_ops_per_sec: None,
        memory_used_bytes: shared_buf_bytes,
        cache_hit_ratio: compute_hit_ratio(blks_hit.max(0) as u64, blks_read.max(0) as u64, false),
        bytes_in_total: None,
        bytes_out_total: None,
        extra_kpis: vec![MetricKv {
            label: "Version".into(),
            value: version,
        }],
    })
}

async fn collect_postgres_diagnostics(
    handle: &PostgresHandle,
    limit: usize,
) -> Result<ServerDiagnosticsReport, AppError> {
    let client = handle.get_client(None).await?;
    let mut locks = Vec::new();
    let mut locks_note = None;
    let lock_sql = format!(
        "SELECT w.pid::text, COALESCE(w.usename, ''), COALESCE(w.query, ''), \
                b.pid::text, COALESCE(b.usename, ''), COALESCE(b.query, ''), \
                GREATEST(0, (EXTRACT(EPOCH FROM (now() - w.query_start)) * 1000))::bigint, \
                COALESCE(w.wait_event_type, 'Lock') \
         FROM pg_stat_activity w \
         JOIN LATERAL unnest(pg_blocking_pids(w.pid)) AS bp(pid) ON true \
         JOIN pg_stat_activity b ON b.pid = bp.pid \
         LIMIT {limit}"
    );
    match client.query(&lock_sql, &[]).await {
        Ok(rows) => {
            for r in rows {
                locks.push(LockWaitInfo {
                    waiting_pid: r.get(0),
                    waiting_user: r.get(1),
                    waiting_query: r.get(2),
                    blocking_pid: r.get(3),
                    blocking_user: r.get(4),
                    blocking_query: r.get(5),
                    wait_duration_ms: r.get::<_, i64>(6).max(0) as u64,
                    lock_type: r.get(7),
                    object_name: None,
                });
            }
        }
        Err(e) => {
            locks_note = Some(format!("Unable to query pg_blocking_pids: {e}"));
        }
    }

    let mut slow_queries = Vec::new();
    let mut slow_queries_note = None;
    let pg13_sql = format!(
        "SELECT query, current_database(), calls, total_exec_time, mean_exec_time, max_exec_time, rows \
         FROM pg_stat_statements ORDER BY total_exec_time DESC LIMIT {limit}"
    );
    let pg12_sql = format!(
        "SELECT query, current_database(), calls, total_time, mean_time, max_time, rows \
         FROM pg_stat_statements ORDER BY total_time DESC LIMIT {limit}"
    );
    let stmt_res = match client.query(&pg13_sql, &[]).await {
        Ok(r) => Ok(r),
        Err(_) => client.query(&pg12_sql, &[]).await,
    };
    match stmt_res {
        Ok(rows) => {
            for r in rows {
                let calls: i64 = r.get(2);
                let total_ms: f64 = r.get(3);
                let mean_ms: f64 = r.get(4);
                let max_ms: f64 = r.get(5);
                let rows_cnt: i64 = r.get(6);
                slow_queries.push(SlowQueryEntry {
                    digest: r.get(0),
                    database: r.get(1),
                    calls: calls.max(0) as u64,
                    total_time_ms: total_ms,
                    avg_time_ms: mean_ms,
                    max_time_ms: Some(max_ms),
                    rows_examined: Some(rows_cnt.max(0) as u64),
                });
            }
        }
        Err(_) => {
            slow_queries_note = Some(
                "pg_stat_statements extension not installed; showing active sessions from pg_stat_activity".into(),
            );
            let fb = format!(
                "SELECT query, datname, GREATEST(0, EXTRACT(EPOCH FROM (now() - query_start)) * 1000)::double precision \
                 FROM pg_stat_activity WHERE state = 'active' AND query IS NOT NULL \
                 ORDER BY query_start ASC NULLS LAST LIMIT {limit}"
            );
            if let Ok(rows) = client.query(&fb, &[]).await {
                for r in rows {
                    let ms: f64 = r.get(2);
                    slow_queries.push(SlowQueryEntry {
                        digest: r.get(0),
                        database: r.get(1),
                        calls: 1,
                        total_time_ms: ms,
                        avg_time_ms: ms,
                        max_time_ms: Some(ms),
                        rows_examined: None,
                    });
                }
            }
        }
    }

    Ok(ServerDiagnosticsReport {
        locks,
        slow_queries,
        locks_note,
        slow_queries_note,
    })
}

async fn collect_redis_diagnostics(
    handle: &RedisHandle,
    limit: usize,
) -> Result<ServerDiagnosticsReport, AppError> {
    let entries = redis::get_slowlog(handle, limit).await?;
    let slow_queries = entries
        .into_iter()
        .map(|(duration_us, _ts, cmd)| {
            let ms = duration_us as f64 / 1000.0;
            SlowQueryEntry {
                digest: cmd,
                database: None,
                calls: 1,
                total_time_ms: ms,
                avg_time_ms: ms,
                max_time_ms: Some(ms),
                rows_examined: None,
            }
        })
        .collect();
    Ok(ServerDiagnosticsReport {
        locks: Vec::new(),
        slow_queries,
        locks_note: Some("Redis executes commands single-threadedly; lock-wait trees are not applicable.".into()),
        slow_queries_note: None,
    })
}

async fn collect_clickhouse_metrics(
    handle: &ClickHouseHandle,
) -> Result<ServerMetricsSnapshot, AppError> {
    let (_, m_rows, _) = handle
        .query_json_compact(
            "SELECT metric, value FROM system.metrics \
             WHERE metric IN ('Query', 'HTTPConnection', 'TCPConnection', 'MemoryTracking')",
            None,
            None,
            true,
        )
        .await?;
    let mut metrics = HashMap::new();
    for r in m_rows {
        metrics.insert(cell_text(r.first()), cell_u64(r.get(1)));
    }
    let (_, e_rows, _) = handle
        .query_json_compact(
            "SELECT event, value FROM system.events WHERE event IN ('Query', 'NetworkReceiveBytes', 'NetworkSendBytes')",
            None,
            None,
            true,
        )
        .await
        .unwrap_or_default();
    let mut events = HashMap::new();
    for r in e_rows {
        events.insert(cell_text(r.first()), cell_u64(r.get(1)));
    }
    let uptime = handle
        .query_json_compact("SELECT uptime()", None, None, true)
        .await
        .ok()
        .and_then(|(_, r, _)| r.first().map(|row| cell_u64(row.first())));

    let active_q = metrics.get("Query").copied().unwrap_or(0);
    let total_conns = metrics.get("HTTPConnection").copied().unwrap_or(0)
        + metrics.get("TCPConnection").copied().unwrap_or(0);
    let mem = metrics.get("MemoryTracking").copied();
    let q_total = events.get("Query").copied();

    Ok(ServerMetricsSnapshot {
        timestamp_ms: now_ms(),
        engine: "clickhouse".into(),
        uptime_secs: uptime,
        connections_active: active_q,
        connections_total: total_conns,
        connections_max: None,
        queries_total: q_total,
        instant_ops_per_sec: None,
        memory_used_bytes: mem,
        cache_hit_ratio: None,
        bytes_in_total: events.get("NetworkReceiveBytes").copied(),
        bytes_out_total: events.get("NetworkSendBytes").copied(),
        extra_kpis: vec![MetricKv {
            label: "Active queries".into(),
            value: active_q.to_string(),
        }],
    })
}

async fn collect_clickhouse_diagnostics(
    handle: &ClickHouseHandle,
    limit: usize,
) -> Result<ServerDiagnosticsReport, AppError> {
    let mut locks = Vec::new();
    let mut locks_note = Some(
        "ClickHouse uses lock-free MVCC parts; showing pending mutations from system.mutations if any.".into(),
    );
    if let Ok((_, m_rows, _)) = handle
        .query_json_compact(
            &format!(
                "SELECT mutation_id, database, table, command, toString(create_time) \
                 FROM system.mutations WHERE is_done = 0 LIMIT {limit}"
            ),
            None,
            None,
            true,
        )
        .await
    {
        for r in m_rows {
            locks.push(LockWaitInfo {
                waiting_pid: cell_text(r.first()),
                waiting_user: "mutation".into(),
                waiting_query: cell_text(r.get(3)),
                blocking_pid: "-".into(),
                blocking_user: String::new(),
                blocking_query: String::new(),
                wait_duration_ms: 0,
                lock_type: "Mutation".into(),
                object_name: Some(format!("{}.{}", cell_text(r.get(1)), cell_text(r.get(2)))),
            });
        }
        if !locks.is_empty() {
            locks_note = None;
        }
    }

    let mut slow_queries = Vec::new();
    let mut slow_queries_note = None;
    let qlog_sql = format!(
        "SELECT query, current_database, query_duration_ms, read_rows \
         FROM system.query_log \
         WHERE type = 'QueryFinish' \
         ORDER BY query_duration_ms DESC LIMIT {limit}"
    );
    match handle.query_json_compact(&qlog_sql, None, None, true).await {
        Ok((_, rows, _)) => {
            for r in rows {
                let ms = cell_f64(r.get(2));
                slow_queries.push(SlowQueryEntry {
                    digest: cell_text(r.first()),
                    database: Some(cell_text(r.get(1))).filter(|s| !s.is_empty()),
                    calls: 1,
                    total_time_ms: ms,
                    avg_time_ms: ms,
                    max_time_ms: Some(ms),
                    rows_examined: Some(cell_u64(r.get(3))),
                });
            }
        }
        Err(_) => {
            slow_queries_note = Some(
                "system.query_log is disabled or inaccessible on this ClickHouse server.".into(),
            );
        }
    }
    Ok(ServerDiagnosticsReport {
        locks,
        slow_queries,
        locks_note,
        slow_queries_note,
    })
}

async fn collect_mssql_metrics(
    handle: &MssqlHandle,
) -> Result<ServerMetricsSnapshot, AppError> {
    let sql = "SELECT \
        DATEDIFF(SECOND, sqlserver_start_time, GETDATE()), \
        (SELECT COUNT(*) FROM sys.dm_exec_requests WHERE session_id > 50), \
        (SELECT COUNT(*) FROM sys.dm_exec_sessions WHERE is_user_process = 1), \
        (SELECT TOP (1) cntr_value FROM sys.dm_os_performance_counters WHERE object_name LIKE '%SQL Statistics%' AND counter_name = 'Batch Requests/sec'), \
        (SELECT TOP (1) cntr_value * 1024 FROM sys.dm_os_performance_counters WHERE object_name LIKE '%Memory Manager%' AND counter_name = 'Total Server Memory (KB)'), \
        (SELECT TOP (1) cntr_value FROM sys.dm_os_performance_counters WHERE object_name LIKE '%Buffer Manager%' AND counter_name = 'Buffer cache hit ratio'), \
        (SELECT TOP (1) cntr_value FROM sys.dm_os_performance_counters WHERE object_name LIKE '%Buffer Manager%' AND counter_name = 'Buffer cache hit ratio base') \
        FROM sys.dm_os_sys_info";
    let res = mssql::execute_statements(handle, true, None, &[sql.to_string()], Some(1), |_| {}).await?;
    let row = res
        .first()
        .and_then(|r| r.rows.first())
        .ok_or_else(|| AppError::Driver("SQL Server metrics returned no rows".into()))?;
    let uptime = cell_u64(row.first());
    let active = cell_u64(row.get(1));
    let total = cell_u64(row.get(2));
    let batch_reqs = cell_u64(row.get(3));
    let mem_bytes = cell_u64(row.get(4));
    let hit = cell_u64(row.get(5));
    let base = cell_u64(row.get(6));
    let ratio = if base > 0 {
        Some(((hit as f64 / base as f64) * 100.0).clamp(0.0, 100.0))
    } else {
        None
    };

    Ok(ServerMetricsSnapshot {
        timestamp_ms: now_ms(),
        engine: "mssql".into(),
        uptime_secs: Some(uptime),
        connections_active: active,
        connections_total: total,
        connections_max: None,
        queries_total: Some(batch_reqs),
        instant_ops_per_sec: None,
        memory_used_bytes: if mem_bytes > 0 { Some(mem_bytes) } else { None },
        cache_hit_ratio: ratio,
        bytes_in_total: None,
        bytes_out_total: None,
        extra_kpis: Vec::new(),
    })
}

async fn collect_mssql_diagnostics(
    handle: &MssqlHandle,
    limit: usize,
) -> Result<ServerDiagnosticsReport, AppError> {
    let lock_sql = format!(
        "SELECT TOP ({limit}) \
            CAST(r.session_id AS NVARCHAR(20)), COALESCE(ws.login_name, N''), COALESCE(wt.text, N''), \
            CAST(r.blocking_session_id AS NVARCHAR(20)), COALESCE(bs.login_name, N''), COALESCE(bt.text, N''), \
            r.wait_time, COALESCE(r.wait_type, N'LOCK') \
         FROM sys.dm_exec_requests r \
         LEFT JOIN sys.dm_exec_sessions ws ON ws.session_id = r.session_id \
         LEFT JOIN sys.dm_exec_sessions bs ON bs.session_id = r.blocking_session_id \
         LEFT JOIN sys.dm_exec_connections bc ON bc.session_id = r.blocking_session_id \
         OUTER APPLY sys.dm_exec_sql_text(r.sql_handle) wt \
         OUTER APPLY sys.dm_exec_sql_text(bc.most_recent_sql_handle) bt \
         WHERE r.blocking_session_id > 0"
    );
    let mut locks = Vec::new();
    let mut locks_note = None;
    match mssql::execute_statements(handle, true, None, &[lock_sql], Some(limit), |_| {}).await {
        Ok(res) => {
            if let Some(rs) = res.first() {
                for r in &rs.rows {
                    locks.push(LockWaitInfo {
                        waiting_pid: cell_text(r.first()),
                        waiting_user: cell_text(r.get(1)),
                        waiting_query: cell_text(r.get(2)),
                        blocking_pid: cell_text(r.get(3)),
                        blocking_user: cell_text(r.get(4)),
                        blocking_query: cell_text(r.get(5)),
                        wait_duration_ms: cell_u64(r.get(6)),
                        lock_type: cell_text(r.get(7)),
                        object_name: None,
                    });
                }
            }
        }
        Err(e) => {
            locks_note = Some(format!("Unable to query sys.dm_exec_requests: {e}"));
        }
    }

    let slow_sql = format!(
        "SELECT TOP ({limit}) \
            COALESCE(st.text, N''), COALESCE(DB_NAME(st.dbid), N''), \
            qs.execution_count, qs.total_elapsed_time / 1000.0, \
            (qs.total_elapsed_time / NULLIF(qs.execution_count, 0)) / 1000.0, \
            qs.max_elapsed_time / 1000.0, qs.total_logical_reads \
         FROM sys.dm_exec_query_stats qs \
         CROSS APPLY sys.dm_exec_sql_text(qs.sql_handle) st \
         ORDER BY qs.total_elapsed_time DESC"
    );
    let mut slow_queries = Vec::new();
    let mut slow_queries_note = None;
    match mssql::execute_statements(handle, true, None, &[slow_sql], Some(limit), |_| {}).await {
        Ok(res) => {
            if let Some(rs) = res.first() {
                for r in &rs.rows {
                    let db = cell_text(r.get(1));
                    slow_queries.push(SlowQueryEntry {
                        digest: cell_text(r.first()),
                        database: if db.is_empty() { None } else { Some(db) },
                        calls: cell_u64(r.get(2)),
                        total_time_ms: cell_f64(r.get(3)),
                        avg_time_ms: cell_f64(r.get(4)),
                        max_time_ms: Some(cell_f64(r.get(5))),
                        rows_examined: Some(cell_u64(r.get(6))),
                    });
                }
            }
        }
        Err(e) => {
            slow_queries_note = Some(format!("Unable to query sys.dm_exec_query_stats: {e}"));
        }
    }

    Ok(ServerDiagnosticsReport {
        locks,
        slow_queries,
        locks_note,
        slow_queries_note,
    })
}

async fn collect_mongo_diagnostics(
    handle: &MongoHandle,
    limit: usize,
) -> Result<ServerDiagnosticsReport, AppError> {
    let resp = mongo::run_command(
        handle,
        true,
        "admin",
        r#"{"currentOp": 1, "active": true}"#,
        true,
    )
    .await?;
    let parsed: JsonValue = serde_json::from_str(&resp.result_json)
        .map_err(|e| AppError::Driver(format!("Invalid currentOp JSON: {e}")))?;
    let ops = parsed
        .get("inprog")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut locks = Vec::new();
    let mut slow = Vec::new();
    for op in ops {
        let opid = op
            .get("opid")
            .map(|v| v.to_string())
            .unwrap_or_default();
        let waiting = op
            .get("waitingForLock")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let micro = json_as_u64(op.get("microsecs_running")).unwrap_or(0);
        let ms = micro as f64 / 1000.0;
        let ns = op.get("ns").and_then(|v| v.as_str()).map(ToOwned::to_owned);
        let cmd_str = op
            .get("command")
            .map(|v| v.to_string())
            .unwrap_or_else(|| op.get("op").and_then(|v| v.as_str()).unwrap_or("").to_string());

        if waiting {
            locks.push(LockWaitInfo {
                waiting_pid: opid,
                waiting_user: op
                    .get("client")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                waiting_query: cmd_str.clone(),
                blocking_pid: "?".into(),
                blocking_user: String::new(),
                blocking_query: String::new(),
                wait_duration_ms: micro / 1000,
                lock_type: "MongoLock".into(),
                object_name: ns.clone(),
            });
        }
        if !cmd_str.is_empty() {
            slow.push(SlowQueryEntry {
                digest: cmd_str,
                database: ns,
                calls: 1,
                total_time_ms: ms,
                avg_time_ms: ms,
                max_time_ms: Some(ms),
                rows_examined: None,
            });
        }
    }
    slow.sort_by(|a, b| b.total_time_ms.total_cmp(&a.total_time_ms));
    slow.truncate(limit);

    Ok(ServerDiagnosticsReport {
        locks,
        slow_queries: slow,
        locks_note: None,
        slow_queries_note: Some("Showing active MongoDB operations ordered by runtime (currentOp).".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn compute_hit_ratio_handles_zero_and_clamps() {
        assert_eq!(compute_hit_ratio(0, 0, false), None);
        assert_eq!(compute_hit_ratio(0, 5, true), None);
        assert!((compute_hit_ratio(90, 10, false).unwrap() - 90.0).abs() < 0.001);
        assert!((compute_hit_ratio(100, 2, true).unwrap() - 98.0).abs() < 0.001);
        assert_eq!(compute_hit_ratio(5, 100, true), Some(0.0));
    }

    #[test]
    fn parse_mysql_redis_and_mongo_snapshots() {
        let mut status = HashMap::new();
        status.insert("Uptime".into(), "3600".into());
        status.insert("Threads_running".into(), "4".into());
        status.insert("Threads_connected".into(), "12".into());
        status.insert("Questions".into(), "9000".into());
        status.insert("Innodb_buffer_pool_read_requests".into(), "1000".into());
        status.insert("Innodb_buffer_pool_reads".into(), "20".into());
        let mut vars = HashMap::new();
        vars.insert("max_connections".into(), "151".into());
        let m = parse_mysql_status_metrics(&status, &vars, "mysql");
        assert_eq!(m.uptime_secs, Some(3600));
        assert_eq!(m.connections_active, 4);
        assert_eq!(m.connections_max, Some(151));
        assert!((m.cache_hit_ratio.unwrap() - 98.0).abs() < 0.001);

        let mut sections = BTreeMap::new();
        sections.insert("Memory".into(), vec![("used_memory".into(), "1048576".into())]);
        sections.insert("Stats".into(), vec![("keyspace_hits".into(), "80".into()), ("keyspace_misses".into(), "20".into())]);
        let rinfo = RedisServerInfo {
            version: "7.4.0".into(),
            mode: "standalone".into(),
            os: "Linux".into(),
            uptime_secs: 600,
            connected_clients: 5,
            used_memory_human: "1M".into(),
            used_memory_peak_human: "2M".into(),
            total_commands_processed: 5000,
            instantaneous_ops_per_sec: 120,
            role: "master".into(),
            databases: vec![],
            raw_sections: sections,
        };
        let r = parse_redis_metrics(&rinfo);
        assert_eq!(r.memory_used_bytes, Some(1048576));
        assert_eq!(r.instant_ops_per_sec, Some(120.0));
        assert!((r.cache_hit_ratio.unwrap() - 80.0).abs() < 0.001);

        let mongo_json = r#"{"version":"8.0","uptime":123,"connections":{"current":6,"active":2,"available":994},"opcounters":{"query":40,"insert":10},"mem":{"resident":128},"network":{"bytesIn":2048,"bytesOut":4096}}"#;
        let mg = parse_mongo_server_status(mongo_json).unwrap();
        assert_eq!(mg.connections_total, 6);
        assert_eq!(mg.connections_max, Some(1000));
        assert_eq!(mg.queries_total, Some(50));
        assert_eq!(mg.memory_used_bytes, Some(128 * 1024 * 1024));
    }
}
