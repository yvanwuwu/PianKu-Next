use crate::jsonio::{atomic_write as atomic_write_json, load_or_default as load_json_or_default};
use crate::logger::{log_error, log_info};
use crate::model::now_unix;
use crate::player::open_external_url;
use crate::secrets;
use crate::store::ensure_library_id;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

pub const CTRL_RUNNING: u8 = 0;
pub const CTRL_PAUSED: u8 = 1;
pub const CTRL_CANCELLED: u8 = 2;

const SESSIONS_FILENAME: &str = "gdrive_uploads.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedUploadSession {
    pub upload_uri: String,
    pub total_bytes: u64,
    pub bytes_sent: u64,
    pub remote_path: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SavedUploadSessionsFile {
    #[serde(default)]
    pub sessions: BTreeMap<String, SavedUploadSession>,
}

fn sessions_file_path(_library_root: &Path) -> PathBuf {
    crate::config::portable_data_dir().join(SESSIONS_FILENAME)
}

pub fn load_saved_sessions(
    library_root: &Path,
) -> anyhow::Result<BTreeMap<String, SavedUploadSession>> {
    let f: SavedUploadSessionsFile = load_json_or_default(&sessions_file_path(library_root))?;
    Ok(f.sessions)
}

fn upsert_saved_session(library_root: &Path, code: &str, sess: SavedUploadSession) {
    let p = sessions_file_path(library_root);
    let mut f: SavedUploadSessionsFile = match load_json_or_default(&p) {
        Ok(f) => f,
        Err(e) => {
            log_error("gdrive", format!("{e:#}"));
            return;
        }
    };
    f.sessions.insert(code.to_ascii_uppercase(), sess);
    let _ = atomic_write_json(&p, &f);
}

pub fn remove_saved_session(library_root: &Path, code: &str) -> Option<SavedUploadSession> {
    let p = sessions_file_path(library_root);
    let mut f: SavedUploadSessionsFile = match load_json_or_default(&p) {
        Ok(f) => f,
        Err(e) => {
            log_error("gdrive", format!("{e:#}"));
            return None;
        }
    };
    let removed = f.sessions.remove(&code.to_ascii_uppercase());
    if removed.is_some() {
        let _ = atomic_write_json(&p, &f);
    }
    removed
}

/// Abort a paused/saved resumable upload session: delete partial upload on Google Drive
/// and remove it from `.library/gdrive_uploads.json`.
pub async fn abort_saved_session(library_root: &Path, code: &str) {
    if let Some(sess) = remove_saved_session(library_root, code)
        && !sess.upload_uri.is_empty()
    {
        let proxy = load_auth(library_root)
            .map(|a| a.proxy_url)
            .unwrap_or_default();
        if let Ok(client) = build_http_client(&proxy) {
            let _ = client.delete(&sess.upload_uri).send().await;
        }
    }
}

pub enum UploadOutcome {
    Completed {
        file_id: String,
        remote_path: String,
        verified_size: u64,
    },
    Paused {
        bytes_sent: u64,
        total_bytes: u64,
    },
}

const AUTH_FILENAME: &str = "gdrive_auth.json";
/// Bytes per resumable-upload request. Must be a multiple of 256 KiB. Large chunks keep
/// the connection busy (fewer round trips); the body is streamed from disk, so memory use
/// stays at one small read buffer regardless of the chunk size.
const CHUNK_SIZE: u64 = 64 * 1024 * 1024;
/// Read buffer for streaming a chunk from disk.
const READ_BUF: usize = 1024 * 1024;

static TOKEN_REFRESH_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn token_lock() -> &'static Mutex<()> {
    TOKEN_REFRESH_LOCK.get_or_init(|| Mutex::new(()))
}

/// Google Drive settings for one library.
///
/// Only the non-secret fields are persisted to `.library/gdrive_auth.json`. The secret
/// fields are `skip_serializing`: they are still *read* from legacy files (so old
/// plaintext secrets can be migrated), but are only ever *written* to the OS keychain
/// via [`GDriveSecrets`]. A lost external drive therefore never leaks Drive access.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GDriveAuthFile {
    #[serde(default)]
    pub client_id: String,
    #[serde(default, skip_serializing)]
    pub client_secret: String,
    #[serde(default = "default_root_folder")]
    pub root_folder: String,
    #[serde(default)]
    pub proxy_url: String,
    #[serde(default, skip_serializing)]
    pub access_token: String,
    #[serde(default, skip_serializing)]
    pub refresh_token: String,
    #[serde(default, skip_serializing)]
    pub expires_at: u64,
    #[serde(default)]
    pub account_email: String,
}

/// Secret part of [`GDriveAuthFile`], stored as one JSON blob in the OS keychain.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
///
/// Only long-lived, short secrets go here. The access token (up to 2 KB, valid ~1 h) is
/// kept in memory only: Windows Credential Manager caps a credential at 2560 bytes
/// (UTF-16), which a long access token could exceed.
struct GDriveSecrets {
    #[serde(default)]
    client_secret: String,
    #[serde(default)]
    refresh_token: String,
}

impl GDriveSecrets {
    fn is_empty(&self) -> bool {
        self.client_secret.is_empty() && self.refresh_token.is_empty()
    }
}

