use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use mysql_async::prelude::Queryable;
use mysql_async::Pool;
use tokio::sync::{Mutex, RwLock};

use crate::driver::clickhouse::{self, ClickHouseHandle};
use crate::driver::mongo::{self, MongoHandle};
use crate::driver::mssql::{self, MssqlHandle};
use crate::driver::postgres::{self, PostgresHandle};
use crate::driver::redis::{self, RedisHandle};
use crate::driver::sqlite::{self, SqliteHandle};
use crate::driver::tunnel::{self, TunnelHandle};
use crate::driver::{mysql, ConnectionConfig, DbType, PingResult};
use crate::error::AppError;

#[derive(Clone)]
pub enum DriverBackend {
    Mysql(Pool),
    Postgres(PostgresHandle),
    Sqlite(SqliteHandle),
    Redis(RedisHandle),
    ClickHouse(ClickHouseHandle),
    Mssql(MssqlHandle),
    Mongo(MongoHandle),
}

#[derive(Clone)]
pub struct ActiveConnection {
    pub backend: DriverBackend,
    pub read_only: bool,
    pub db_type: DbType,
    pub(crate) config: Arc<ConnectionConfig>,
    pub(crate) local_port: Option<u16>,
    pub(crate) tunnel: Option<Arc<Mutex<Option<TunnelHandle>>>>,
}

impl ActiveConnection {
    pub async fn close(&self) {
        match &self.backend {
            DriverBackend::Mysql(pool) => {
                let _ = pool.clone().disconnect().await;
            }
            DriverBackend::Postgres(handle) => {
                handle.disconnect_all().await;
            }
            DriverBackend::Sqlite(_) => {
                // Dropped when ActiveConnection goes out of scope.
            }
            DriverBackend::Redis(handle) => {
                handle.disconnect().await;
            }
            DriverBackend::ClickHouse(_) => {
                // Stateless HTTP/HTTPS client; no persistent pool to drain.
            }
            DriverBackend::Mssql(handle) => {
                handle.disconnect_all().await;
            }
            DriverBackend::Mongo(handle) => {
                handle.disconnect_all().await;
            }
        }
        if let Some(t_arc) = &self.tunnel {
            if let Some(t) = t_arc.lock().await.take() {
                t.shutdown().await;
            }
        }
    }
}

#[derive(Clone)]
pub enum CancelHandle {
    Mysql {
        config: Arc<ConnectionConfig>,
        local_port: Option<u16>,
        thread_id: u32,
    },
    Postgres {
        cancel_token: tokio_postgres::CancelToken,
        config: Arc<ConnectionConfig>,
        local_port: Option<u16>,
    },
    ClickHouse {
        handle: ClickHouseHandle,
        query_id_prefix: String,
    },
    Mssql {
        handle: MssqlHandle,
        spid: i32,
    },
}

#[derive(Clone, Default)]
pub struct ConnectionManager {
    connections: Arc<RwLock<HashMap<String, ActiveConnection>>>,
    running_queries: Arc<RwLock<HashMap<String, CancelHandle>>>,
}

impl ConnectionManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn connect(&self, config: &ConnectionConfig) -> Result<PingResult, AppError> {
        let tunnel_handle = if config.db_type == DbType::Sqlite {
            None
        } else {
            tunnel::start_forwarder(config).await?
        };
        let local_port = tunnel_handle.as_ref().map(|h| h.local_port);
        let timeout_dur = Duration::from_secs(config.options.connect_timeout_secs.clamp(2, 120));

