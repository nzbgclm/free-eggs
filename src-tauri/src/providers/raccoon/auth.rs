//! 小浣熊授权：浏览器登录 + 本地回调 server。
//!
//! 用户点「添加账号」后只看到小浣熊官方的网页登录 / 授权页（在系统浏览器
//! 里完成），本模块在 `127.0.0.1` 的随机端口上等回调，拿到一次性授权码后
//! 换 access / refresh token 并写入本机凭证文件。**不展示任何自家登录页，
//! 也不接触用户密码。**
//!
//! 授权页的 `desktop_callback=loopback` 通道会校验应用名，并将授权码由浏览器
//! 整页跳转交回本机端口，因此这里不需要任何深链或客户端逆向。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use reqwest::Client;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::model::{Account, AuthProgress, Origin, StartAuth};
use crate::net;
use crate::providers::{Provider, ProviderCredential};
use crate::store;

use super::model::Credential;
use super::protocol;

/// 一次登录最多等 10 分钟，与 CodeArts 的授权窗口保持一致。
pub const LOGIN_TTL_MS: i64 = 10 * 60 * 1000;

struct PendingLogin {
    auth_url: String,
    state: String,
    created_at: i64,
    code: Arc<Mutex<Option<String>>>,
    error: Arc<Mutex<Option<String>>>,
}

/// 管理一次进行中的小浣熊登录。只保存在内存里：进程重启后重新发起即可
/// （授权码是一次性的，持久化没有意义）。
pub struct AuthManager {
    pending: Mutex<Option<PendingLogin>>,
    http: Client,
}

impl AuthManager {
    pub fn new() -> Result<Self> {
        Ok(Self {
            pending: Mutex::new(None),
            http: net::http_client()?,
        })
    }

    /// 生成授权链接并启动本地回调监听；调用方负责打开浏览器。
    /// `switch_account` 暂不处理：小浣熊的授权页落在官网，没有找到稳定的登出跳转，
    /// 桌面浏览器里若已是另一个账号，会带着那个账号继续。
    pub async fn begin(&self, _switch_account: bool) -> Result<StartAuth> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .context("无法在 127.0.0.1 上启动回调监听")?;
        let port = listener.local_addr()?.port();

        let state = protocol::new_state();
        let auth_url = protocol::authorize_url(port, &state);
        let created_at = protocol::now_ms();

        let code = Arc::new(Mutex::new(None::<String>));
        let error = Arc::new(Mutex::new(None::<String>));
        let code_sink = Arc::clone(&code);
        let error_sink = Arc::clone(&error);
        let expected = state.clone();

        tokio::spawn(async move {
            let accepted = tokio::time::timeout(Duration::from_secs(300), listener.accept()).await;
            let Ok(Ok((mut stream, _))) = accepted else {
                return;
            };
            let mut buffer = [0u8; 4096];
            let read = stream.read(&mut buffer).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let target = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            // 先应答浏览器，再落结果：浏览器没有被回跳就会停在空白连接上。
            let outcome = parse_callback(target, &expected);
            match outcome {
                Ok(Some(code)) => {
                    if let Ok(mut slot) = code_sink.lock() {
                        *slot = Some(code);
                    }
                }
                Ok(None) => {}
                Err(message) => {
                    if let Ok(mut slot) = error_sink.lock() {
                        *slot = Some(message.to_string());
                    }
                }
            }
            let failed = error_sink
                .lock()
                .map(|guard| guard.is_some())
                .unwrap_or(false);
            let _ = write_browser_redirect(&mut stream, failed).await;
        });

        *self
            .pending
            .lock()
            .map_err(|_| anyhow!("登录状态锁不可用"))? = Some(PendingLogin {
            auth_url: auth_url.clone(),
            state,
            created_at,
            code,
            error,
        });

        Ok(StartAuth {
            state: String::new(),
            auth_url,
            created_at,
            resumed: false,
            opened: false,
        })
    }

    /// 轮询一次：拿到授权码就完成换 token + 拉资料 + 落盘。
    pub async fn poll(&self) -> Result<AuthProgress> {
        // 锁只在同步块里持有；拿到 (pending, code) 后立刻释放，避免跨 await 持锁。
        let (pending, code) = {
            let mut guard = self
                .pending
                .lock()
                .map_err(|_| anyhow!("登录状态锁不可用"))?;
            let Some(pending) = guard.as_mut() else {
                return Ok(AuthProgress::Idle);
            };
            if protocol::now_ms() - pending.created_at > LOGIN_TTL_MS {
                *guard = None;
                return Ok(AuthProgress::Expired);
            }
            if let Some(message) = take(&pending.error) {
                *guard = None;
                return Ok(AuthProgress::Failed {
                    http_status: 0,
                    message,
                });
            }
            let Some(code) = take(&pending.code) else {
                return Ok(AuthProgress::Pending {
                    http_status: 200,
                    code: None,
                });
            };
            (guard.take().expect("pending 刚检查过"), code)
        };

        match self.complete(&pending, &code).await {
            Ok(account) => Ok(AuthProgress::Done { account }),
            Err(error) => Ok(AuthProgress::Failed {
                http_status: 0,
                message: format!("{error:#}"),
            }),
        }
    }

    async fn complete(&self, _pending: &PendingLogin, code: &str) -> Result<Account> {
        let credential = protocol::login_with_authorization_code(&self.http, code).await?;
        let (uid, _) = protocol::parse_token(&credential.access_token)
            .ok_or_else(|| anyhow!("小浣熊 access_token 里没有用户 id"))?;
        let account = build_account(&uid, &credential);
        store::save_credential(
            Provider::Raccoon,
            &uid,
            &ProviderCredential::Raccoon(credential),
        )?;
        store::upsert_account(account.clone())?;
        Ok(account)
    }

    /// 未完成登录的授权地址；前端重开窗口或「已登录，继续」时用它恢复提示。
    pub fn pending_url(&self) -> Option<String> {
        self.pending
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|pending| pending.auth_url.clone()))
    }

    /// iOS 没有任何本地端口可回传，授权码改由前端会话票据交回：
    /// 这里接受调用方给的授权码，但必须与当前 state 绑定，防止跨会话顶替。
    pub fn submit_code(&self, code: &str, state: &str) -> Result<()> {
        let guard = self
            .pending
            .lock()
            .map_err(|_| anyhow!("登录状态锁不可用"))?;
        let Some(pending) = guard.as_ref() else {
            bail!("没有进行中的小浣熊登录");
        };
        if !state.is_empty() && pending.state != state {
            bail!("授权码与当前登录会话不匹配");
        }
        let mut slot = pending
            .code
            .lock()
            .map_err(|_| anyhow!("登录 code 槽不可用"))?;
        *slot = Some(code.to_string());
        Ok(())
    }

    pub fn cancel(&self) {
        if let Ok(mut guard) = self.pending.lock() {
            *guard = None;
        }
    }
}