/// In-memory access token cache: library_id -> (access_token, expires_at).
static ACCESS_TOKENS: std::sync::Mutex<BTreeMap<String, (String, u64)>> =
    std::sync::Mutex::new(BTreeMap::new());

fn cached_access_token(library_id: &str) -> (String, u64) {
    ACCESS_TOKENS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(library_id)
        .cloned()
        .unwrap_or_default()
}

fn cache_access_token(library_id: &str, token: &str, expires_at: u64) {
    let mut m = ACCESS_TOKENS.lock().unwrap_or_else(|p| p.into_inner());
    if token.is_empty() {
        m.remove(library_id);
    } else {
        m.insert(library_id.to_string(), (token.to_string(), expires_at));
    }
}

fn default_root_folder() -> String {
    "PianKu".to_string()
}

impl Default for GDriveAuthFile {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            client_secret: String::new(),
            root_folder: default_root_folder(),
            proxy_url: String::new(),
            access_token: String::new(),
            refresh_token: String::new(),
            expires_at: 0,
            account_email: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GDriveStatus {
    pub configured: bool,
    pub authorized: bool,
    pub client_id: String,
    pub has_client_secret: bool,
    pub root_folder: String,
    pub proxy_url: String,
    pub account_email: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadProgressPayload {
    pub code: String,
    /// "preparing" | "uploading" | "verifying" | "cleaning" | "done" | "error" | "cancelled"
    pub stage: String,
    pub bytes_sent: u64,
    pub total_bytes: u64,
    pub percent: f64,
    pub speed_bps: u64,
    pub eta_secs: u64,
    pub message: String,
}

pub fn auth_file_path(_library_root: &Path) -> PathBuf {
    crate::config::portable_data_dir().join(AUTH_FILENAME)
}

fn load_secrets(key: &str) -> anyhow::Result<GDriveSecrets> {
    match secrets::get(key)? {
        Some(raw) => serde_json::from_str(&raw)
            .map_err(|e| anyhow::anyhow!("钥匙串中的 Google Drive 凭据格式损坏，请重新授权: {e}")),
        None => Ok(GDriveSecrets::default()),
    }
}

/// Load settings from `.library/gdrive_auth.json` merged with secrets from the keychain.
///
/// One-time migration: if the drive file still contains plaintext secrets (written by an
/// older version), they are moved into the keychain and the file is rewritten without them.
pub fn load_auth(library_root: &Path) -> anyhow::Result<GDriveAuthFile> {
    let _ = library_root;
    let u = crate::config::load_unified_settings();
    let mut auth: GDriveAuthFile = if u.gdrive.is_object() {
        serde_json::from_value(u.gdrive).unwrap_or_default()
    } else {
        GDriveAuthFile::default()
    };
    if auth.root_folder.trim().is_empty() {
        auth.root_folder = default_root_folder();
    }

    let legacy = GDriveSecrets {
        client_secret: std::mem::take(&mut auth.client_secret),
        refresh_token: std::mem::take(&mut auth.refresh_token),
    };
    // Legacy access tokens on disk are simply dropped (they expire within an hour).
    let legacy_had_access = !std::mem::take(&mut auth.access_token).is_empty();
    auth.expires_at = 0;
    let library_id = ensure_library_id(library_root)?;
    let key = secrets::gdrive_key(&library_id);
    let mut sec = load_secrets(&key)?;

    if !legacy.is_empty() || legacy_had_access {
        if sec.is_empty() {
            sec = legacy;
            secrets::set(&key, &serde_json::to_string(&sec)?)?;
        }
        // Rewrite the drive file without secrets (secret fields are skip_serializing).
        save_auth(library_root, &auth)?;
        log_info(
            "gdrive",
            "已将 Google Drive 凭据从移动硬盘迁移到本机系统钥匙串",
        );
    }

    auth.client_secret = sec.client_secret;
    auth.refresh_token = sec.refresh_token;
    let (access_token, expires_at) = cached_access_token(&library_id);
    auth.access_token = access_token;
    auth.expires_at = expires_at;
    Ok(auth)
}

/// Persist non-secret fields to the drive and secrets to the keychain.
pub fn save_auth(library_root: &Path, auth: &GDriveAuthFile) -> anyhow::Result<()> {
    let library_id = ensure_library_id(library_root)?;
    let key = secrets::gdrive_key(&library_id);
    cache_access_token(&library_id, &auth.access_token, auth.expires_at);
    let sec = GDriveSecrets {
        client_secret: auth.client_secret.clone(),
        refresh_token: auth.refresh_token.clone(),
    };
    if sec.is_empty() {
        secrets::delete(&key)?;
    } else {
        secrets::set(&key, &serde_json::to_string(&sec)?)?;
    }
    let val = serde_json::to_value(auth)?;
    crate::config::update_unified_settings(|u| {
        u.gdrive = val;
    })
}

pub fn get_gdrive_status(library_root: &Path) -> anyhow::Result<GDriveStatus> {
    let auth = load_auth(library_root)?;
    Ok(GDriveStatus {
        configured: !auth.client_id.trim().is_empty() && !auth.client_secret.trim().is_empty(),
        authorized: !auth.refresh_token.trim().is_empty(),
        client_id: auth.client_id,
        has_client_secret: !auth.client_secret.trim().is_empty(),
        root_folder: auth.root_folder,
        proxy_url: auth.proxy_url,
        account_email: auth.account_email,
    })
}

pub fn save_gdrive_config(
    library_root: &Path,
    client_id: &str,
    client_secret: Option<&str>,
    root_folder: &str,
    proxy_url: &str,
) -> anyhow::Result<GDriveStatus> {
    let mut auth = load_auth(library_root)?;
    let new_cid = client_id.trim().to_string();
    if new_cid != auth.client_id {
        // Client ID changed -> invalidate old tokens
        auth.access_token.clear();
        auth.refresh_token.clear();
        auth.expires_at = 0;
        auth.account_email.clear();
    }
    auth.client_id = new_cid;
    if let Some(sec) = client_secret {
        let trimmed = sec.trim();
        if !trimmed.is_empty() {
            auth.client_secret = trimmed.to_string();
        }
    }
    let rf = root_folder.trim();
    auth.root_folder = if rf.is_empty() {
        default_root_folder()
    } else {
        rf.to_string()
    };
    auth.proxy_url = proxy_url.trim().to_string();
    save_auth(library_root, &auth)?;
    get_gdrive_status(library_root)
}

pub fn logout_gdrive(library_root: &Path) -> anyhow::Result<GDriveStatus> {
    let mut auth = load_auth(library_root)?;
    auth.access_token.clear();
    auth.refresh_token.clear();
    auth.expires_at = 0;
    auth.account_email.clear();
    save_auth(library_root, &auth)?;
    get_gdrive_status(library_root)
}

pub fn build_http_client(proxy_url: &str) -> anyhow::Result<reqwest::Client> {
    static CLIENTS: OnceLock<std::sync::Mutex<std::collections::HashMap<String, reqwest::Client>>> =
        OnceLock::new();
    let p = proxy_url.trim().to_string();
    let cache = CLIENTS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(c) = guard.get(&p)
    {
        return Ok(c.clone());
    }

    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .pool_idle_timeout(Duration::from_secs(60));
    if !p.is_empty() {
        let proxy =
            reqwest::Proxy::all(&p).map_err(|e| anyhow::anyhow!("代理地址格式无效 ({p}): {e}"))?;
        builder = builder.proxy(proxy);
    }
    let client = builder
        .build()
        .map_err(|e| anyhow::anyhow!("初始化 HTTP 客户端失败: {e}"))?;
    if let Ok(mut guard) = cache.lock() {
        guard.insert(p, client.clone());
    }
    Ok(client)
}

#[derive(Deserialize)]
struct TokenResp {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: u64,
}

#[derive(Deserialize)]
struct UserInfoResp {
    #[serde(default)]
    email: String,
}

/// Interactive desktop loopback OAuth2 flow: opens system browser, waits for callback on
/// `http://127.0.0.1:<port>/oauth2callback`, exchanges code for tokens, and saves them.
pub async fn authorize_interactive(library_root: &Path) -> anyhow::Result<GDriveStatus> {
    let mut auth = load_auth(library_root)?;
    if auth.client_id.trim().is_empty() || auth.client_secret.trim().is_empty() {
        anyhow::bail!("请先填写 Google Cloud 的 Client ID 和 Client Secret 并保存");
    }

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| anyhow::anyhow!("无法绑定本地回调端口: {e}"))?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/oauth2callback");

    let scope =
        "https://www.googleapis.com/auth/drive.file https://www.googleapis.com/auth/userinfo.email";
    let auth_url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent",
        urlencoding::encode(auth.client_id.trim()),
        urlencoding::encode(&redirect_uri),
        urlencoding::encode(scope),
    );