        let connect_res: Result<(DriverBackend, PingResult), AppError> = match config.db_type {
            DbType::Mysql | DbType::Mariadb => {
                let pool = match mysql::create_pool(config, 4, local_port) {
                    Ok(p) => p,
                    Err(err) => {
                        if let Some(t) = tunnel_handle {
                            t.shutdown().await;
                        }
                        return Err(err);
                    }
                };
                let ping_res = match tokio::time::timeout(timeout_dur, mysql::ping_pool(&pool)).await
                {
                    Ok(res) => res,
                    Err(_) => Err(AppError::Driver(format!(
                        "Connection timed out after {}s",
                        timeout_dur.as_secs()
                    ))),
                };
                match ping_res {
                    Ok(p) => Ok((DriverBackend::Mysql(pool), p)),
                    Err(err) => {
                        let _ = pool.disconnect().await;
                        Err(err)
                    }
                }
            }
            DbType::Postgres => {
                let res =
                    tokio::time::timeout(timeout_dur, postgres::connect(config, local_port)).await;
                match res {
                    Ok(Ok((handle, ping))) => Ok((DriverBackend::Postgres(handle), ping)),
                    Ok(Err(err)) => Err(err),
                    Err(_) => Err(AppError::Driver(format!(
                        "Connection timed out after {}s",
                        timeout_dur.as_secs()
                    ))),
                }
            }
            DbType::Sqlite => {
                let (handle, ping) = sqlite::open_connection(config).await?;
                Ok((DriverBackend::Sqlite(handle), ping))
            }
            DbType::Redis => {
                let res = tokio::time::timeout(timeout_dur, redis::connect(config, local_port)).await;
                match res {
                    Ok(Ok((handle, ping))) => Ok((DriverBackend::Redis(handle), ping)),
                    Ok(Err(err)) => Err(err),
                    Err(_) => Err(AppError::Driver(format!(
                        "Connection timed out after {}s",
                        timeout_dur.as_secs()
                    ))),
                }
            }
            DbType::Clickhouse => {
                let res =
                    tokio::time::timeout(timeout_dur, clickhouse::connect(config, local_port)).await;
                match res {
                    Ok(Ok((handle, ping))) => Ok((DriverBackend::ClickHouse(handle), ping)),
                    Ok(Err(err)) => Err(err),
                    Err(_) => Err(AppError::Driver(format!(
                        "Connection timed out after {}s",
                        timeout_dur.as_secs()
                    ))),
                }
            }
            DbType::Mssql => {
                let res =
                    tokio::time::timeout(timeout_dur, mssql::connect(config, local_port)).await;
                match res {
                    Ok(Ok((handle, ping))) => Ok((DriverBackend::Mssql(handle), ping)),
                    Ok(Err(err)) => Err(err),
                    Err(_) => Err(AppError::Driver(format!(
                        "Connection timed out after {}s",
                        timeout_dur.as_secs()
                    ))),
                }
            }
            DbType::Mongo => {
                let res =
                    tokio::time::timeout(timeout_dur, mongo::connect(config, local_port)).await;
                match res {
                    Ok(Ok((handle, ping))) => Ok((DriverBackend::Mongo(handle), ping)),
                    Ok(Err(err)) => Err(err),
                    Err(_) => Err(AppError::Driver(format!(
                        "Connection timed out after {}s",
                        timeout_dur.as_secs()
                    ))),
                }
            }
        };

        let (backend, ping) = match connect_res {
            Ok(ok) => ok,
            Err(err) => {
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
            let mut guard = self.connections.write().await;
            guard.insert(
                config.id.clone(),
                ActiveConnection {
                    backend,
                    read_only: config.read_only,
                    db_type: config.db_type,
                    config: Arc::new(config.clone()),
                    local_port,
                    tunnel,
                },
            )
        };
        if let Some(prev) = old {
            prev.close().await;
        }

        Ok(ping)
    }

    pub async fn disconnect(&self, connection_id: &str) {
        let removed = {
            let mut guard = self.connections.write().await;
            guard.remove(connection_id)
        };
        if let Some(active) = removed {
            active.close().await;
        }
    }

    pub async fn get_connection(&self, connection_id: &str) -> Option<ActiveConnection> {
        let guard = self.connections.read().await;
        guard.get(connection_id).cloned()
    }

    /// Closes all active connections and clears running query handles (used on manual vault lock).
    pub async fn disconnect_all(&self) {
        let conns: Vec<ActiveConnection> = {
            let mut guard = self.connections.write().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        {
            let mut rq = self.running_queries.write().await;
            rq.clear();
        }
        for active in conns {
            active.close().await;
        }
    }

    pub async fn register_running_query(&self, query_id: String, handle: CancelHandle) {
        let mut guard = self.running_queries.write().await;
        guard.insert(query_id, handle);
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

        match running {
            CancelHandle::Mysql {
                config,
                local_port,
                thread_id,
            } => {
                // Open a dedicated 1-shot cancel connection so cancelling works even when
                // all 4 connections in the main pool are busy running slow queries.
                let pool = mysql::create_pool(&config, 1, local_port)?;
                let cancel_fut = async {
                    let mut conn = pool.get_conn().await.map_err(|e| {
                        AppError::Driver(format!("Failed to open cancel connection: {e}"))
                    })?;
                    let kill_sql = format!("KILL QUERY {thread_id}");
                    conn.query_drop(kill_sql)
                        .await
                        .map_err(|e| AppError::Driver(format!("Failed to cancel query: {e}")))
                };
                let res = tokio::time::timeout(Duration::from_secs(5), cancel_fut)
                    .await
                    .map_err(|_| AppError::Driver("Query cancellation timed out after 5s".into()))?;
                let _ = pool.disconnect().await;
                res?;
                Ok(true)
            }
            CancelHandle::Postgres {
                cancel_token,
                config,
                local_port,
            } => {
                postgres::cancel_with_token(&cancel_token, &config, local_port).await?;
                Ok(true)
            }
            CancelHandle::ClickHouse {
                handle,
                query_id_prefix,
            } => {
                clickhouse::cancel_query_by_prefix(&handle, &query_id_prefix).await?;
                Ok(true)
            }
            CancelHandle::Mssql { handle, spid } => {
                mssql::kill_session(&handle, false, &spid.to_string()).await?;
                Ok(true)
            }
        }
    }
}