/// 续期护栏：距离过期 5 分钟内才刷新；刷新成功后立即写回本机凭证文件。
/// 老账号没有 refresh token（手工粘贴 token 时代），返回 `None` 让调用方决定。
pub async fn ensure_valid(
    client: &Client,
    uid: &str,
    credential: &Credential,
) -> Result<Credential> {
    const REFRESH_MARGIN_MS: i64 = 5 * 60 * 1000;
    if credential.expires_at - protocol::now_ms() > REFRESH_MARGIN_MS {
        return Ok(credential.clone());
    }
    if !protocol::has_renewal(credential) {
        bail!("小浣熊登录已过期，请重新授权");
    }
    let (access, refresh) = protocol::refresh(client, &credential.refresh_token)
        .await
        .context("小浣熊凭证续期失败，请重新授权")?;
    let (_, exp) = protocol::parse_token(&access).ok_or_else(|| anyhow!("续期后的 token 无效"))?;
    let fresh = Credential {
        access_token: access,
        refresh_token: if refresh.is_empty() {
            credential.refresh_token.clone()
        } else {
            refresh
        },
        expires_at: exp * 1000,
        org_code: credential.org_code.clone(),
    };
    store::save_credential(
        Provider::Raccoon,
        uid,
        &ProviderCredential::Raccoon(fresh.clone()),
    )?;
    Ok(fresh)
}

fn build_account(uid: &str, credential: &Credential) -> Account {
    let now = protocol::now_ms();
    let existing = store::find_account(Provider::Raccoon, uid).ok().flatten();
    let nickname = existing
        .as_ref()
        .map(|account| account.nickname.clone())
        .unwrap_or_else(|| {
            let suffix: String = uid
                .chars()
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!("小浣熊 {suffix}")
        });
    Account {
        uid: uid.to_string(),
        nickname,
        uin: None,
        domain: "raccoon".to_string(),
        provider: Provider::Raccoon,
        enabled: true,
        note: existing.as_ref().and_then(|account| account.note.clone()),
        origin: Origin::BrowserAuth,
        created_at: existing.map(|account| account.created_at).unwrap_or(now),
        last_refresh_at: Some(now),
        token_expires_at: Some(credential.expires_at),
        refresh_expires_at: None,
    }
}

fn take(slot: &Mutex<Option<String>>) -> Option<String> {
    slot.lock().ok().and_then(|mut guard| guard.take())
}

/// 解析 `GET /auth/callback?code=...&state=...`；出错时返回可展示的失败原因。
fn parse_callback(target: &str, expected_state: &str) -> Result<Option<String>> {
    let url =
        reqwest::Url::parse(&format!("http://127.0.0.1{target}")).context("回调地址不合法")?;
    let mut code = None;
    let mut state = None;
    let mut error = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" | "authorization_code" => code = Some(value.to_string()),
            "state" => state = Some(value.to_string()),
            "error" => error = Some(value.to_string()),
            "error_description" | "message" => error = Some(value.to_string()),
            _ => {}
        }
    }
    if let Some(error) = error {
        bail!("小浣熊登录未完成：{error}");
    }
    if let Some(state) = state
        && !expected_state.is_empty()
        && state != expected_state
    {
        bail!("小浣熊回调的 state 与当前登录会话不匹配，请重新发起");
    }
    Ok(code.filter(|value| !value.is_empty()))
}

async fn write_browser_redirect(
    stream: &mut tokio::net::TcpStream,
    _failed: bool,
) -> std::io::Result<()> {
    // 302 回小浣熊首页，浏览器不会渲染任何本机页面。
    let response = "HTTP/1.1 302 Found\r\nLocation: https://xiaohuanxiong.com/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::parse_callback;

    const STATE: &str = "a5f1c0d2e9b74863140b7c92f5d8a16e2c4b93f07a1d6e8c3b5f9204d7e1a6c8";

    #[test]
    fn callback_extracts_code_and_checks_state() {
        let target = format!("/auth/callback?code=abc123&state={STATE}");
        assert_eq!(parse_callback(&target, STATE).unwrap().unwrap(), "abc123");
    }

    #[test]
    fn callback_rejects_foreign_state() {
        let target = format!("/auth/callback?code=abc123&state={}", "b".repeat(64));
        assert!(parse_callback(&target, STATE).is_err());
    }

    #[test]
    fn callback_without_code_is_not_done() {
        assert!(
            parse_callback(&format!("/auth/callback?state={STATE}"), STATE)
                .unwrap()
                .is_none()
        );
    }
}