    open_external_url(&auth_url).map_err(|e| anyhow::anyhow!(e))?;

    // Wait up to 3 minutes for the browser callback
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(180), listener.accept())
        .await
        .map_err(|_| anyhow::anyhow!("等待浏览器授权超时（3 分钟），请重试"))??;

    let mut buf = vec![0u8; 8192];
    let n = socket.read(&mut buf).await?;
    let req_str = String::from_utf8_lossy(&buf[..n]);
    let first_line = req_str.lines().next().unwrap_or("");
    let path_and_query = first_line.split_whitespace().nth(1).unwrap_or("");

    let mut code: Option<String> = None;
    let mut oauth_err: Option<String> = None;
    if let Some((_, query)) = path_and_query.split_once('?') {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == "code" {
                    code = Some(urlencoding::decode(v).unwrap_or_default().into_owned());
                } else if k == "error" {
                    oauth_err = Some(urlencoding::decode(v).unwrap_or_default().into_owned());
                }
            }
        }
    }

    let html = if code.is_some() {
        "<!doctype html><html><head><meta charset='utf-8'><title>PianKu 授权成功</title></head>\
         <body style='background:#0f172a;color:#e2e8f0;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0'>\
         <div style='text-align:center'><h2>✅ Google Drive 授权成功</h2><p>可以关闭此页面并返回 PianKu。</p></div></body></html>"
    } else {
        "<!doctype html><html><head><meta charset='utf-8'><title>PianKu 授权失败</title></head>\
         <body style='background:#0f172a;color:#fca5a5;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0'>\
         <div style='text-align:center'><h2>❌ 授权未完成</h2><p>请返回 PianKu 重试。</p></div></body></html>"
    };
    let http_resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        html.len(),
        html
    );
    let _ = socket.write_all(http_resp.as_bytes()).await;
    let _ = socket.shutdown().await;

    if let Some(err) = oauth_err {
        anyhow::bail!("Google 授权被拒绝或失败: {err}");
    }
    let auth_code = code.ok_or_else(|| anyhow::anyhow!("回调中未收到授权码"))?;

    let client = build_http_client(&auth.proxy_url)?;
    let resp = client
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("code", auth_code.as_str()),
            ("client_id", auth.client_id.trim()),
            ("client_secret", auth.client_secret.trim()),
            ("redirect_uri", redirect_uri.as_str()),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("请求 Google Token 接口失败（请检查代理设置）: {e}"))?;

    if !resp.status().is_success() {
        let txt = resp.text().await.unwrap_or_default();
        anyhow::bail!("换取 Token 失败: {txt}");
    }
    let tok: TokenResp = resp.json().await?;
    auth.access_token = tok.access_token;
    if let Some(rt) = tok.refresh_token
        && !rt.is_empty()
    {
        auth.refresh_token = rt;
    }
    if auth.refresh_token.is_empty() {
        anyhow::bail!("Google 未返回 refresh_token，请在账号权限页移除旧授权后重试");
    }
    auth.expires_at = now_unix() + tok.expires_in.saturating_sub(60);

    // Best-effort fetch user email
    if let Ok(u_resp) = client
        .get("https://www.googleapis.com/oauth2/v2/userinfo")
        .bearer_auth(&auth.access_token)
        .send()
        .await
        && u_resp.status().is_success()
        && let Ok(info) = u_resp.json::<UserInfoResp>().await
        && !info.email.is_empty()
    {
        auth.account_email = info.email;
    }

    save_auth(library_root, &auth)?;
    get_gdrive_status(library_root)
}

