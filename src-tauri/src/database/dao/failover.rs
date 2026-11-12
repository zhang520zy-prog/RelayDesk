//! 故障转移队列 DAO
//!
//! 管理代理模式下的故障转移队列（基于 providers 表的 in_failover_queue 字段）

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::provider::Provider;
use serde::{Deserialize, Serialize};

/// 故障转移队列条目（简化版，用于前端展示）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailoverQueueItem {
    pub provider_id: String,
    pub provider_name: String,
    pub sort_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_notes: Option<String>,
}

impl Database {
    /// R1：路由开关按 magpie 方式派生、不入库——
    /// 已接管（proxy_config.enabled）且未暂停（failover_paused:{app}）且
    /// 队列里 ≥2 条真实线路（非分组 + 支持故障转移）时自动切换生效。
    /// 所有读路径（router/handlers/tray/view）统一走这一个口径。
    pub fn failover_active(&self, app_type: &str) -> bool {
        self.proxy_takeover_enabled(app_type)
            && !self.failover_paused(app_type)
            && self.enabled_lanes(app_type).len() >= 2
    }

    /// 该应用是否被 RelayDesk 接管（proxy_config.enabled）。
    pub fn proxy_takeover_enabled(&self, app_type: &str) -> bool {
        let Ok(conn) = self.conn.lock() else {
            return false;
        };
        conn.query_row(
            "SELECT enabled FROM proxy_config WHERE app_type = ?1",
            [app_type],
            |row| row.get::<_, i32>(0).map(|v| v != 0),
        )
        .unwrap_or(false)
    }

    /// 「高级 → 暂停自动切换」用户开关（settings 键，默认 false）。
    pub fn failover_paused(&self, app_type: &str) -> bool {
        self.get_setting(&format!("failover_paused:{app_type}"))
            .ok()
            .flatten()
            .is_some_and(|v| v == "1")
    }

    pub fn set_failover_paused(&self, app_type: &str, paused: bool) -> Result<(), AppError> {
        self.set_setting(
            &format!("failover_paused:{app_type}"),
            if paused { "1" } else { "0" },
        )
    }

    /// 队列里启用的真实线路（按队列顺序去重）——R1 的"启用的线路"
    /// 唯一口径：真实线路格算 1 条；分组格展开为它的成员线路
    /// （一个分组格贡献的是成员数，不是 1）。
    pub fn enabled_lanes(&self, app_type: &str) -> Vec<Provider> {
        let Ok(all) = self.get_all_providers(app_type) else {
            return Vec::new();
        };
        let Ok(queue) = self.get_failover_queue(app_type) else {
            return Vec::new();
        };
        let mut seen = std::collections::HashSet::new();
        let mut lanes = Vec::new();
        let mut push = |p: &Provider, lanes: &mut Vec<Provider>| {
            if crate::proxy::provider_router::provider_supports_failover(app_type, p)
                && seen.insert(p.id.clone())
            {
                lanes.push(p.clone());
            }
        };
        for item in &queue {
            let Some(p) = all.get(&item.provider_id) else {
                continue;
            };
            if p.is_route_pool() {
                for id in crate::services::route_pool::pool_member_ids(p) {
                    if let Some(m) = all.get(&id) {
                        push(m, &mut lanes);
                    }
                }
            } else {
                push(p, &mut lanes);
            }
        }
        lanes
    }

