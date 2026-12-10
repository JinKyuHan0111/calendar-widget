//! Google OAuth (설치형 앱용 loopback + PKCE) 와 Calendar API 호출.
//!
//! 구글 계정을 여러 개(예: 개인, 회사) 연결할 수 있다. 계정은 이메일 주소로 구분한다.
//!
//! - 클라이언트 ID/시크릿: 앱 설정 폴더의 google_client.json (저장소에는 들어가지 않음)
//! - 연결된 계정 목록: 앱 설정 폴더의 accounts.json (이메일만 저장)
//! - 리프레시 토큰: Windows 자격 증명 관리자 (계정마다 하나)
//! - 액세스 토큰: 메모리에만 보관

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{distributions::Alphanumeric, Rng};
use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const API_BASE: &str = "https://www.googleapis.com/calendar/v3";
const SCOPES: &str = "https://www.googleapis.com/auth/calendar.events https://www.googleapis.com/auth/calendar.readonly";
const KEYRING_SERVICE: &str = "calendar-widget";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

/// 프론트엔드가 "다시 로그인 필요" 상태를 알아보는 데 쓰는 오류 문자열.
pub const AUTH_REQUIRED: &str = "AUTH_REQUIRED";
/// 새 로그인 시도가 시작되어 이전 시도가 취소됐을 때의 오류 문자열.
pub const LOGIN_CANCELLED: &str = "LOGIN_CANCELLED";

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct ClientConfig {
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct StoredAccount {
    email: String,
}

#[derive(Serialize)]
pub struct AccountInfo {
    pub email: String,
    pub signed_in: bool,
}

struct Token {
    access_token: String,
    expires_at: Instant,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
}

pub struct Google {
    http: reqwest::Client,
    /// 계정(이메일)별 액세스 토큰
    tokens: Mutex<HashMap<String, Token>>,
    /// 진행 중인 로그인 시도를 취소하는 신호. 로그인을 다시 시작하면 이전 시도를 끝낸다.
    /// (구글이 "액세스 차단됨" 화면을 보여 주면 위젯으로 응답이 돌아오지 않기 때문)
    login_cancel: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

// ---------- 설정 파일 ----------

fn config_file(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    Ok(dir.join(name))
}

fn write_json<T: Serialize>(app: &AppHandle, name: &str, value: &T) -> Result<(), String> {
    let path = config_file(app, name)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

fn read_json<T: for<'de> Deserialize<'de>>(app: &AppHandle, name: &str) -> Option<T> {
    let text = std::fs::read_to_string(config_file(app, name).ok()?).ok()?;
    serde_json::from_str(&text).ok()
}

/// 빌드할 때 실행 파일에 넣어 둔 OAuth 클라이언트 (build.rs 참고)
pub fn embedded_config() -> Option<ClientConfig> {
    Some(ClientConfig {
        client_id: option_env!("GOOGLE_CLIENT_ID")?.to_owned(),
        client_secret: option_env!("GOOGLE_CLIENT_SECRET").unwrap_or("").to_owned(),
    })
}

pub fn load_config(app: &AppHandle) -> Option<ClientConfig> {
    if let Some(cfg) = embedded_config() {
        return Some(cfg);
    }
    let cfg: ClientConfig = read_json(app, "google_client.json")?;
    (!cfg.client_id.trim().is_empty()).then_some(cfg)
}

pub fn save_config(app: &AppHandle, cfg: &ClientConfig) -> Result<(), String> {
    write_json(app, "google_client.json", cfg)
}

fn load_accounts(app: &AppHandle) -> Vec<StoredAccount> {
    read_json(app, "accounts.json").unwrap_or_default()
}

fn save_accounts(app: &AppHandle, accounts: &[StoredAccount]) -> Result<(), String> {
    write_json(app, "accounts.json", &accounts)
}

pub fn list_accounts(app: &AppHandle) -> Vec<AccountInfo> {
    load_accounts(app)
        .into_iter()
        .map(|a| AccountInfo {
            signed_in: load_refresh_token(&a.email).is_some(),
            email: a.email,
        })
        .collect()
}

// ---------- 리프레시 토큰 (자격 증명 관리자) ----------

fn keyring_entry(account: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, &format!("refresh-token:{account}"))
        .map_err(|e| e.to_string())
}

fn load_refresh_token(account: &str) -> Option<String> {
    keyring_entry(account).ok()?.get_password().ok()
}

fn store_refresh_token(account: &str, token: &str) -> Result<(), String> {
    keyring_entry(account)?
        .set_password(token)
        .map_err(|e| format!("토큰 저장 실패: {e}"))
}

fn delete_refresh_token(account: &str) {
    if let Ok(entry) = keyring_entry(account) {
        let _ = entry.delete_credential();
    }
}

// ---------- 유틸 ----------

fn random_string(len: usize) -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(len)
        .map(char::from)
        .collect()
}

fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn api_url(segments: &[&str]) -> Url {
    let mut url = Url::parse(API_BASE).expect("valid base url");
    url.path_segments_mut()
        .expect("base url has path")
        .extend(segments);
    url
}

fn google_error(status: StatusCode, body: &str) -> String {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.pointer("/error_description"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| body.chars().take(200).collect());
    format!("구글 API 오류 ({}): {}", status.as_u16(), message)
}

fn new_token(tr: &TokenResponse) -> Token {
    Token {
        access_token: tr.access_token.clone(),
        expires_at: Instant::now() + Duration::from_secs(tr.expires_in.unwrap_or(3600)),
    }
}

async fn respond_html(stream: &mut tokio::net::TcpStream, title: &str, message: &str) {
    let body = format!(
        "<!DOCTYPE html><html lang=\"ko\"><head><meta charset=\"utf-8\"><title>{title}</title></head>\
         <body style=\"font-family:'Segoe UI',sans-serif;background:#1c1f26;color:#e8eaf0;\
         display:flex;align-items:center;justify-content:center;height:100vh;margin:0\">\
         <div style=\"text-align:center\"><h2>{title}</h2><p>{message}</p></div></body></html>"
    );
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// 브라우저가 loopback 주소로 돌아올 때까지 기다렸다가 인가 코드를 돌려준다.
async fn wait_for_code(listener: TcpListener, expected_state: &str) -> Result<String, String> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 8192];
        let n = stream.read(&mut buf).await.unwrap_or(0);
        let request = String::from_utf8_lossy(&buf[..n]);
        let path = request
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("/");
        let params: HashMap<String, String> = Url::parse(&format!("http://127.0.0.1{path}"))
            .map(|u| u.query_pairs().into_owned().collect())
            .unwrap_or_default();

        if let Some(error) = params.get("error") {
            respond_html(&mut stream, "로그인 취소됨", "위젯으로 돌아가 다시 시도하세요.").await;
            return Err(format!("로그인이 취소되었습니다 ({error})"));
        }
        if let Some(code) = params.get("code") {
            if params.get("state").map(String::as_str) != Some(expected_state) {
                respond_html(&mut stream, "로그인 실패", "요청이 일치하지 않습니다. 다시 시도하세요.").await;
                return Err("로그인 응답의 state 값이 일치하지 않습니다.".into());
            }
            respond_html(&mut stream, "로그인 완료", "이 탭을 닫고 위젯으로 돌아가세요.").await;
            return Ok(code.clone());
        }
        // favicon 등 다른 요청은 무시
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
    }
}

