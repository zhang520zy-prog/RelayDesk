//! 代理功能数据访问层
//!
//! 处理代理配置、Provider健康状态和使用统计的数据库操作

use std::str::FromStr;

use crate::error::AppError;
use crate::proxy::types::*;
use rust_decimal::Decimal;

use super::super::{lock_conn, Database};

pub(crate) const PRICING_SOURCE_RESPONSE: &str = "response";
pub(crate) const PRICING_SOURCE_REQUEST: &str = "request";

/// 本地时区当天零点的 epoch 秒（"今日次数"切分边界，S1-7）。
pub(crate) fn local_day_start_epoch() -> i64 {
    use chrono::TimeZone;
    let today = chrono::Local::now().date_naive();
    let midnight = today.and_hms_opt(0, 0, 0).unwrap_or_default();
    chrono::Local
        .from_local_datetime(&midnight)
        .single()
        .unwrap_or_default()
        .timestamp()
}

/// 单条代理请求日志（路由实况回放用，字段是 proxy_request_logs 列子集）
#[derive(Debug, Clone)]
pub struct RecentRequestLog {
    pub request_id: String,
    pub provider_id: String,
    /// 客户端请求的模型名
    pub request_model: Option<String>,
    /// 实际发往上游的模型名
    pub upstream_model: Option<String>,
    pub status_code: i64,
    pub error_message: Option<String>,
    pub duration_ms: Option<i64>,
    pub created_at: i64,
    /// §3.6 T5：命中的分组规则/同轮沿用说明（历史行 None）
    pub route_why: Option<String>,
    /// U10：实际发出的推理强度（历史行 None）
    pub reasoning_effort: Option<String>,
}

pub(crate) fn validate_cost_multiplier(value: &str) -> Result<Decimal, AppError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(AppError::localized(
            "error.multiplierEmpty",
            "倍率不能为空",
            "Multiplier cannot be empty",
        ));
    }
    let parsed = Decimal::from_str(trimmed).map_err(|e| {
        AppError::localized(
            "error.invalidMultiplier",
            format!("无效倍率: {value} - {e}"),
            format!("Invalid multiplier: {value} - {e}"),
        )
    })?;
    if parsed < Decimal::ZERO {
        return Err(AppError::localized(
            "error.invalidMultiplier",
            format!("无效倍率: {value} - 倍率不能为负数"),
            format!("Invalid multiplier: {value} - multiplier cannot be negative"),
        ));
    }
    Ok(parsed)
}

pub(crate) fn validate_pricing_source(value: &str) -> Result<&str, AppError> {
    let trimmed = value.trim();
    if trimmed == PRICING_SOURCE_RESPONSE || trimmed == PRICING_SOURCE_REQUEST {
        Ok(trimmed)
    } else {
        Err(AppError::localized(
            "error.invalidPricingMode",
            format!("无效计费模式: {value}"),
            format!("Invalid pricing mode: {value}"),
        ))
    }
}

impl Database {
    // ==================== Global Proxy Config ====================