    /// 获取故障转移队列（按 sort_index 排序）
    pub fn get_failover_queue(&self, app_type: &str) -> Result<Vec<FailoverQueueItem>, AppError> {
        let conn = lock_conn!(self.conn);

        let mut stmt = conn
            .prepare(
                "SELECT id, name, sort_index, notes
                 FROM providers
                 WHERE app_type = ?1 AND in_failover_queue = 1
                 ORDER BY COALESCE(sort_index, 999999), id ASC",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        let items = stmt
            .query_map([app_type], |row| {
                Ok(FailoverQueueItem {
                    provider_id: row.get(0)?,
                    provider_name: row.get(1)?,
                    sort_index: row.get(2)?,
                    provider_notes: row.get(3)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(items)
    }

    /// 获取故障转移队列中的供应商（完整 Provider 信息，按顺序）
    pub fn get_failover_providers(&self, app_type: &str) -> Result<Vec<Provider>, AppError> {
        let all_providers = self.get_all_providers(app_type)?;

        let result: Vec<Provider> = all_providers
            .into_values()
            .filter(|p| p.in_failover_queue)
            .collect();

        Ok(result)
    }

    /// 添加供应商到故障转移队列
    pub fn add_to_failover_queue(&self, app_type: &str, provider_id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "UPDATE providers SET in_failover_queue = 1 WHERE id = ?1 AND app_type = ?2",
            rusqlite::params![provider_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 按给定顺序重写队列供应商的 sort_index（队列顺序即 sort_index 顺序）
    pub fn reorder_failover_queue(
        &self,
        app_type: &str,
        ordered_provider_ids: &[String],
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        for (i, provider_id) in ordered_provider_ids.iter().enumerate() {
            tx.execute(
                "UPDATE providers SET sort_index = ?3 WHERE id = ?1 AND app_type = ?2",
                rusqlite::params![provider_id, app_type, i as i64],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 把供应商置顶到队列首位（apply 语义：用户明确选了这条线，P1 就该是它；
    /// 否则代理接管 + 队列非空时请求永远走队首，切组不生效）。
    /// 未入队的先标记入队，再与既有成员一起按新顺序重写 sort_index，单事务完成。
    pub fn promote_failover_queue_front(
        &self,
        app_type: &str,
        provider_id: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;

        tx.execute(
            "UPDATE providers SET in_failover_queue = 1 WHERE id = ?1 AND app_type = ?2",
            rusqlite::params![provider_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        let mut order: Vec<String> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id FROM providers WHERE app_type = ?1 AND in_failover_queue = 1 AND id != ?2
                     ORDER BY sort_index ASC, id ASC",
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            let rows = stmt
                .query_map(rusqlite::params![app_type, provider_id], |row| row.get(0))
                .map_err(|e| AppError::Database(e.to_string()))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row.map_err(|e| AppError::Database(e.to_string()))?);
            }
            ids
        };
        order.insert(0, provider_id.to_string());

        for (i, id) in order.iter().enumerate() {
            tx.execute(
                "UPDATE providers SET sort_index = ?3 WHERE id = ?1 AND app_type = ?2",
                rusqlite::params![id, app_type, i as i64],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        tx.commit().map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 从故障转移队列中移除供应商
    pub fn remove_from_failover_queue(
        &self,
        app_type: &str,
        provider_id: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        // 1. 从队列中移除
        conn.execute(
            "UPDATE providers SET in_failover_queue = 0 WHERE id = ?1 AND app_type = ?2",
            rusqlite::params![provider_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        // 2. 清除该供应商的健康状态（退出队列后不再需要健康监控）
        conn.execute(
            "DELETE FROM provider_health WHERE provider_id = ?1 AND app_type = ?2",
            rusqlite::params![provider_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        log::info!("已从故障转移队列移除供应商 {provider_id} ({app_type}), 并清除其健康状态");

        Ok(())
    }

    /// 清空故障转移队列
    pub fn clear_failover_queue(&self, app_type: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "UPDATE providers SET in_failover_queue = 0 WHERE app_type = ?1",
            [app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 检查供应商是否在故障转移队列中
    pub fn is_in_failover_queue(
        &self,
        app_type: &str,
        provider_id: &str,
    ) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);

        let in_queue: bool = conn
            .query_row(
                "SELECT in_failover_queue FROM providers WHERE id = ?1 AND app_type = ?2",
                rusqlite::params![provider_id, app_type],
                |row| row.get(0),
            )
            .unwrap_or(false);

        Ok(in_queue)
    }

    /// 获取可添加到故障转移队列的供应商（不在队列中的）
    pub fn get_available_providers_for_failover(
        &self,
        app_type: &str,
    ) -> Result<Vec<Provider>, AppError> {
        let all_providers = self.get_all_providers(app_type)?;

        // U1：自动组只服务 rd/auto/<model> 目录注入，不可入队
        let available: Vec<Provider> = all_providers
            .into_values()
            .filter(|p| !p.in_failover_queue && !crate::services::route_templates::is_auto_pool(p))
            .collect();

        Ok(available)
    }
}
