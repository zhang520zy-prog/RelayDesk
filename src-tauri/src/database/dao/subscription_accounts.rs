//! 订阅账号 DAO：登记多个 OAuth 订阅账号（多账号额度面板 / 轮换基础）

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionAccount {
    pub id: String,
    pub tool: String,
    pub label: String,
    /// JSON 凭据：{"access_token": "...", "refresh_token"?: "...", "account_id"?: "..."}
    /// 查询额度用，序列化到前端时不包含。
    #[serde(skip_serializing)]
    pub credential: String,
    pub enabled: bool,
    pub created_at: String,
}

impl Database {
    pub fn list_subscription_accounts(&self) -> Result<Vec<SubscriptionAccount>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, tool, label, credential, enabled, created_at
                 FROM subscription_accounts ORDER BY tool, created_at",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(SubscriptionAccount {
                    id: row.get(0)?,
                    tool: row.get(1)?,
                    label: row.get(2)?,
                    credential: row.get(3)?,
                    enabled: row.get::<_, i32>(4)? != 0,
                    created_at: row.get(5)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn add_subscription_account(
        &self,
        tool: &str,
        label: &str,
        credential: &str,
    ) -> Result<String, AppError> {
        let id = uuid::Uuid::new_v4().to_string();
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO subscription_accounts (id, tool, label, credential, enabled)
             VALUES (?1, ?2, ?3, ?4, 1)",
            rusqlite::params![id, tool, label, credential],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(id)
    }

    pub fn get_subscription_account_credential(
        &self,
        id: &str,
    ) -> Result<Option<(String, String)>, AppError> {
        let conn = lock_conn!(self.conn);
        let result = conn.query_row(
            "SELECT tool, credential FROM subscription_accounts WHERE id = ?1 AND enabled = 1",
            [id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        );
        match result {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    pub fn remove_subscription_account(&self, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute("DELETE FROM subscription_accounts WHERE id = ?1", [id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }
}
