//! 通用 HTTP 客户端配置（UA、超时）。
//!
//! 这里不出现任何供应商的 URL、header 名或响应字段；协议细节一律在各家的
//! `providers/<id>/protocol.rs`。

use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::Client;

/// 各家的服务端都校验 UA 是否像浏览器；统一用桌面 Chrome 的 UA。
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

pub fn http_client() -> Result<Client> {
    Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(20))
        .build()
        .context("构建 HTTP 客户端失败")
}
