//! 供应商注册表与分派。
//!
//! 每家一个子模块（`providers/<id>/`），协议字面量只允许出现在该家的
//! `protocol.rs`。上层（commands / signer / UI）只依赖这里的能力表与
//! 通用结果，不出现 `if provider == "..."` 的协议分支。

pub mod workbuddy;

use anyhow::Result;
use reqwest::Client;

use crate::model::Account;
use workbuddy::model::{ClaimReport, Credential, StatusReport};

/// 编译期固定的供应商集合。P1 接入第二家时在这里加一个变体，
/// `match` 会强制补齐所有分派点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    WorkBuddy,
}

impl Provider {
    /// 未知/空字符串按 WorkBuddy 处理，兼容 M1 之前没有 `provider` 字段的数据。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "" | "workbuddy" => Some(Self::WorkBuddy),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkBuddy => "workbuddy",
        }
    }

    pub fn capabilities(self) -> Capabilities {
        match self {
            Self::WorkBuddy => Capabilities {
                can_query_status: true,
                can_claim: true,
                shows_streak: true,
                shows_credit: true,
                browser_auth: true,
            },
        }
    }
}

/// UI 只读能力表决定显示什么，不直接判断供应商名字。
#[derive(Clone, Copy, Debug)]
pub struct Capabilities {
    pub can_query_status: bool,
    pub can_claim: bool,
    pub shows_streak: bool,
    pub shows_credit: bool,
    pub browser_auth: bool,
}

pub fn for_account(account: &Account) -> Provider {
    Provider::parse(&account.provider).unwrap_or(Provider::WorkBuddy)
}

pub async fn status(
    client: &Client,
    account: &Account,
    credential: &Credential,
) -> Result<StatusReport> {
    match for_account(account) {
        Provider::WorkBuddy => workbuddy::status(client, &account.to_meta(), credential).await,
    }
}

pub async fn claim(
    client: &Client,
    account: &Account,
    credential: &Credential,
) -> Result<ClaimReport> {
    match for_account(account) {
        Provider::WorkBuddy => workbuddy::claim(client, &account.to_meta(), credential).await,
    }
}
