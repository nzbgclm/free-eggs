//! WorkBuddy（腾讯）供应商实现。
//!
//! - `protocol.rs`：URL / header / 响应字段，唯一允许出现协议字面量的地方
//! - `model.rs`：本家私有数据结构
//! - `auth.rs`：浏览器授权流程（F2）
//!
//! 对上层只暴露业务函数与通用账号模型，不暴露原始响应字段。

pub mod auth;
pub mod model;
pub mod protocol;

use crate::model::Account;

pub use crate::net::http_client;
pub use protocol::{
    begin_auth, claim, claim_legacy, domain_from_auth_url, fetch_profile, package_expiries,
    poll_auth, redact, status, status_legacy, travel_buddy, travel_claim, travel_config,
    travel_depart, travel_records, travel_status,
};

impl Account {
    /// 网络层只关心 uid / domain；转换时丢弃与协议无关的字段。
    pub fn to_meta(&self) -> model::AccountMeta {
        model::AccountMeta {
            uid: self.uid.clone(),
            nickname: self.nickname.clone(),
            domain: self.domain.clone(),
            uin: self.uin.clone(),
            account_type: None,
            enterprise_id: None,
            updated_at: self.last_refresh_at.unwrap_or(self.created_at),
        }
    }
}
