//! CodeArts（华为云）协议相关数据结构。
//!
//! 凭证里除了临时 AK/SK 还有 `dpop_secret`：华为的 refresh_token 与最初的
//! DPoP 密钥绑定，刷新时必须用同一把密钥，所以和 token 一起落盘（0600）。
//! 所有 secret 字段都不 derive `Debug`，手写 Debug 只输出打码值。

use serde::{Deserialize, Serialize};

use crate::model::mask;

/// CodeArts 凭证：临时 AK/SK + security token + 刷新令牌 + DPoP 私钥。
#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub security_token: String,
    /// Unix 毫秒（security token 过期时间）
    pub expires_at: i64,
    pub refresh_token: String,
    /// base64url(32 字节 P-256 私钥)，刷新时重建 DPoP 证明。
    pub dpop_secret: String,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeArtsCredential")
            .field("access_key_id", &mask(&self.access_key_id))
            .field("secret_access_key", &mask(&self.secret_access_key))
            .field("security_token", &mask(&self.security_token))
            .field("expires_at", &self.expires_at)
            .field("refresh_token", &mask(&self.refresh_token))
            .field("dpop_secret", &mask(&self.dpop_secret))
            .finish()
    }
}

/// 从 STS /v1/oauth2/tokens 拿到的原始授权结果。
#[derive(Clone, Debug, Deserialize)]
pub struct TokenResponse {
    pub credentials: TokenCredentials,
    #[serde(default)]
    pub refresh_token: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TokenCredentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub security_token: String,
    /// RFC3339，例如 2026-11-27T04:36:59.316Z
    pub expiration: String,
}

/// STS /v5/caller-identity 的结果。
#[derive(Clone, Debug)]
pub struct Identity {
    pub uid: String,
    pub name: String,
    pub raw: serde_json::Value,
}

/// delivery 列表里的一条活动。
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryItem {
    pub campaign_id: i64,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub claimable: bool,
    #[serde(default)]
    pub benefit_amount: Option<i64>,
    #[serde(default)]
    pub benefit_unit: Option<String>,
    #[serde(default)]
    pub user_benefit_id: Option<i64>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub extra: Option<DeliveryExtra>,
    #[serde(default)]
    pub display_config: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryExtra {
    /// 毫秒时间戳或 ISO 字符串；解析时两种都兼容。
    #[serde(default)]
    pub start_time: Option<serde_json::Value>,
    #[serde(default)]
    pub end_time: Option<serde_json::Value>,
}

/// delivery 响应里的 data。
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryData {
    #[serde(default)]
    pub items: Vec<DeliveryItem>,
    #[serde(default)]
    pub server_time: Option<i64>,
}

/// 华为云策略中心的额度：used / total / remaining（后两者为派生值）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Balance {
    pub used: Option<f64>,
    pub total: Option<f64>,
    pub remaining: Option<f64>,
}

/// 套餐积分（snap-manager 统计接口）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Credits {
    pub remaining: Option<f64>,
    pub used: Option<f64>,
    pub total: Option<f64>,
    pub package: Option<String>,
}
