//! 供应商注册表与分派。
//!
//! 每家一个子模块（`providers/<id>/`），协议字面量只允许出现在该家的
//! `protocol.rs`。上层（commands / signer / UI）只依赖这里的能力表与
//! 通用结果，不出现 `if provider == "..."` 的协议分支。

pub mod codearts;
pub mod doubao;
pub mod raccoon;
pub mod workbuddy;

use anyhow::Result;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::model::Account;
use workbuddy::model::{ClaimReport, StatusReport};

/// 编译期固定的供应商集合。接入新一家时在这里加变体，
/// `match` 会强制补齐所有分派点。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    #[default]
    #[serde(rename = "workbuddy")]
    WorkBuddy,
    #[serde(rename = "codearts")]
    CodeArts,
    #[serde(rename = "doubao")]
    Doubao,
    #[serde(rename = "raccoon")]
    Raccoon,
}

impl Provider {
    /// 未知/空字符串按 WorkBuddy 处理，兼容 M1 之前没有 `provider` 字段的数据。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "" | "workbuddy" => Some(Self::WorkBuddy),
            "codearts" => Some(Self::CodeArts),
            "doubao" => Some(Self::Doubao),
            "raccoon" => Some(Self::Raccoon),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkBuddy => "workbuddy",
            Self::CodeArts => "codearts",
            Self::Doubao => "doubao",
            Self::Raccoon => "raccoon",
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
            Self::CodeArts => Capabilities {
                can_query_status: true,
                can_claim: true,
                shows_streak: false,
                shows_credit: true,
                browser_auth: true,
            },
            Self::Doubao => Capabilities {
                can_query_status: true,
                can_claim: true,
                shows_streak: false,
                shows_credit: true,
                browser_auth: false,
            },
            Self::Raccoon => Capabilities {
                can_query_status: true,
                can_claim: true,
                shows_streak: false,
                shows_credit: true,
                browser_auth: false,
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

/// 落盘的凭证。`tag=provider` + `content=secret` 的序列化方式
/// 允许各家的 secret 结构完全不同，同时保持文件可读。
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "provider", content = "secret")]
pub enum ProviderCredential {
    #[serde(rename = "workbuddy")]
    WorkBuddy(workbuddy::model::Credential),
    #[serde(rename = "codearts")]
    CodeArts(codearts::model::Credential),
    #[serde(rename = "doubao")]
    Doubao(doubao::model::Credential),
    #[serde(rename = "raccoon")]
    Raccoon(raccoon::model::Credential),
}

impl ProviderCredential {
    pub fn provider(&self) -> Provider {
        match self {
            Self::WorkBuddy(_) => Provider::WorkBuddy,
            Self::CodeArts(_) => Provider::CodeArts,
            Self::Doubao(_) => Provider::Doubao,
            Self::Raccoon(_) => Provider::Raccoon,
        }
    }

    /// 最近一次过期时间；没有过期语义的凭证返回 `None`。
    pub fn expires_at(&self) -> Option<i64> {
        match self {
            Self::WorkBuddy(credential) => Some(credential.token_expires_at),
            Self::CodeArts(credential) => Some(credential.expires_at),
            Self::Doubao(_) => None,
            Self::Raccoon(credential) => Some(credential.expires_at),
        }
    }
}

impl std::fmt::Debug for ProviderCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WorkBuddy(credential) => f.debug_tuple("WorkBuddy").field(credential).finish(),
            Self::CodeArts(credential) => f.debug_tuple("CodeArts").field(credential).finish(),
            Self::Doubao(credential) => f.debug_tuple("Doubao").field(credential).finish(),
            Self::Raccoon(credential) => f.debug_tuple("Raccoon").field(credential).finish(),
        }
    }
}

pub fn for_account(account: &Account) -> Provider {
    account.provider
}

pub async fn status(
    client: &Client,
    account: &Account,
    credential: &ProviderCredential,
) -> Result<StatusReport> {
    match (account.provider, credential) {
        (Provider::WorkBuddy, ProviderCredential::WorkBuddy(credential)) => {
            workbuddy::status(client, &account.to_meta(), credential).await
        }
        (Provider::CodeArts, ProviderCredential::CodeArts(credential)) => {
            codearts::status(client, account, credential).await
        }
        (Provider::Doubao, ProviderCredential::Doubao(credential)) => {
            doubao::status(client, account, credential).await
        }
        (Provider::Raccoon, ProviderCredential::Raccoon(credential)) => {
            raccoon::status(client, account, credential).await
        }
        (provider, credential) => Err(anyhow::anyhow!(
            "账号供应商 {} 与凭证类型 {} 不一致",
            provider.as_str(),
            credential.provider().as_str()
        )),
    }
}

pub async fn claim(
    client: &Client,
    account: &Account,
    credential: &ProviderCredential,
) -> Result<ClaimReport> {
    match (account.provider, credential) {
        (Provider::WorkBuddy, ProviderCredential::WorkBuddy(credential)) => {
            workbuddy::claim(client, &account.to_meta(), credential).await
        }
        (Provider::CodeArts, ProviderCredential::CodeArts(credential)) => {
            codearts::claim(client, account, credential).await
        }
        (Provider::Doubao, ProviderCredential::Doubao(credential)) => {
            doubao::claim(client, account, credential).await
        }
        (Provider::Raccoon, ProviderCredential::Raccoon(credential)) => {
            raccoon::claim(client, account, credential).await
        }
        (provider, credential) => Err(anyhow::anyhow!(
            "账号供应商 {} 与凭证类型 {} 不一致",
            provider.as_str(),
            credential.provider().as_str()
        )),
    }
}