    /// 获取全局代理配置（统一字段）
    ///
    /// 从 claude 行读取（三行镜像一致）
    pub async fn get_global_proxy_config(&self) -> Result<GlobalProxyConfig, AppError> {
        // 使用 block 限制 conn 的作用域，避免跨 await 持有锁
        let result = {
            let conn = lock_conn!(self.conn);
            conn.query_row(
                "SELECT proxy_enabled, listen_address, listen_port, enable_logging
                 FROM proxy_config WHERE app_type = 'claude'",
                [],
                |row| {
                    Ok(GlobalProxyConfig {
                        proxy_enabled: row.get::<_, i32>(0)? != 0,
                        listen_address: row.get(1)?,
                        listen_port: row.get::<_, i32>(2)? as u16,
                        enable_logging: row.get::<_, i32>(3)? != 0,
                    })
                },
            )
        };
        // conn 已在 block 结束时释放

        match result {
            Ok(config) => Ok(config),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                // 如果不存在，创建默认配置
                self.init_proxy_config_rows().await?;
                Ok(GlobalProxyConfig {
                    proxy_enabled: false,
                    listen_address: "127.0.0.1".to_string(),
                    listen_port: 15721,
                    enable_logging: true,
                })
            }
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 更新全局代理配置（镜像写三行）
    pub async fn update_global_proxy_config(
        &self,
        config: GlobalProxyConfig,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "UPDATE proxy_config SET
                proxy_enabled = ?1,
                listen_address = ?2,
                listen_port = ?3,
                enable_logging = ?4,
                updated_at = datetime('now')",
            rusqlite::params![
                if config.proxy_enabled { 1 } else { 0 },
                config.listen_address,
                config.listen_port as i32,
                if config.enable_logging { 1 } else { 0 },
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 获取默认成本倍率
    pub async fn get_default_cost_multiplier(&self, app_type: &str) -> Result<String, AppError> {
        let result = {
            let conn = lock_conn!(self.conn);
            conn.query_row(
                "SELECT default_cost_multiplier FROM proxy_config WHERE app_type = ?1",
                [app_type],
                |row| row.get(0),
            )
        };

        match result {
            Ok(value) => Ok(value),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                self.init_proxy_config_rows().await?;
                Ok("1".to_string())
            }
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 设置默认成本倍率
    pub async fn set_default_cost_multiplier(
        &self,
        app_type: &str,
        value: &str,
    ) -> Result<(), AppError> {
        validate_cost_multiplier(value)?;
        let trimmed = value.trim();

        // 确保行存在
        self.ensure_proxy_config_row_exists(app_type)?;

        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE proxy_config SET
                default_cost_multiplier = ?2,
                updated_at = datetime('now')
             WHERE app_type = ?1",
            rusqlite::params![app_type, trimmed],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 获取计费模式来源
    pub async fn get_pricing_model_source(&self, app_type: &str) -> Result<String, AppError> {
        let result = {
            let conn = lock_conn!(self.conn);
            conn.query_row(
                "SELECT pricing_model_source FROM proxy_config WHERE app_type = ?1",
                [app_type],
                |row| row.get(0),
            )
        };

        match result {
            Ok(value) => Ok(value),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                self.init_proxy_config_rows().await?;
                Ok(PRICING_SOURCE_RESPONSE.to_string())
            }
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 设置计费模式来源
    pub async fn set_pricing_model_source(
        &self,
        app_type: &str,
        value: &str,
    ) -> Result<(), AppError> {
        let trimmed = validate_pricing_source(value)?;

        // 确保行存在
        self.ensure_proxy_config_row_exists(app_type)?;

        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE proxy_config SET
                pricing_model_source = ?2,
                updated_at = datetime('now')
             WHERE app_type = ?1",
            rusqlite::params![app_type, trimmed],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 各供应商当天（本地日期）请求数，供 usage 路由策略排序
    /// S1-7：按本地零点切分——UTC 零点在日本时间 09:00 会把"今天上午"
    /// 的请求算进"昨天"。
    pub fn get_provider_request_counts_today(
        &self,
        app_type: &str,
    ) -> Result<std::collections::HashMap<String, i64>, AppError> {
        let conn = lock_conn!(self.conn);
        let today_start = local_day_start_epoch();
        let mut stmt = conn
            .prepare(
                "SELECT provider_id, COUNT(*) FROM proxy_request_logs
                 WHERE app_type = ?1
                   AND created_at >= ?2
                 GROUP BY provider_id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params![app_type, today_start], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut map = std::collections::HashMap::new();
        for row in rows {
            let (k, v) = row.map_err(|e| AppError::Database(e.to_string()))?;
            map.insert(k, v);
        }
        Ok(map)
    }

    /// 各线路最后一次实际处理请求的 created_at（路由实况"最近使用"标识）
    pub fn get_provider_last_used(
        &self,
        app_type: &str,
    ) -> Result<std::collections::HashMap<String, i64>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT provider_id, MAX(created_at) FROM proxy_request_logs
                 WHERE app_type = ?1 GROUP BY provider_id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([app_type], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut map = std::collections::HashMap::new();
        for row in rows {
            let (k, v) = row.map_err(|e| AppError::Database(e.to_string()))?;
            map.insert(k, v);
        }
        Ok(map)
    }

    /// 最近 N 条代理请求日志（路由实况回放：客户端模型→服务线路→状态/耗时）。
    /// 只含代理实流（data_source='proxy'），按 created_at 倒序。
    pub fn get_recent_request_logs(
        &self,
        app_type: &str,
        limit: i64,
    ) -> Result<Vec<crate::database::RecentRequestLog>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT request_id, provider_id, request_model, model, status_code,
                        error_message, duration_ms, created_at, route_why,
                        reasoning_effort
                 FROM proxy_request_logs
                 WHERE app_type = ?1 AND data_source = 'proxy'
                 ORDER BY created_at DESC, rowid DESC LIMIT ?2",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params![app_type, limit], |row| {
                Ok(crate::database::RecentRequestLog {
                    request_id: row.get(0)?,
                    provider_id: row.get(1)?,
                    request_model: row.get(2)?,
                    upstream_model: row.get(3)?,
                    status_code: row.get(4)?,
                    error_message: row.get(5)?,
                    duration_ms: row.get(6)?,
                    created_at: row.get(7)?,
                    route_why: row.get(8)?,
                    reasoning_effort: row.get(9)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    /// 获取应用级代理配置
    pub async fn get_proxy_config_for_app(
        &self,
        app_type: &str,
    ) -> Result<AppProxyConfig, AppError> {
        // 使用 block 限制 conn 的作用域，避免跨 await 持有锁
        let app_type_owned = app_type.to_string();
        let result = {
            let conn = lock_conn!(self.conn);
            conn.query_row(
                "SELECT app_type, enabled, auto_failover_enabled,
                        max_retries, streaming_first_byte_timeout, streaming_idle_timeout, non_streaming_timeout,
                        circuit_failure_threshold, circuit_success_threshold, circuit_timeout_seconds,
                        circuit_error_rate_threshold, circuit_min_requests
                 FROM proxy_config WHERE app_type = ?1",
                [app_type],
                |row| {
                    Ok(AppProxyConfig {
                        app_type: row.get(0)?,
                        enabled: row.get::<_, i32>(1)? != 0,
                        auto_failover_enabled: row.get::<_, i32>(2)? != 0,
                        max_retries: row.get::<_, i32>(3)? as u32,
                        streaming_first_byte_timeout: row.get::<_, i32>(4)? as u32,
                        streaming_idle_timeout: row.get::<_, i32>(5)? as u32,
                        non_streaming_timeout: row.get::<_, i32>(6)? as u32,
                        circuit_failure_threshold: row.get::<_, i32>(7)? as u32,
                        circuit_success_threshold: row.get::<_, i32>(8)? as u32,
                        circuit_timeout_seconds: row.get::<_, i32>(9)? as u32,
                        circuit_error_rate_threshold: row.get(10)?,
                        circuit_min_requests: row.get::<_, i32>(11)? as u32,
                    })
                },
            )
        };
        // conn 已在 block 结束时释放

        match result {
            Ok(config) => Ok(config),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                // 如果不存在，创建默认配置
                self.init_proxy_config_rows().await?;
                let d = crate::proxy::defaults::app_proxy_defaults(&app_type_owned);
                Ok(AppProxyConfig {
                    app_type: app_type_owned,
                    enabled: false,
                    auto_failover_enabled: false,
                    max_retries: d.max_retries as u32,
                    streaming_first_byte_timeout: d.first_byte_timeout as u32,
                    streaming_idle_timeout: d.idle_timeout as u32,
                    non_streaming_timeout: d.non_streaming_timeout as u32,
                    circuit_failure_threshold: d.circuit_failure_threshold as u32,
                    circuit_success_threshold: d.circuit_success_threshold as u32,
                    circuit_timeout_seconds: d.circuit_timeout_seconds as u32,
                    circuit_error_rate_threshold: d.circuit_error_rate_threshold,
                    circuit_min_requests: d.circuit_min_requests as u32,
                })
            }
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 更新应用级代理配置
    pub async fn update_proxy_config_for_app(
        &self,
        config: AppProxyConfig,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "UPDATE proxy_config SET
                enabled = ?2,
                auto_failover_enabled = ?3,
                max_retries = ?4,
                streaming_first_byte_timeout = ?5,
                streaming_idle_timeout = ?6,
                non_streaming_timeout = ?7,
                circuit_failure_threshold = ?8,
                circuit_success_threshold = ?9,
                circuit_timeout_seconds = ?10,
                circuit_error_rate_threshold = ?11,
                circuit_min_requests = ?12,
                updated_at = datetime('now')
             WHERE app_type = ?1",
            rusqlite::params![
                config.app_type,
                if config.enabled { 1 } else { 0 },
                if config.auto_failover_enabled { 1 } else { 0 },
                config.max_retries as i32,
                config.streaming_first_byte_timeout as i32,
                config.streaming_idle_timeout as i32,
                config.non_streaming_timeout as i32,
                config.circuit_failure_threshold as i32,
                config.circuit_success_threshold as i32,
                config.circuit_timeout_seconds as i32,
                config.circuit_error_rate_threshold,
                config.circuit_min_requests as i32,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 确保指定 app_type 的 proxy_config 行存在（同步版本，用于 set_* 函数）
    ///
    /// 使用与 schema.rs seed 相同的 per-app 默认值
    fn ensure_proxy_config_row_exists(&self, app_type: &str) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| AppError::Lock(e.to_string()))?;

        // 默认值单一来源：crate::proxy::defaults
        let d = crate::proxy::defaults::app_proxy_defaults(app_type);

        conn.execute(
            "INSERT OR IGNORE INTO proxy_config (
                app_type, max_retries,
                streaming_first_byte_timeout, streaming_idle_timeout, non_streaming_timeout,
                circuit_failure_threshold, circuit_success_threshold, circuit_timeout_seconds,
                circuit_error_rate_threshold, circuit_min_requests
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                app_type,
                d.max_retries,
                d.first_byte_timeout,
                d.idle_timeout,
                d.non_streaming_timeout,
                d.circuit_failure_threshold,
                d.circuit_success_threshold,
                d.circuit_timeout_seconds,
                d.circuit_error_rate_threshold,
                d.circuit_min_requests
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 初始化 proxy_config 各应用行。
    ///
    /// 默认值单一来源：crate::proxy::defaults（与 schema.rs seed 相同）。
    async fn init_proxy_config_rows(&self) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        for app in crate::proxy::defaults::PROXY_APP_TYPES {
            let d = crate::proxy::defaults::app_proxy_defaults(app);
            conn.execute(
                "INSERT OR IGNORE INTO proxy_config (
                    app_type, max_retries,
                    streaming_first_byte_timeout, streaming_idle_timeout, non_streaming_timeout,
                    circuit_failure_threshold, circuit_success_threshold, circuit_timeout_seconds,
                    circuit_error_rate_threshold, circuit_min_requests
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                rusqlite::params![
                    app,
                    d.max_retries,
                    d.first_byte_timeout,
                    d.idle_timeout,
                    d.non_streaming_timeout,
                    d.circuit_failure_threshold,
                    d.circuit_success_threshold,
                    d.circuit_timeout_seconds,
                    d.circuit_error_rate_threshold,
                    d.circuit_min_requests
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }

        Ok(())
    }

    // ==================== Legacy Proxy Config (兼容旧代码) ====================

    /// 获取代理配置（兼容旧接口，返回 claude 行的配置）
    pub async fn get_proxy_config(&self) -> Result<ProxyConfig, AppError> {
        // 使用 block 限制 conn 的作用域，避免跨 await 持有锁
        let result = {
            let conn = lock_conn!(self.conn);
            conn.query_row(
                "SELECT listen_address, listen_port, max_retries,
                        enable_logging,
                        streaming_first_byte_timeout, streaming_idle_timeout, non_streaming_timeout
                 FROM proxy_config WHERE app_type = 'claude'",
                [],
                |row| {
                    Ok(ProxyConfig {
                        listen_address: row.get(0)?,
                        listen_port: row.get::<_, i32>(1)? as u16,
                        max_retries: row.get::<_, i32>(2)? as u8,
                        request_timeout: 600, // 废弃字段，返回默认值
                        enable_logging: row.get::<_, i32>(3)? != 0,
                        live_takeover_active: false, // 废弃字段
                        streaming_first_byte_timeout: row.get::<_, i32>(4).unwrap_or(60) as u64,
                        streaming_idle_timeout: row.get::<_, i32>(5).unwrap_or(120) as u64,
                        non_streaming_timeout: row.get::<_, i32>(6).unwrap_or(600) as u64,
                    })
                },
            )
        };
        // conn 已在 block 结束时释放

        match result {
            Ok(config) => Ok(config),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                // 如果不存在，初始化默认配置
                self.init_proxy_config_rows().await?;
                Ok(ProxyConfig::default())
            }
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 更新代理配置（兼容旧接口，更新所有三行的公共字段）
    pub async fn update_proxy_config(&self, config: ProxyConfig) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        // 更新所有三行的公共字段
        conn.execute(
            "UPDATE proxy_config SET
                listen_address = ?1,
                listen_port = ?2,
                max_retries = ?3,
                enable_logging = ?4,
                streaming_first_byte_timeout = ?5,
                streaming_idle_timeout = ?6,
                non_streaming_timeout = ?7,
                updated_at = datetime('now')",
            rusqlite::params![
                config.listen_address,
                config.listen_port as i32,
                config.max_retries as i32,
                if config.enable_logging { 1 } else { 0 },
                config.streaming_first_byte_timeout as i32,
                config.streaming_idle_timeout as i32,
                config.non_streaming_timeout as i32,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 设置 Live 接管状态（兼容旧版本，更新 enabled 字段）
    pub async fn set_live_takeover_active(&self, _active: bool) -> Result<(), AppError> {
        // 不再使用此字段，由 enabled 字段替代
        // 保留空实现以兼容旧代码
        Ok(())
    }

    /// 检查是否处于 Live 接管模式
    ///
    /// 检查是否有任一 app 的 enabled = true
    pub async fn is_live_takeover_active(&self) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM proxy_config WHERE enabled = 1",
                [],
                |row| row.get(0),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(count > 0)
    }

    /// 同步版本：检查是否有任一 app 的 enabled = true
    ///
    /// 用于 `ProfileService::apply` 等 sync 路径判断是否需要停止代理服务。
    pub fn is_live_takeover_active_sync(&self) -> bool {
        let conn = match self.conn.lock() {
            Ok(c) => c,
            Err(_) => return false,
        };
        conn.query_row(
            "SELECT COUNT(*) FROM proxy_config WHERE enabled = 1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0)
            > 0
    }

    // ==================== Provider Health ====================

    /// 获取Provider健康状态
    pub async fn get_provider_health(
        &self,
        provider_id: &str,
        app_type: &str,
    ) -> Result<ProviderHealth, AppError> {
        let result = {
            let conn = lock_conn!(self.conn);

            conn.query_row(
                "SELECT provider_id, app_type, is_healthy, consecutive_failures,
                        last_success_at, last_failure_at, last_error, updated_at
                 FROM provider_health
                 WHERE provider_id = ?1 AND app_type = ?2",
                rusqlite::params![provider_id, app_type],
                |row| {
                    Ok(ProviderHealth {
                        provider_id: row.get(0)?,
                        app_type: row.get(1)?,
                        is_healthy: row.get::<_, i64>(2)? != 0,
                        consecutive_failures: row.get::<_, i64>(3)? as u32,
                        last_success_at: row.get(4)?,
                        last_failure_at: row.get(5)?,
                        last_error: row.get(6)?,
                        updated_at: row.get(7)?,
                    })
                },
            )
        };

        match result {
            Ok(health) => Ok(health),
            // 缺少记录时视为健康（关闭后清空状态，再次打开时默认正常）
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(ProviderHealth {
                provider_id: provider_id.to_string(),
                app_type: app_type.to_string(),
                is_healthy: true,
                consecutive_failures: 0,
                last_success_at: None,
                last_failure_at: None,
                last_error: None,
                updated_at: chrono::Utc::now().to_rfc3339(),
            }),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 更新Provider健康状态
    ///
    /// 使用默认阈值（5）判断是否健康，建议使用 `update_provider_health_with_threshold` 传入配置的阈值
    pub async fn update_provider_health(
        &self,
        provider_id: &str,
        app_type: &str,
        success: bool,
        error_msg: Option<String>,
    ) -> Result<(), AppError> {
        // 默认阈值与 CircuitBreakerConfig::default() 保持一致
        self.update_provider_health_with_threshold(provider_id, app_type, success, error_msg, 5)
            .await
    }

    /// 更新Provider健康状态（带阈值参数）
    ///
    /// # Arguments
    /// * `failure_threshold` - 连续失败多少次后标记为不健康
    pub async fn update_provider_health_with_threshold(
        &self,
        provider_id: &str,
        app_type: &str,
        success: bool,
        error_msg: Option<String>,
        failure_threshold: u32,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        let now = chrono::Utc::now().to_rfc3339();

        // 先查询当前状态
        let current = conn.query_row(
            "SELECT consecutive_failures FROM provider_health
             WHERE provider_id = ?1 AND app_type = ?2",
            rusqlite::params![provider_id, app_type],
            |row| Ok(row.get::<_, i64>(0)? as u32),
        );

        let (is_healthy, consecutive_failures) = if success {
            // 成功：重置失败计数
            (1, 0)
        } else {
            // 失败：增加失败计数
            let failures = current.unwrap_or(0) + 1;
            // 使用传入的阈值而非硬编码
            let healthy = if failures >= failure_threshold { 0 } else { 1 };
            (healthy, failures)
        };

        let (last_success_at, last_failure_at) = if success {
            (Some(now.clone()), None)
        } else {
            (None, Some(now.clone()))
        };

        // UPSERT
        conn.execute(
            "INSERT OR REPLACE INTO provider_health
             (provider_id, app_type, is_healthy, consecutive_failures,
              last_success_at, last_failure_at, last_error, updated_at)
             VALUES (?1, ?2, ?3, ?4,
                     COALESCE(?5, (SELECT last_success_at FROM provider_health
                                   WHERE provider_id = ?1 AND app_type = ?2)),
                     COALESCE(?6, (SELECT last_failure_at FROM provider_health
                                   WHERE provider_id = ?1 AND app_type = ?2)),
                     ?7, ?8)",
            rusqlite::params![
                provider_id,
                app_type,
                is_healthy,
                consecutive_failures as i64,
                last_success_at,
                last_failure_at,
                error_msg,
                &now,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 重置Provider健康状态
    pub async fn reset_provider_health(
        &self,
        provider_id: &str,
        app_type: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "DELETE FROM provider_health WHERE provider_id = ?1 AND app_type = ?2",
            rusqlite::params![provider_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        log::debug!("Reset health status for provider {provider_id} (app: {app_type})");

        Ok(())
    }

    /// 清空指定应用的健康状态（关闭单个代理时使用）
    pub async fn clear_provider_health_for_app(&self, app_type: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "DELETE FROM provider_health WHERE app_type = ?1",
            [app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        log::debug!("Cleared provider health records for app {app_type}");
        Ok(())
    }

    /// 清空所有Provider健康状态（代理停止时调用）
    pub async fn clear_all_provider_health(&self) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute("DELETE FROM provider_health", [])
            .map_err(|e| AppError::Database(e.to_string()))?;

        log::debug!("Cleared all provider health records");
        Ok(())
    }

    // ==================== Circuit Breaker Config (Legacy Compatibility) ====================

    /// 获取熔断器配置（兼容旧接口，从 claude 行读取）
    ///
    /// 熔断器配置已合并到 proxy_config 表，每 app 独立
    /// 此方法保留用于兼容旧代码，建议使用 get_proxy_config_for_app
    pub async fn get_circuit_breaker_config(
        &self,
    ) -> Result<crate::proxy::circuit_breaker::CircuitBreakerConfig, AppError> {
        // 使用 block 限制 conn 的作用域，避免跨 await 持有锁
        let result = {
            let conn = lock_conn!(self.conn);
            conn.query_row(
                "SELECT circuit_failure_threshold, circuit_success_threshold, circuit_timeout_seconds,
                        circuit_error_rate_threshold, circuit_min_requests
                 FROM proxy_config WHERE app_type = 'claude'",
                [],
                |row| {
                    Ok(crate::proxy::circuit_breaker::CircuitBreakerConfig {
                        failure_threshold: row.get::<_, i32>(0)? as u32,
                        success_threshold: row.get::<_, i32>(1)? as u32,
                        timeout_seconds: row.get::<_, i64>(2)? as u64,
                        error_rate_threshold: row.get(3)?,
                        min_requests: row.get::<_, i32>(4)? as u32,
                    })
                },
            )
        };
        // conn 已在 block 结束时释放

        match result {
            Ok(config) => Ok(config),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                // 如果不存在，初始化默认配置
                self.init_proxy_config_rows().await?;
                Ok(crate::proxy::circuit_breaker::CircuitBreakerConfig::default())
            }
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 更新熔断器配置（兼容旧接口，更新所有三行）
    ///
    /// 熔断器配置已合并到 proxy_config 表
    /// 此方法保留用于兼容旧代码，建议使用 update_proxy_config_for_app
    pub async fn update_circuit_breaker_config(
        &self,
        config: &crate::proxy::circuit_breaker::CircuitBreakerConfig,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        // 更新所有三行的熔断器配置
        conn.execute(
            "UPDATE proxy_config SET
                circuit_failure_threshold = ?1,
                circuit_success_threshold = ?2,
                circuit_timeout_seconds = ?3,
                circuit_error_rate_threshold = ?4,
                circuit_min_requests = ?5,
                updated_at = datetime('now')",
            rusqlite::params![
                config.failure_threshold as i32,
                config.success_threshold as i32,
                config.timeout_seconds as i64,
                config.error_rate_threshold,
                config.min_requests as i32,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    // ==================== Live Backup ====================

    /// 保存 Live 配置备份
    pub async fn save_live_backup(
        &self,
        app_type: &str,
        config_json: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let now = chrono::Utc::now().to_rfc3339();

        conn.execute(
            "INSERT OR REPLACE INTO proxy_live_backup (app_type, original_config, backed_up_at)
             VALUES (?1, ?2, ?3)",
            rusqlite::params![app_type, config_json, now],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        log::info!("已备份 {app_type} Live 配置");
        Ok(())
    }

    /// 检查是否存在任意 Live 配置备份
    pub async fn has_any_live_backup(&self) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM proxy_live_backup", [], |row| {
                row.get(0)
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(count > 0)
    }

    /// 获取 Live 配置备份
    pub async fn get_live_backup(&self, app_type: &str) -> Result<Option<LiveBackup>, AppError> {
        let conn = lock_conn!(self.conn);

        let result = conn.query_row(
            "SELECT app_type, original_config, backed_up_at FROM proxy_live_backup WHERE app_type = ?1",
            rusqlite::params![app_type],
            |row| {
                Ok(LiveBackup {
                    app_type: row.get(0)?,
                    original_config: row.get(1)?,
                    backed_up_at: row.get(2)?,
                })
            },
        );

        match result {
            Ok(backup) => Ok(Some(backup)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 删除 Live 配置备份
    pub async fn delete_live_backup(&self, app_type: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "DELETE FROM proxy_live_backup WHERE app_type = ?1",
            rusqlite::params![app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        log::info!("已删除 {app_type} Live 配置备份");
        Ok(())
    }

    /// 删除所有 Live 配置备份
    pub async fn delete_all_live_backups(&self) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute("DELETE FROM proxy_live_backup", [])
            .map_err(|e| AppError::Database(e.to_string()))?;

        log::info!("已删除所有 Live 配置备份");
        Ok(())
    }

    // ==================== Sync Methods for Tray Menu ====================

    /// 同步获取应用的 proxy 启用状态和自动故障转移状态
    ///
    /// 用于托盘菜单构建等同步场景
    /// 返回 (enabled, auto_failover_enabled)
    pub fn get_proxy_flags_sync(&self, app_type: &str) -> (bool, bool) {
        let conn = match self.conn.lock() {
            Ok(c) => c,
            Err(_) => return (false, false),
        };

        conn.query_row(
            "SELECT enabled, auto_failover_enabled FROM proxy_config WHERE app_type = ?1",
            [app_type],
            |row| Ok((row.get::<_, i32>(0)? != 0, row.get::<_, i32>(1)? != 0)),
        )
        .unwrap_or((false, false))
    }

    /// 同步设置应用的 proxy 启用状态和自动故障转移状态
    ///
    /// 用于托盘菜单点击等同步场景
    pub fn set_proxy_flags_sync(
        &self,
        app_type: &str,
        enabled: bool,
        auto_failover_enabled: bool,
    ) -> Result<(), AppError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| AppError::Database(format!("Mutex lock failed: {e}")))?;

        conn.execute(
            "UPDATE proxy_config SET enabled = ?2, auto_failover_enabled = ?3, updated_at = datetime('now') WHERE app_type = ?1",
            rusqlite::params![
                app_type,
                if enabled { 1 } else { 0 },
                if auto_failover_enabled { 1 } else { 0 },
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    // ==================== Attempt Logs (设计稿 4.3) ====================

    /// 批量写入一次请求的逐次尝试记录。失败不阻断请求链路（调用方只记 warn）。
    /// §8.1 启动重建：近 24h 成功尝试的首字节样本（升序）。
    /// 返回 (provider_id, first_token_ms, started_at)。
    /// §8.1 r2：返回 (provider_id, model, first_byte_ms, started_at)
    pub fn attempt_first_byte_samples(
        &self,
        app_type: &str,
        since_epoch: i64,
    ) -> Result<Vec<(String, String, i64, i64)>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                // §8.1 r2：按 (线路, 模型) 返回；流式 first_token_ms 恒空时
                // 用 latency_ms（上游响应头到达时间）作测量值。
                // r2：首包超时的尝试也计入——按"首字节=超时时长"计，
                // 被掐断的线路并不比它的实际首字节更快。
                "SELECT provider_id, model, COALESCE(first_token_ms, latency_ms), started_at
                 FROM proxy_attempt_logs
                 WHERE app_type = ? AND started_at >= ?
                   AND (outcome = 'success'
                        OR (outcome = 'failure' AND error_class IN
                            ('FirstByteTimeout','first_byte_timeout','timeout')))
                 ORDER BY started_at",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params![app_type, since_epoch], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(rows.flatten().collect())
    }

    /// §8.5 r2：该应用最近一次尝试的模型（路由页"本次查看的模型"口径）
    pub fn latest_attempt_model(&self, app_type: &str) -> Option<String> {
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT model FROM proxy_attempt_logs WHERE app_type = ?
             ORDER BY started_at DESC LIMIT 1",
            rusqlite::params![app_type],
            |r| r.get(0),
        )
        .ok()
    }

    /// U10：路由页「当前」行口径——最近一次实际发出的尝试
    /// (provider_id, model, reasoning_effort)，失败尝试同样算数。
    pub fn latest_attempt_status(
        &self,
        app_type: &str,
    ) -> Option<(String, String, Option<String>)> {
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT provider_id, model, reasoning_effort FROM proxy_attempt_logs
             WHERE app_type = ?
             ORDER BY started_at DESC, rowid DESC LIMIT 1",
            rusqlite::params![app_type],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()
    }

    /// §5.1 r2 休息表重建：最近 N 秒的尝试记录
    /// (provider_id, model, outcome, error_class, started_at) 升序。
    #[allow(clippy::type_complexity)]
    pub fn attempt_rest_rebuild_rows(
        &self,
        app_type: &str,
        since_epoch: i64,
    ) -> Result<Vec<(String, String, String, Option<String>, i64)>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT provider_id, model, outcome, error_class, started_at
                 FROM proxy_attempt_logs
                 WHERE app_type = ? AND started_at >= ?
                 ORDER BY started_at",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params![app_type, since_epoch], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(rows.flatten().collect())
    }

    /// §8.1 r2 补充信号源：请求日志里 attempts=1 的成功记录（first_token_ms 有值），
    /// 返回 (request_id, provider_id, model, first_token_ms, created_at)。
    /// 尝试表上线前的历史数据由此兜底；调用方按 request_id 去重。
    #[allow(clippy::type_complexity)]
    pub fn request_log_first_byte_samples(
        &self,
        app_type: &str,
        since_epoch: i64,
    ) -> Result<Vec<(String, String, String, i64, i64)>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT request_id, provider_id, COALESCE(model, request_model), first_token_ms, created_at
                 FROM proxy_request_logs
                 WHERE app_type = ? AND created_at >= ? AND attempts = 1
                   AND status_code = 200 AND first_token_ms IS NOT NULL
                   AND request_id NOT IN (
                       SELECT request_id FROM proxy_attempt_logs WHERE app_type = ? AND started_at >= ?
                   )
                 ORDER BY created_at",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(
                rusqlite::params![app_type, since_epoch, app_type, since_epoch],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                },
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(rows
            .flatten()
            .map(|(rid, pid, m, ms, ts)| (rid, pid, m.unwrap_or_default(), ms, ts))
            .collect())
    }

    /// §8.5 近 24h 各线路成功率：provider_id -> 成功比例。
    pub fn attempt_success_rates(
        &self,
        app_type: &str,
        since_epoch: i64,
    ) -> Result<std::collections::HashMap<String, f64>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT provider_id, COUNT(*), SUM(CASE WHEN outcome='success' THEN 1 ELSE 0 END)
                 FROM proxy_attempt_logs WHERE app_type = ? AND started_at >= ?
                 GROUP BY provider_id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params![app_type, since_epoch], |r| {
                let total: i64 = r.get(1)?;
                let ok: i64 = r.get(2)?;
                Ok((r.get::<_, String>(0)?, ok as f64 / total.max(1) as f64))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(rows.flatten().collect())
    }

    pub fn insert_attempt_logs(
        &self,
        request_id: &str,
        app_type: &str,
        records: &[crate::proxy::handler_context::AttemptRecord],
    ) -> Result<(), AppError> {
        if records.is_empty() {
            return Ok(());
        }
        let conn = lock_conn!(self.conn);
        for record in records {
            conn.execute(
                "INSERT OR REPLACE INTO proxy_attempt_logs (
                    request_id, attempt_no, app_type, provider_id, model,
                    started_at, outcome, status_code, error_class, error_summary,
                    first_token_ms, latency_ms, reasoning_effort
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                rusqlite::params![
                    request_id,
                    record.attempt_no,
                    app_type,
                    record.provider_id,
                    record.model,
                    record.started_at,
                    record.outcome,
                    record.status_code.map(i64::from),
                    record.error_class,
                    record.error_summary,
                    record.first_token_ms.map(|v| v as i64),
                    record.latency_ms as i64,
                    record.reasoning_effort,
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        Ok(())
    }

    /// 清理 7 天前的尝试级记录（随请求日志保留期一致收缩）
    pub fn cleanup_old_attempt_logs(&self, retain_days: i64) -> Result<u64, AppError> {
        let conn = lock_conn!(self.conn);
        let cutoff = chrono::Utc::now().timestamp() - retain_days * 86400;
        let deleted = conn
            .execute(
                "DELETE FROM proxy_attempt_logs WHERE started_at < ?1",
                rusqlite::params![cutoff],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(deleted as u64)
    }
}

#[cfg(test)]
mod tests {
    use crate::database::Database;
    use crate::error::AppError;

    #[tokio::test]
    async fn test_default_cost_multiplier_round_trip() -> Result<(), AppError> {
        let db = Database::memory()?;

        let default = db.get_default_cost_multiplier("claude").await?;
        assert_eq!(default, "1");

        db.set_default_cost_multiplier("claude", "1.5").await?;
        let updated = db.get_default_cost_multiplier("claude").await?;
        assert_eq!(updated, "1.5");

        Ok(())
    }

    #[tokio::test]
    async fn test_default_cost_multiplier_validation() -> Result<(), AppError> {
        let db = Database::memory()?;

        let err = db
            .set_default_cost_multiplier("claude", "not-a-number")
            .await
            .unwrap_err();
        // AppError::localized returns AppError::Localized variant
        assert!(matches!(
            err,
            AppError::Localized {
                key: "error.invalidMultiplier",
                ..
            }
        ));

        Ok(())
    }

    #[tokio::test]
    async fn test_pricing_model_source_round_trip_and_validation() -> Result<(), AppError> {
        let db = Database::memory()?;

        let default = db.get_pricing_model_source("claude").await?;
        assert_eq!(default, "response");

        db.set_pricing_model_source("claude", "request").await?;
        let updated = db.get_pricing_model_source("claude").await?;
        assert_eq!(updated, "request");

        let err = db
            .set_pricing_model_source("claude", "invalid")
            .await
            .unwrap_err();
        // AppError::localized returns AppError::Localized variant
        assert!(matches!(
            err,
            AppError::Localized {
                key: "error.invalidPricingMode",
                ..
            }
        ));

        let err = db
            .set_default_cost_multiplier("claude", "-0.5")
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            AppError::Localized {
                key: "error.invalidMultiplier",
                ..
            }
        ));

        Ok(())
    }

    #[tokio::test]
    async fn test_insert_attempt_logs_round_trip_and_cleanup() -> Result<(), AppError> {
        use crate::proxy::handler_context::AttemptRecord;
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();

        // 设计稿验收：前两条线路失败、第三条成功 → 3 行，attempt_no 递增
        let records = vec![
            AttemptRecord {
                attempt_no: 1,
                provider_id: "lane-a".into(),
                model: "gpt-6.1-sol".into(),
                started_at: now - 120,
                outcome: "failure",
                status_code: Some(504),
                error_class: Some("timeout".into()),
                error_summary: Some("流式响应首包超时".into()),
                first_token_ms: None,
                latency_ms: 240_000,
                reasoning_effort: None,
            },
            AttemptRecord {
                attempt_no: 2,
                provider_id: "lane-b".into(),
                model: "gpt-6.1-sol".into(),
                started_at: now - 60,
                outcome: "failure",
                status_code: Some(504),
                error_class: Some("timeout".into()),
                error_summary: Some("流式响应首包超时".into()),
                first_token_ms: None,
                latency_ms: 240_000,
                reasoning_effort: None,
            },
            AttemptRecord {
                attempt_no: 3,
                provider_id: "lane-c".into(),
                model: "gpt-6.1-sol".into(),
                started_at: now - 30,
                outcome: "success",
                status_code: Some(200),
                error_class: None,
                error_summary: None,
                first_token_ms: Some(3_200),
                latency_ms: 15_000,
                reasoning_effort: None,
            },
        ];
        db.insert_attempt_logs("req-x", "codex", &records)?;

        let conn = crate::database::lock_conn!(db.conn);
        let rows: Vec<(String, i64, String, Option<i64>)> = {
            let mut stmt = conn.prepare(
                "SELECT provider_id, attempt_no, outcome, status_code
                 FROM proxy_attempt_logs WHERE request_id = 'req-x'
                 ORDER BY attempt_no",
            )?;
            let collected = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            collected
        };
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], ("lane-a".into(), 1, "failure".into(), Some(504)));
        assert_eq!(rows[1], ("lane-b".into(), 2, "failure".into(), Some(504)));
        assert_eq!(rows[2], ("lane-c".into(), 3, "success".into(), Some(200)));

        // 8 天前的记录被 7 天清理删除
        drop(conn);
        db.insert_attempt_logs(
            "req-old",
            "codex",
            &[AttemptRecord {
                attempt_no: 1,
                provider_id: "lane-a".into(),
                model: "m".into(),
                started_at: now - 8 * 86400,
                outcome: "failure",
                status_code: None,
                error_class: Some("transport".into()),
                error_summary: None,
                first_token_ms: None,
                latency_ms: 1000,
                reasoning_effort: None,
            }],
        )?;
        // 偏差修复①：流式请求 first_token_ms 恒 NULL——重建信号必须
        // 落回 latency_ms，否则每次重启 smart 失去所有速度信号。
        db.insert_attempt_logs(
            "req-stream",
            "codex",
            &[AttemptRecord {
                attempt_no: 1,
                provider_id: "lane-fast".into(),
                model: "m".into(),
                started_at: now - 10,
                outcome: "success",
                status_code: Some(200),
                error_class: None,
                error_summary: None,
                first_token_ms: None,
                latency_ms: 1_500,
                reasoning_effort: None,
            }],
        )?;
        let samples = db.attempt_first_byte_samples("codex", now - 3600)?;
        let lane_fast: Vec<i64> = samples
            .iter()
            .filter(|(pid, _, _, _)| pid == "lane-fast")
            .map(|(_, _, ms, _)| *ms)
            .collect();
        assert_eq!(lane_fast, vec![1500], "NULL first_token 应落回 latency_ms");
        // 非流式 first_token 仍优先
        let lane_c: Vec<i64> = samples
            .iter()
            .filter(|(pid, _, _, _)| pid == "lane-c")
            .map(|(_, _, ms, _)| *ms)
            .collect();
        assert_eq!(lane_c, vec![3200]);

        let deleted = db.cleanup_old_attempt_logs(7)?;
        assert_eq!(deleted, 1);
        let conn = crate::database::lock_conn!(db.conn);
        let remain: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_attempt_logs WHERE request_id = 'req-x'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(remain, 3, "7 天内记录不清理");
        Ok(())
    }

    /// U10：路由页「当前」行取最近一次实发尝试——失败的尝试同样算数，
    /// 且 reasoning_effort 一并返回。
    #[tokio::test]
    async fn latest_attempt_status_returns_failure_attempt_with_effort() -> Result<(), AppError> {
        use crate::proxy::handler_context::AttemptRecord;
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        db.insert_attempt_logs(
            "req-ok",
            "codex",
            &[AttemptRecord {
                attempt_no: 1,
                provider_id: "lane-a".into(),
                model: "gpt-5.6-luna".into(),
                started_at: now - 60,
                outcome: "success",
                status_code: Some(200),
                error_class: None,
                error_summary: None,
                first_token_ms: Some(800),
                latency_ms: 1_000,
                reasoning_effort: Some("high".into()),
            }],
        )?;
        db.insert_attempt_logs(
            "req-fail",
            "codex",
            &[AttemptRecord {
                attempt_no: 1,
                provider_id: "lane-b".into(),
                model: "gpt-6-astra".into(),
                started_at: now - 10,
                outcome: "failure",
                status_code: Some(504),
                error_class: Some("first_byte_timeout".into()),
                error_summary: Some("首包超时".into()),
                first_token_ms: None,
                latency_ms: 240_000,
                reasoning_effort: Some("xhigh".into()),
            }],
        )?;

        let (provider_id, model, effort) = db
            .latest_attempt_status("codex")
            .expect("latest attempt exists");
        assert_eq!(provider_id, "lane-b");
        assert_eq!(model, "gpt-6-astra");
        assert_eq!(effort.as_deref(), Some("xhigh"));
        Ok(())
    }

    /// S1-7：今日次数按本地日历日切分——UTC 零点切分会在 UTC+9
    /// 时区把"今天上午"的请求算进"昨天"。本地零点前后各插一条，
    /// 只有零点后的计入今日。
    #[tokio::test]
    async fn today_count_uses_local_day() -> Result<(), AppError> {
        let db = Database::memory()?;
        let today_start = super::local_day_start_epoch();
        {
            let conn = crate::database::lock_conn!(db.conn);
            let insert = |request_id: &str, created_at: i64| {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, app_type, provider_id, model,
                        latency_ms, status_code, created_at
                     ) VALUES (?1, 'claude', 'p1', 'm1', 100, 200, ?2)",
                    rusqlite::params![request_id, created_at],
                )
            };
            // 本地零点前 60 秒 = 昨天
            insert("r-yesterday", today_start - 60)?;
            // 本地零点后 60 秒 = 今天
            insert("r-today", today_start + 60)?;
        }
        let counts = db.get_provider_request_counts_today("claude")?;
        assert_eq!(counts.get("p1"), Some(&1), "只有本地零点后的请求计入今日");
        Ok(())
    }
}
