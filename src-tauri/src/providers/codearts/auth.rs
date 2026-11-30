//! CodeArts 授权：PKCE + DPoP + 本地回调 server。
//!
//! 用户点「添加账号」后只看到华为官方登录页（在系统浏览器里），本模块在
//! `127.0.0.1` 的随机端口上等回调，拿到 code 后换临时 AK/SK 并写入本机凭证
//! 文件。**不展示任何自家登录页，也不接触用户密码。**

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

use super::model::{Credential, TokenResponse};
use super::protocol;

/// 一次登录最多等 10 分钟，与 WorkBuddy 的授权窗口保持一致。
pub const LOGIN_TTL_MS: i64 = 10 * 60 * 1000;

struct PendingLogin {
    auth_url: String,
    verifier: String,
    dpop_secret: String,
    created_at: i64,
    port: u16,
    code: Arc<Mutex<Option<String>>>,
    error: Arc<Mutex<Option<String>>>,
}

/// 管理一次进行中的 CodeArts 登录。只保存在内存里：
/// 进程重启后重新发起即可（CodeArts 的 code 一次性，持久化没有意义）。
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
    /// `switch_account` 为真时先让浏览器退出当前华为云登录态：本机已有账号时，
    /// 浏览器带着上次的会话会直接把新授权交给旧账号，用户就加不了第二个账号。
    pub async fn begin(&self, switch_account: bool) -> Result<StartAuth> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .context("无法在 127.0.0.1 上启动回调监听")?;
        let port = listener.local_addr()?.port();

        let (verifier, challenge) = protocol::pkce_pair();
        let dpop_secret = protocol::new_dpop_secret();
        let authorize_url = protocol::authorize_url(port, &challenge, &protocol::ticket());
        let auth_url = if switch_account {
            protocol::switch_account_url(&authorize_url)
        } else {
            authorize_url
        };
        let created_at = protocol::now_ms();

        let code = Arc::new(Mutex::new(None::<String>));
        let error = Arc::new(Mutex::new(None::<String>));
        let code_sink = Arc::clone(&code);
        let error_sink = Arc::clone(&error);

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
            match parse_callback(target) {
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
            verifier,
            dpop_secret,
            created_at,
            port,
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

    /// 轮询一次：拿到 code 就完成换 token + 拉资料 + 落盘。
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

    async fn complete(&self, pending: &PendingLogin, code: &str) -> Result<Account> {
        let response = protocol::exchange_code(
            &self.http,
            code,
            &pending.verifier,
            &pending.dpop_secret,
            pending.port,
        )
        .await?;
        let credential = credential_from_response(response, &pending.dpop_secret, None)?;
        let identity = protocol::identity(&self.http, &credential).await?;
        let account = build_account(&identity.uid, &identity.name, &credential);
        store::save_credential(
            Provider::CodeArts,
            &identity.uid,
            &ProviderCredential::CodeArts(credential),
        )?;
        store::upsert_account(account.clone())?;
        Ok(account)
    }

    /// 未完成登录的授权地址；前端重开窗口时用它恢复提示。
    pub fn pending_url(&self) -> Option<String> {
        self.pending
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|pending| pending.auth_url.clone()))
    }

    /// 外部窗口（iOS 应用内 WKWebView）拦截到回调后，把 code 交给同一套
    /// 换 token 流程；这里不依赖本地端口监听。
    pub fn submit_code(&self, code: &str) -> Result<()> {
        let guard = self
            .pending
            .lock()
            .map_err(|_| anyhow!("登录状态锁不可用"))?;
        let Some(pending) = guard.as_ref() else {
            bail!("没有进行中的 CodeArts 登录");
        };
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

/// 把 token 响应转成可落盘的凭证。
pub fn credential_from_response(
    response: TokenResponse,
    dpop_secret: &str,
    previous_refresh: Option<String>,
) -> Result<Credential> {
    let refresh_token = response
        .refresh_token
        .or(previous_refresh)
        .ok_or_else(|| anyhow!("华为云没有返回 refresh_token"))?;
    let expires_at = protocol::parse_expiry(&response.credentials.expiration)?;
    Ok(Credential {
        access_key_id: response.credentials.access_key_id,
        secret_access_key: response.credentials.secret_access_key,
        security_token: response.credentials.security_token,
        expires_at,
        refresh_token,
        dpop_secret: dpop_secret.to_string(),
    })
}

/// 续期护栏：距离过期 5 分钟内才刷新；刷新成功后立即写回本机凭证文件。
/// 华为的 refresh token 与 DPoP 私钥绑定，所以必须带上原来的 `dpop_secret`。
pub async fn ensure_valid(
    client: &Client,
    uid: &str,
    credential: &Credential,
) -> Result<Credential> {
    const REFRESH_MARGIN_MS: i64 = 5 * 60 * 1000;
    if credential.expires_at - protocol::now_ms() > REFRESH_MARGIN_MS {
        return Ok(credential.clone());
    }
    let response = protocol::refresh(client, &credential.refresh_token, &credential.dpop_secret)
        .await
        .context("CodeArts 凭证续期失败，请重新授权")?;
    let fresh = credential_from_response(
        response,
        &credential.dpop_secret,
        Some(credential.refresh_token.clone()),
    )?;
    store::save_credential(
        Provider::CodeArts,
        uid,
        &ProviderCredential::CodeArts(fresh.clone()),
    )?;
    Ok(fresh)
}

fn build_account(uid: &str, nickname: &str, credential: &Credential) -> Account {
    Account {
        uid: uid.to_string(),
        nickname: nickname.to_string(),
        uin: None,
        domain: "codearts".to_string(),
        provider: Provider::CodeArts,
        enabled: true,
        note: None,
        origin: Origin::BrowserAuth,
        created_at: protocol::now_ms(),
        last_refresh_at: Some(protocol::now_ms()),
        token_expires_at: Some(credential.expires_at),
        refresh_expires_at: None,
    }
}

fn take(slot: &Mutex<Option<String>>) -> Option<String> {
    slot.lock().ok().and_then(|mut guard| guard.take())
}

/// 解析 `GET /oauth/callback?code=...`；出错时返回可展示的失败原因。
fn parse_callback(target: &str) -> Result<Option<String>> {
    let url =
        reqwest::Url::parse(&format!("http://127.0.0.1{target}")).context("回调地址不合法")?;
    let mut code = None;
    let mut error = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" => code = Some(value.to_string()),
            "error" => error = Some(value.to_string()),
            "error_description" => error = Some(value.to_string()),
            _ => {}
        }
    }
    if let Some(error) = error {
        bail!("华为云登录未完成：{error}");
    }
    Ok(code.filter(|value| !value.is_empty()))
}

async fn write_browser_redirect(
    stream: &mut tokio::net::TcpStream,
    _failed: bool,
) -> std::io::Result<()> {
    // 302 直接回华为云门户，浏览器不会渲染任何本机页面。
    let location = protocol::portal_landing();
    let response = format!(
        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await
}