/// Obtain a valid access token (refreshing automatically when expired).
pub async fn get_valid_access_token(
    library_root: &Path,
    force_refresh: bool,
) -> anyhow::Result<(String, String)> {
    let _guard = token_lock().lock().await;
    let mut auth = load_auth(library_root)?;
    if auth.refresh_token.trim().is_empty() {
        anyhow::bail!("尚未授权 Google Drive，请先在设置中完成登录授权");
    }

    let now = now_unix();
    if !force_refresh && !auth.access_token.is_empty() && auth.expires_at > now + 90 {
        return Ok((auth.access_token, auth.proxy_url));
    }

    let client = build_http_client(&auth.proxy_url)?;
    let resp = client
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("client_id", auth.client_id.trim()),
            ("client_secret", auth.client_secret.trim()),
            ("refresh_token", auth.refresh_token.trim()),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("刷新 Google Drive Token 失败（请检查代理）: {e}"))?;

    if !resp.status().is_success() {
        let txt = resp.text().await.unwrap_or_default();
        anyhow::bail!("Google Drive 授权已失效，请在设置中重新授权: {txt}");
    }
    let tok: TokenResp = resp.json().await?;
    auth.access_token = tok.access_token.clone();
    auth.expires_at = now_unix() + tok.expires_in.saturating_sub(60);
    let _ = save_auth(library_root, &auth);

    Ok((auth.access_token, auth.proxy_url))
}

#[derive(Deserialize)]
struct DriveFileList {
    #[serde(default)]
    files: Vec<DriveFileRef>,
}

#[derive(Deserialize)]
struct DriveFileRef {
    id: String,
    #[serde(default)]
    size: Option<String>,
}