// ---------- Google 클라이언트 ----------

impl Google {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("http client"),
            tokens: Mutex::new(HashMap::new()),
            login_cancel: std::sync::Mutex::new(None),
        }
    }

    pub async fn clear_cached_tokens(&self) {
        self.tokens.lock().await.clear();
    }

    /// 브라우저로 구글 로그인을 진행하고, 로그인한 계정을 목록에 추가한다.
    /// login_hint에 이메일을 주면 구글 계정 선택 화면에서 그 계정이 미리 선택된다.
    pub async fn sign_in(
        &self,
        app: &AppHandle,
        login_hint: Option<String>,
    ) -> Result<AccountInfo, String> {
        let cfg = load_config(app).ok_or("구글 OAuth 클라이언트 ID가 설정되지 않았습니다.")?;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("로컬 포트를 열 수 없습니다: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}");
        let verifier = random_string(64);
        let state = random_string(32);
        let challenge = pkce_challenge(&verifier);

        let mut params = vec![
            ("client_id", cfg.client_id.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("response_type", "code"),
            ("scope", SCOPES),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
            ("access_type", "offline"),
            ("prompt", "consent select_account"),
        ];
        if let Some(hint) = login_hint.as_deref().filter(|h| !h.is_empty()) {
            params.push(("login_hint", hint));
        }
        let auth_url = Url::parse_with_params(AUTH_URL, &params).map_err(|e| e.to_string())?;

        // 이전 로그인 시도가 아직 기다리는 중이면 취소한다.
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
        if let Some(previous) = self
            .login_cancel
            .lock()
            .map_err(|e| e.to_string())?
            .replace(cancel_tx)
        {
            let _ = previous.send(());
        }

        app.opener()
            .open_url(auth_url.as_str(), None::<&str>)
            .map_err(|e| format!("브라우저를 열 수 없습니다: {e}"))?;

        let code = tokio::select! {
            result = tokio::time::timeout(LOGIN_TIMEOUT, wait_for_code(listener, &state)) => {
                result.map_err(|_| "로그인 대기 시간(5분)이 지났습니다.".to_string())??
            }
            _ = cancel_rx => return Err(LOGIN_CANCELLED.into()),
        };

        let res = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("code", code.as_str()),
                ("client_id", cfg.client_id.as_str()),
                ("client_secret", cfg.client_secret.as_str()),
                ("redirect_uri", redirect_uri.as_str()),
                ("grant_type", "authorization_code"),
                ("code_verifier", verifier.as_str()),
            ])
            .send()
            .await
            .map_err(|e| format!("네트워크 오류: {e}"))?;
        let status = res.status();
        let text = res.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(google_error(status, &text));
        }
        let tr: TokenResponse = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let refresh = tr
            .refresh_token
            .clone()
            .ok_or("리프레시 토큰을 받지 못했습니다. 다시 로그인해 주세요.")?;

        // 기본 캘린더의 ID가 곧 로그인한 계정의 이메일이다.
        let email = self.primary_calendar_id(&tr.access_token).await?;

        store_refresh_token(&email, &refresh)?;
        let mut accounts = load_accounts(app);
        if !accounts.iter().any(|a| a.email == email) {
            accounts.push(StoredAccount { email: email.clone() });
            save_accounts(app, &accounts)?;
        }
        self.tokens.lock().await.insert(email.clone(), new_token(&tr));
        Ok(AccountInfo { email, signed_in: true })
    }

    async fn primary_calendar_id(&self, access_token: &str) -> Result<String, String> {
        let res = self
            .http
            .get(api_url(&["calendars", "primary"]))
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| format!("네트워크 오류: {e}"))?;
        let status = res.status();
        let text = res.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(google_error(status, &text));
        }
        let value: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        value
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "계정 정보를 확인하지 못했습니다.".into())
    }

    /// 계정 연결을 끊는다: 토큰 폐기, 자격 증명 삭제, 목록에서 제거.
    pub async fn sign_out(&self, app: &AppHandle, account: &str) -> Result<(), String> {
        if let Some(refresh) = load_refresh_token(account) {
            // 실패해도 로컬 토큰은 지운다.
            let _ = self
                .http
                .post(REVOKE_URL)
                .form(&[("token", refresh.as_str())])
                .send()
                .await;
        }
        delete_refresh_token(account);
        self.tokens.lock().await.remove(account);
        let accounts: Vec<StoredAccount> = load_accounts(app)
            .into_iter()
            .filter(|a| a.email != account)
            .collect();
        save_accounts(app, &accounts)
    }

    async fn access_token(&self, app: &AppHandle, account: &str) -> Result<String, String> {
        let mut tokens = self.tokens.lock().await;
        if let Some(t) = tokens.get(account) {
            if t.expires_at > Instant::now() + Duration::from_secs(60) {
                return Ok(t.access_token.clone());
            }
        }

        let refresh = load_refresh_token(account).ok_or_else(|| AUTH_REQUIRED.to_string())?;
        let cfg = load_config(app).ok_or("구글 OAuth 클라이언트 ID가 설정되지 않았습니다.")?;
        let res = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("client_id", cfg.client_id.as_str()),
                ("client_secret", cfg.client_secret.as_str()),
                ("refresh_token", refresh.as_str()),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .map_err(|e| format!("네트워크 오류: {e}"))?;
        let status = res.status();
        let text = res.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            if text.contains("invalid_grant") || text.contains("invalid_client") {
                delete_refresh_token(account);
                return Err(AUTH_REQUIRED.into());
            }
            return Err(google_error(status, &text));
        }
        let tr: TokenResponse = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if let Some(new_refresh) = tr.refresh_token.as_deref() {
            let _ = store_refresh_token(account, new_refresh);
        }
        tokens.insert(account.to_owned(), new_token(&tr));
        Ok(tr.access_token)
    }

    async fn api(
        &self,
        app: &AppHandle,
        account: &str,
        method: Method,
        url: Url,
        body: Option<&Value>,
    ) -> Result<Value, String> {
        for attempt in 0..2 {
            let token = self.access_token(app, account).await?;
            let mut req = self.http.request(method.clone(), url.clone()).bearer_auth(&token);
            if let Some(b) = body {
                req = req.json(b);
            }
            let res = req.send().await.map_err(|e| format!("네트워크 오류: {e}"))?;
            let status = res.status();
            if status == StatusCode::UNAUTHORIZED && attempt == 0 {
                self.tokens.lock().await.remove(account);
                continue;
            }
            let text = res.text().await.map_err(|e| e.to_string())?;
            if !status.is_success() {
                return Err(google_error(status, &text));
            }
            if text.trim().is_empty() {
                return Ok(Value::Null);
            }
            return serde_json::from_str(&text).map_err(|e| e.to_string());
        }
        Err(AUTH_REQUIRED.into())
    }

    /// 페이지를 끝까지 따라가며 items를 모은다.
    async fn list_all(&self, app: &AppHandle, account: &str, base: Url) -> Result<Vec<Value>, String> {
        let mut items = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut url = base.clone();
            if let Some(t) = &page_token {
                url.query_pairs_mut().append_pair("pageToken", t);
            }
            let page = self.api(app, account, Method::GET, url, None).await?;
            if let Some(arr) = page.get("items").and_then(Value::as_array) {
                items.extend(arr.iter().cloned());
            }
            match page.get("nextPageToken").and_then(Value::as_str) {
                Some(t) => page_token = Some(t.to_owned()),
                None => return Ok(items),
            }
        }
    }

    pub async fn list_calendars(&self, app: &AppHandle, account: &str) -> Result<Vec<Value>, String> {
        let mut url = api_url(&["users", "me", "calendarList"]);
        url.query_pairs_mut().append_pair("maxResults", "250");
        self.list_all(app, account, url).await
    }

    async fn list_events_for(
        &self,
        app: &AppHandle,
        account: &str,
        calendar_id: &str,
        time_min: &str,
        time_max: &str,
    ) -> Result<Vec<Value>, String> {
        let mut url = api_url(&["calendars", calendar_id, "events"]);
        url.query_pairs_mut()
            .append_pair("timeMin", time_min)
            .append_pair("timeMax", time_max)
            .append_pair("singleEvents", "true")
            .append_pair("orderBy", "startTime")
            .append_pair("maxResults", "2500");
        let mut items = self.list_all(app, account, url).await?;
        for item in items.iter_mut() {
            if let Some(obj) = item.as_object_mut() {
                obj.insert("calendarId".into(), Value::String(calendar_id.to_owned()));
            }
        }
        Ok(items)
    }

    pub async fn list_events(
        &self,
        app: &AppHandle,
        account: &str,
        calendar_ids: &[String],
        time_min: &str,
        time_max: &str,
    ) -> Result<Vec<Value>, String> {
        let results = futures::future::join_all(
            calendar_ids
                .iter()
                .map(|id| self.list_events_for(app, account, id, time_min, time_max)),
        )
        .await;

        let mut events = Vec::new();
        let mut first_error = None;
        let mut any_ok = calendar_ids.is_empty();
        for result in results {
            match result {
                Ok(items) => {
                    any_ok = true;
                    events.extend(items);
                }
                Err(e) if e == AUTH_REQUIRED => return Err(e),
                Err(e) => {
                    eprintln!("calendar fetch failed: {e}");
                    first_error.get_or_insert(e);
                }
            }
        }
        match (any_ok, first_error) {
            (false, Some(e)) => Err(e),
            _ => Ok(events),
        }
    }

    pub async fn create_event(
        &self,
        app: &AppHandle,
        account: &str,
        calendar_id: &str,
        event: &Value,
    ) -> Result<Value, String> {
        let url = api_url(&["calendars", calendar_id, "events"]);
        self.api(app, account, Method::POST, url, Some(event)).await
    }

    pub async fn update_event(
        &self,
        app: &AppHandle,
        account: &str,
        calendar_id: &str,
        event_id: &str,
        event: &Value,
    ) -> Result<Value, String> {
        let url = api_url(&["calendars", calendar_id, "events", event_id]);
        self.api(app, account, Method::PATCH, url, Some(event)).await
    }

    pub async fn delete_event(
        &self,
        app: &AppHandle,
        account: &str,
        calendar_id: &str,
        event_id: &str,
    ) -> Result<(), String> {
        let url = api_url(&["calendars", calendar_id, "events", event_id]);
        self.api(app, account, Method::DELETE, url, None).await.map(|_| ())
    }
}
