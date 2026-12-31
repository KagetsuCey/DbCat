use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use mysql_async::prelude::Queryable;
use mysql_async::Pool;
use tokio::sync::{Mutex, RwLock};

use crate::driver::mysql;
use crate::driver::tunnel::{self, TunnelHandle};
use crate::driver::{ConnectionConfig, DbType, PingResult};
use crate::error::AppError;

#[derive(Clone)]
pub struct ActivePool {
    pub pool: Pool,
    pub read_only: bool,
    #[allow(dead_code)]
    pub db_type: DbType,
    tunnel: Option<Arc<Mutex<Option<TunnelHandle>>>>,
}

#[derive(Clone)]
struct RunningQuery {
    connection_id: String,
    thread_id: u32,
}

#[derive(Clone, Default)]
pub struct ConnectionManager {
    pools: Arc<RwLock<HashMap<String, ActivePool>>>,
    running_queries: Arc<RwLock<HashMap<String, RunningQuery>>>,
}

impl ConnectionManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn connect(&self, config: &ConnectionConfig) -> Result<PingResult, AppError> {
        let tunnel_handle = tunnel::start_forwarder(config).await?;
        let local_port = tunnel_handle.as_ref().map(|h| h.local_port);

        let pool = match mysql::create_pool(config, 4, local_port) {
            Ok(p) => p,
            Err(err) => {
                if let Some(t) = tunnel_handle {
                    t.shutdown().await;
                }
                return Err(err);
            }
        };

        let timeout_dur = Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));
        let ping_res = match tokio::time::timeout(timeout_dur, mysql::ping_pool(&pool)).await {
            Ok(res) => res,
            Err(_) => Err(AppError::Driver(format!(
                "Connection timed out after {}s",
                timeout_dur.as_secs()
            ))),
        };
        let ping = match ping_res {
            Ok(p) => p,
            Err(err) => {
                let _ = pool.disconnect().await;
                if let Some(t) = tunnel_handle {
                    let tunnel_err = t.last_error().await;
                    t.shutdown().await;
                    if let Some(t_err) = tunnel_err {
                        return Err(AppError::Driver(format!("{t_err} (underlying: {err})")));
                    }
                }
                return Err(err);
            }
        };

        let tunnel = tunnel_handle.map(|h| Arc::new(Mutex::new(Some(h))));

        let old = {
            let mut guard = self.pools.write().await;
            guard.insert(
                config.id.clone(),
                ActivePool {
                    pool,
                    read_only: config.read_only,
                    db_type: config.db_type,
                    tunnel,
                },
            )
        };
        if let Some(prev) = old {
            let _ = prev.pool.disconnect().await;
            if let Some(t_arc) = prev.tunnel {
                if let Some(t) = t_arc.lock().await.take() {
                    t.shutdown().await;
                }
            }
        }

        Ok(ping)
    }

    pub async fn disconnect(&self, connection_id: &str) {
        let removed = {
            let mut guard = self.pools.write().await;
            guard.remove(connection_id)
        };
        if let Some(active) = removed {
            let _ = active.pool.disconnect().await;
            if let Some(t_arc) = active.tunnel {
                if let Some(t) = t_arc.lock().await.take() {
                    t.shutdown().await;
                }
            }
        }
    }

    pub async fn get_pool(&self, connection_id: &str) -> Option<ActivePool> {
        let guard = self.pools.read().await;
        guard.get(connection_id).cloned()
    }

    pub async fn register_running_query(
        &self,
        query_id: String,
        connection_id: String,
        thread_id: u32,
    ) {
        let mut guard = self.running_queries.write().await;
        guard.insert(
            query_id,
            RunningQuery {
                connection_id,
                thread_id,
            },
        );
    }

    pub async fn unregister_running_query(&self, query_id: &str) {
        let mut guard = self.running_queries.write().await;
        guard.remove(query_id);
    }

    pub async fn cancel_query(&self, query_id: &str) -> Result<bool, AppError> {
        let running = {
            let guard = self.running_queries.read().await;
            guard.get(query_id).cloned()
        };
        let Some(running) = running else {
            return Ok(false);
        };

        let active = self
            .get_pool(&running.connection_id)
            .await
            .ok_or_else(|| AppError::NotFound("Connection is no longer active".into()))?;

        let mut conn = active
            .pool
            .get_conn()
            .await
            .map_err(|e| AppError::Driver(format!("Failed to open cancel connection: {e}")))?;

        let kill_sql = format!("KILL QUERY {}", running.thread_id);
        conn.query_drop(kill_sql)
            .await
            .map_err(|e| AppError::Driver(format!("Failed to cancel query: {e}")))?;

        Ok(true)
    }
}