fn escape_q(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

async fn ensure_folder(
    client: &reqwest::Client,
    token: &str,
    name: &str,
    parent_id: Option<&str>,
) -> anyhow::Result<String> {
    let mut q = format!(
        "name = '{}' and mimeType = 'application/vnd.google-apps.folder' and trashed = false",
        escape_q(name)
    );
    if let Some(pid) = parent_id {
        q.push_str(&format!(" and '{}' in parents", escape_q(pid)));
    } else {
        q.push_str(" and 'root' in parents");
    }

    let url = format!(
        "https://www.googleapis.com/drive/v3/files?q={}&fields=files(id,name)&pageSize=5",
        urlencoding::encode(&q)
    );
    let resp = client.get(&url).bearer_auth(token).send().await?;
    if !resp.status().is_success() {
        let txt = resp.text().await.unwrap_or_default();
        anyhow::bail!("查询网盘目录失败: {txt}");
    }
    let list: DriveFileList = resp.json().await?;
    if let Some(first) = list.files.first() {
        return Ok(first.id.clone());
    }

    let mut body = serde_json::json!({
        "name": name,
        "mimeType": "application/vnd.google-apps.folder"
    });
    if let Some(pid) = parent_id {
        body["parents"] = serde_json::json!([pid]);
    }
    let create_resp = client
        .post("https://www.googleapis.com/drive/v3/files?fields=id")
        .bearer_auth(token)
        .json(&body)
        .send()
        .await?;
    if !create_resp.status().is_success() {
        let txt = create_resp.text().await.unwrap_or_default();
        anyhow::bail!("创建网盘目录 {name} 失败: {txt}");
    }
    let created: DriveFileRef = create_resp.json().await?;
    Ok(created.id)
}

/// Parse Google Drive's `Range: bytes=0-41943039` response header from a 308 status query
/// and return the next byte offset to upload (`41943040`).
fn parse_gdrive_uploaded_offset(range_header: Option<&str>) -> u64 {
    let Some(s) = range_header else {
        return 0;
    };
    let s = s.trim().strip_prefix("bytes=").unwrap_or(s.trim());
    if let Some((_, end_s)) = s.split_once('-')
        && let Ok(end_byte) = end_s.trim().parse::<u64>()
    {
        return end_byte.saturating_add(1);
    }
    0
}

/// Ask Drive how much of a resumable session it has stored.
/// `Ok(Some(offset))` = still incomplete, `Ok(None)` = upload already complete.
async fn query_upload_offset(
    client: &reqwest::Client,
    upload_uri: &str,
    total_bytes: u64,
) -> anyhow::Result<Option<u64>> {
    let resp = client
        .put(upload_uri)
        .header("Content-Length", "0")
        .header("Content-Range", format!("bytes */{total_bytes}"))
        .send()
        .await?;
    match resp.status().as_u16() {
        308 => Ok(Some(parse_gdrive_uploaded_offset(
            resp.headers()
                .get(reqwest::header::RANGE)
                .and_then(|v| v.to_str().ok()),
        ))),
        200 | 201 => Ok(None),
        s => anyhow::bail!("查询上传进度失败 (HTTP {s})"),
    }
}

/// Request body streaming `len` bytes of `path` from `offset`, counting bytes handed to
/// the HTTP client in `sent`.
async fn file_range_body(
    path: &Path,
    offset: u64,
    len: u64,
    sent: Arc<AtomicU64>,
) -> anyhow::Result<reqwest::Body> {
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let reader = file.take(len);
    let stream = futures_util::stream::unfold((reader, sent), |(mut reader, sent)| async move {
        let mut buf = vec![0u8; READ_BUF];
        match reader.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                sent.fetch_add(n as u64, Ordering::Relaxed);
                Some((Ok::<_, std::io::Error>(buf), (reader, sent)))
            }
            Err(e) => Some((Err(e), (reader, sent))),
        }
    });
    Ok(reqwest::Body::wrap_stream(stream))
}

/// Upload a local video file to Google Drive (`{root_folder}/{actress}/{filename}`)
/// using resumable chunked upload with real-time progress callbacks, pause/resume
/// (persisted across restarts in `.library/gdrive_uploads.json`), and cancellation.
pub async fn upload_video_resumable<F>(
    library_root: &Path,
    code: &str,
    actress: &str,
    local_path: &Path,
    control: Arc<AtomicU8>,
    mut on_progress: F,
) -> anyhow::Result<UploadOutcome>
where
    F: FnMut(UploadProgressPayload),
{
    if !local_path.is_file() {
        anyhow::bail!("本地视频文件不存在: {}", local_path.display());
    }
    let meta = tokio::fs::metadata(local_path).await?;
    let total_bytes = meta.len();
    if total_bytes == 0 {
        anyhow::bail!("本地视频文件为空，无法上传");
    }

    let file_name = local_path
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{code}.mp4"));

    let emit = |cb: &mut F, stage: &str, sent: u64, speed: u64, eta: u64, msg: &str| {
        let pct = if total_bytes > 0 {
            ((sent as f64 / total_bytes as f64) * 100.0).min(100.0)
        } else {
            0.0
        };
        cb(UploadProgressPayload {
            code: code.to_string(),
            stage: stage.to_string(),
            bytes_sent: sent,
            total_bytes,
            percent: (pct * 10.0).round() / 10.0,
            speed_bps: speed,
            eta_secs: eta,
            message: msg.to_string(),
        });
    };

    emit(
        &mut on_progress,
        "preparing",
        0,
        0,
        0,
        "正在校验授权并检查断点续传状态...",
    );

    let (token, proxy_url) = get_valid_access_token(library_root, false).await?;
    let auth = load_auth(library_root)?;
    let client = build_http_client(&proxy_url)?;

    let root_name = if auth.root_folder.trim().is_empty() {
        "PianKu".to_string()
    } else {
        auth.root_folder.trim().to_string()
    };
    let actress_folder = if actress.trim().is_empty() {
        "未分类".to_string()
    } else {
        actress.trim().to_string()
    };
    let default_remote_path = format!("{root_name}/{actress_folder}/{file_name}");

    // Try resuming an existing saved upload session if one matches `code` + `total_bytes`
    let mut upload_uri: Option<String> = None;
    let mut offset: u64 = 0;
    let mut remote_path = default_remote_path.clone();
    let mut uploaded_file_ref: Option<DriveFileRef> = None;

    if let Some(saved) = load_saved_sessions(library_root)?.get(&code.to_ascii_uppercase())
        && saved.total_bytes == total_bytes
        && !saved.upload_uri.is_empty()
        && let Ok(qresp) = client
            .put(&saved.upload_uri)
            .header("Content-Length", "0")
            .header("Content-Range", format!("bytes */{total_bytes}"))
            .send()
            .await
    {
        let st = qresp.status().as_u16();
        if st == 308 {
            let resumed_off = parse_gdrive_uploaded_offset(
                qresp
                    .headers()
                    .get(reqwest::header::RANGE)
                    .and_then(|v| v.to_str().ok()),
            );
            if resumed_off < total_bytes {
                upload_uri = Some(saved.upload_uri.clone());
                offset = resumed_off;
                if !saved.remote_path.is_empty() {
                    remote_path = saved.remote_path.clone();
                }
            }
        } else if st == 200 || st == 201 {
            if let Ok(fref) = qresp.json::<DriveFileRef>().await {
                upload_uri = Some(saved.upload_uri.clone());
                offset = total_bytes;
                uploaded_file_ref = Some(fref);
                if !saved.remote_path.is_empty() {
                    remote_path = saved.remote_path.clone();
                }
            }
        } else {
            // Expired or invalid session -> discard and start fresh
            remove_saved_session(library_root, code);
        }
    }

    let upload_uri = if let Some(u) = upload_uri {
        u
    } else {
        let root_id = ensure_folder(&client, &token, &root_name, None).await?;
        let sub_id = ensure_folder(&client, &token, &actress_folder, Some(&root_id)).await?;

        let q = format!(
            "name = '{}' and '{}' in parents and trashed = false",
            escape_q(&file_name),
            escape_q(&sub_id)
        );
        let check_url = format!(
            "https://www.googleapis.com/drive/v3/files?q={}&fields=files(id)&pageSize=1",
            urlencoding::encode(&q)
        );
        let existing_id = if let Ok(r) = client.get(&check_url).bearer_auth(&token).send().await {
            if r.status().is_success() {
                r.json::<DriveFileList>()
                    .await
                    .ok()
                    .and_then(|l| l.files.into_iter().next().map(|f| f.id))
            } else {
                None
            }
        } else {
            None
        };

        let ctrl = control.load(Ordering::Relaxed);
        if ctrl == CTRL_CANCELLED {
            anyhow::bail!("已取消上传");
        }
        if ctrl == CTRL_PAUSED {
            return Ok(UploadOutcome::Paused {
                bytes_sent: 0,
                total_bytes,
            });
        }

        let init_resp = if let Some(ref eid) = existing_id {
            client
                .patch(format!(
                    "https://www.googleapis.com/upload/drive/v3/files/{eid}?uploadType=resumable&fields=id,size"
                ))
                .bearer_auth(&token)
                .header("X-Upload-Content-Type", "video/mp4")
                .header("X-Upload-Content-Length", total_bytes.to_string())
                .json(&serde_json::json!({ "name": file_name }))
                .send()
                .await?
        } else {
            client
                .post("https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable&fields=id,size")
                .bearer_auth(&token)
                .header("X-Upload-Content-Type", "video/mp4")
                .header("X-Upload-Content-Length", total_bytes.to_string())
                .json(&serde_json::json!({
                    "name": file_name,
                    "parents": [sub_id]
                }))
                .send()
                .await?
        };

        if !init_resp.status().is_success() {
            let txt = init_resp.text().await.unwrap_or_default();
            anyhow::bail!("创建 Google Drive 分片上传会话失败: {txt}");
        }
        let new_uri = init_resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| anyhow::anyhow!("Google Drive 未返回上传会话地址"))?
            .to_string();

        upsert_saved_session(
            library_root,
            code,
            SavedUploadSession {
                upload_uri: new_uri.clone(),
                total_bytes,
                bytes_sent: 0,
                remote_path: remote_path.clone(),
                updated_at: now_unix(),
            },
        );
        new_uri
    };

    let session_start_offset = offset;
    let started = Instant::now();

    emit(
        &mut on_progress,
        "uploading",
        offset,
        0,
        0,
        if offset > 0 {
            "断点续传中..."
        } else {
            "开始上传到 Google Drive..."
        },
    );

    let save_session = |sent: u64| {
        upsert_saved_session(
            library_root,
            code,
            SavedUploadSession {
                upload_uri: upload_uri.clone(),
                total_bytes,
                bytes_sent: sent,
                remote_path: remote_path.clone(),
                updated_at: now_unix(),
            },
        );
    };
    let speed_eta = |sent: u64| {
        let elapsed = started.elapsed().as_secs_f64().max(0.1);
        let speed = (sent.saturating_sub(session_start_offset) as f64 / elapsed) as u64;
        let rem = total_bytes.saturating_sub(sent);
        (speed, rem.checked_div(speed).unwrap_or(0))
    };

    let mut failures = 0u64;
    while offset < total_bytes && uploaded_file_ref.is_none() {
        match control.load(Ordering::Relaxed) {
            CTRL_CANCELLED => {
                let _ = client.delete(&upload_uri).send().await;
                remove_saved_session(library_root, code);
                anyhow::bail!("已取消上传");
            }
            CTRL_PAUSED => {
                save_session(offset);
                return Ok(UploadOutcome::Paused {
                    bytes_sent: offset,
                    total_bytes,
                });
            }
            _ => {}
        }

        let len = (total_bytes - offset).min(CHUNK_SIZE);
        let chunk_end = offset + len - 1;
        let sent_in_chunk = Arc::new(AtomicU64::new(0));
        let body = file_range_body(local_path, offset, len, Arc::clone(&sent_in_chunk)).await?;
        let request = client
            .put(&upload_uri)
            .header("Content-Length", len.to_string())
            .header(
                "Content-Range",
                format!("bytes {offset}-{chunk_end}/{total_bytes}"),
            )
            .header("Content-Type", "video/mp4")
            .body(body)
            .send();
        tokio::pin!(request);

        // Drive the request while reporting progress and watching pause / cancel.
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        let res = loop {
            tokio::select! {
                r = &mut request => break Some(r),
                _ = tick.tick() => {
                    if control.load(Ordering::Relaxed) != CTRL_RUNNING {
                        break None; // abort this request; the loop head handles it
                    }
                    let sent = offset + sent_in_chunk.load(Ordering::Relaxed).min(len);
                    let (speed, eta) = speed_eta(sent);
                    emit(&mut on_progress, "uploading", sent, speed, eta, "上传中...");
                }
            }
        };
        let Some(res) = res else {
            // Paused / cancelled mid-chunk: ask Drive what it kept so a resume is exact.
            if let Ok(Some(off)) = query_upload_offset(&client, &upload_uri, total_bytes).await {
                offset = off;
            }
            continue;
        };

        let status = match &res {
            Ok(resp) => resp.status().as_u16(),
            Err(_) => 0,
        };
        match res {
            Ok(resp) if status == 308 => {
                failures = 0;
                // Drive reports what it actually stored; trust it over our count.
                offset = match resp
                    .headers()
                    .get(reqwest::header::RANGE)
                    .and_then(|v| v.to_str().ok())
                {
                    Some(r) => parse_gdrive_uploaded_offset(Some(r)),
                    None => offset + len,
                };
                save_session(offset);
                let (speed, eta) = speed_eta(offset);
                emit(
                    &mut on_progress,
                    "uploading",
                    offset,
                    speed,
                    eta,
                    "上传中...",
                );
            }
            Ok(resp) if status == 200 || status == 201 => {
                let fref: DriveFileRef = resp.json().await?;
                uploaded_file_ref = Some(fref);
                offset = total_bytes;
                let (speed, _) = speed_eta(total_bytes);
                emit(
                    &mut on_progress,
                    "verifying",
                    total_bytes,
                    speed,
                    0,
                    "上传完成，正在校验云端文件...",
                );
            }
            other => {
                failures += 1;
                let retryable = status == 0 || status == 429 || status >= 500;
                if !retryable || failures > 3 {
                    save_session(offset);
                    return Err(match other {
                        Ok(resp) => {
                            let txt = resp.text().await.unwrap_or_default();
                            anyhow::anyhow!("分片上传失败 (HTTP {status}): {txt}")
                        }
                        Err(e) => anyhow::anyhow!("网络中断，上传已保留断点（可点继续上传）: {e}"),
                    });
                }
                tokio::time::sleep(Duration::from_secs(failures * 2)).await;
                // Part of the chunk may have landed; continue from what Drive has.
                match query_upload_offset(&client, &upload_uri, total_bytes).await {
                    Ok(Some(off)) => offset = off,
                    Ok(None) => {
                        // Drive says the upload is already complete.
                        offset = total_bytes;
                    }
                    Err(_) => {}
                }
            }
        }
    }

    if uploaded_file_ref.is_none() && offset >= total_bytes {
        // Completed during a status query (e.g. after a retry); fetch the file reference.
        let resp = client
            .put(&upload_uri)
            .header("Content-Length", "0")
            .header("Content-Range", format!("bytes */{total_bytes}"))
            .send()
            .await?;
        if resp.status().is_success() {
            uploaded_file_ref = Some(resp.json().await?);
        }
    }

    let fref = uploaded_file_ref
        .ok_or_else(|| anyhow::anyhow!("上传结束但未收到 Google Drive 文件 ID"))?;

    // Verify cloud file size matches local file size 100%
    let verified_size = if let Some(sz) = fref.size.as_deref().and_then(|s| s.parse::<u64>().ok()) {
        sz
    } else {
        let verify_resp = client
            .get(format!(
                "https://www.googleapis.com/drive/v3/files/{}?fields=id,size",
                fref.id
            ))
            .bearer_auth(&token)
            .send()
            .await?;
        if !verify_resp.status().is_success() {
            anyhow::bail!("无法校验云端文件大小，为安全起见未删除本地文件");
        }
        let v: DriveFileRef = verify_resp.json().await?;
        v.size
            .as_deref()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
    };

    if verified_size != total_bytes {
        anyhow::bail!(
            "云端文件大小校验不一致（本地 {} 字节，云端 {} 字节），已保留本地文件",
            total_bytes,
            verified_size
        );
    }

    remove_saved_session(library_root, code);
    Ok(UploadOutcome::Completed {
        file_id: fref.id,
        remote_path,
        verified_size,
    })
}

/// Delete a file from Google Drive (moves to Drive trash or permanently deletes).
pub async fn delete_drive_file(library_root: &Path, file_id: &str) -> anyhow::Result<()> {
    let url = format!("https://www.googleapis.com/drive/v3/files/{file_id}");
    for force_refresh in [false, true] {
        let (token, proxy_url) = get_valid_access_token(library_root, force_refresh).await?;
        let client = build_http_client(&proxy_url)?;
        let resp = client.delete(&url).bearer_auth(&token).send().await?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED && !force_refresh {
            continue;
        }
        // 204 No Content or 404 Not Found (already deleted) are both clean success
        if status.is_success() || status == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        let txt = resp.text().await.unwrap_or_default();
        anyhow::bail!("删除 Google Drive 文件失败 (HTTP {status}): {txt}");
    }
    anyhow::bail!("Google Drive 认证失败")
}

/// Fetch a Range-capable streaming response from Google Drive API v3 for playback.
pub async fn fetch_drive_range_stream(
    library_root: &Path,
    file_id: &str,
    range_header: Option<&str>,
) -> anyhow::Result<reqwest::Response> {
    let url = format!("https://www.googleapis.com/drive/v3/files/{file_id}?alt=media");

    for force_refresh in [false, true] {
        let (token, proxy_url) = get_valid_access_token(library_root, force_refresh).await?;
        let client = build_http_client(&proxy_url)?;
        let mut req = client.get(&url).bearer_auth(&token);
        if let Some(r) = range_header {
            req = req.header(reqwest::header::RANGE, r);
        }
        let resp = req.send().await?;
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED && !force_refresh {
            continue;
        }
        return Ok(resp);
    }
    anyhow::bail!("Google Drive 认证失败")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GDriveRemoteItem {
    pub file_id: String,
    pub name: String,
    pub size_bytes: u64,
    pub modified_time: Option<String>,
    pub folder_path: String,
}

#[derive(Debug, Deserialize)]
struct DriveFileEntry {
    id: String,
    name: String,
    #[serde(rename = "mimeType", default)]
    mime_type: String,
    size: Option<String>,
    #[serde(rename = "modifiedTime")]
    modified_time: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DriveListResponse {
    files: Vec<DriveFileEntry>,
    #[serde(rename = "nextPageToken", default)]
    next_page_token: Option<String>,
}

async fn list_folder_children(
    client: &reqwest::Client,
    token: &str,
    folder_id: &str,
) -> anyhow::Result<Vec<DriveFileEntry>> {
    let q = format!("'{folder_id}' in parents and trashed = false");
    let mut all = Vec::new();
    let mut page_token: Option<String> = None;
    loop {
        let mut req = client
            .get("https://www.googleapis.com/drive/v3/files")
            .bearer_auth(token)
            .query(&[
                ("q", q.as_str()),
                (
                    "fields",
                    "nextPageToken,files(id,name,mimeType,size,modifiedTime)",
                ),
                ("pageSize", "1000"),
            ]);
        if let Some(ref pt) = page_token {
            req = req.query(&[("pageToken", pt.as_str())]);
        }
        let resp = req.send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            anyhow::bail!("列出 Google Drive 目录失败 (HTTP {status}): {txt}");
        }
        let parsed: DriveListResponse = resp.json().await?;
        all.extend(parsed.files);
        match parsed.next_page_token {
            Some(next) if !next.is_empty() => page_token = Some(next),
            _ => break,
        }
    }
    Ok(all)
}

/// List all files under the configured Google Drive root folder (e.g. `PianKu/`),
/// independent of any local `.library/` metadata.
pub async fn list_remote_files(library_root: &Path) -> anyhow::Result<Vec<GDriveRemoteItem>> {
    let auth = load_auth(library_root)?;
    let root_name = if auth.root_folder.trim().is_empty() {
        "PianKu".to_string()
    } else {
        auth.root_folder.trim().to_string()
    };

    let (token, proxy_url) = get_valid_access_token(library_root, false).await?;
    let client = build_http_client(&proxy_url)?;

    let escaped = root_name.replace('\'', "\\'");
    let root_q = format!(
        "name = '{escaped}' and mimeType = 'application/vnd.google-apps.folder' and 'root' in parents and trashed = false"
    );
    let root_resp = client
        .get("https://www.googleapis.com/drive/v3/files")
        .bearer_auth(&token)
        .query(&[("q", root_q.as_str()), ("fields", "files(id,name)")])
        .send()
        .await?;
    if !root_resp.status().is_success() {
        let status = root_resp.status();
        let txt = root_resp.text().await.unwrap_or_default();
        anyhow::bail!("查询 Google Drive 根目录失败 (HTTP {status}): {txt}");
    }
    let root_list: DriveListResponse = root_resp.json().await?;
    let Some(root_folder) = root_list.files.into_iter().next() else {
        return Ok(Vec::new());
    };

    let mut out = Vec::new();
    let top_entries = list_folder_children(&client, &token, &root_folder.id).await?;
    for entry in top_entries {
        if entry.mime_type == "application/vnd.google-apps.folder" {
            let sub_path = format!("{root_name}/{}", entry.name);
            let sub_entries = list_folder_children(&client, &token, &entry.id).await?;
            for sub in sub_entries {
                if sub.mime_type != "application/vnd.google-apps.folder" {
                    out.push(GDriveRemoteItem {
                        file_id: sub.id,
                        name: sub.name,
                        size_bytes: sub.size.and_then(|s| s.parse().ok()).unwrap_or(0),
                        modified_time: sub.modified_time,
                        folder_path: sub_path.clone(),
                    });
                }
            }
        } else {
            out.push(GDriveRemoteItem {
                file_id: entry.id,
                name: entry.name,
                size_bytes: entry.size.and_then(|s| s.parse().ok()).unwrap_or(0),
                modified_time: entry.modified_time,
                folder_path: root_name.clone(),
            });
        }
    }

    out.sort_by(|a, b| b.modified_time.cmp(&a.modified_time));
    Ok(out)
}
