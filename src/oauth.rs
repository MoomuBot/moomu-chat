//! Signing in to Kick and YouTube in the browser: the authorization code flow with PKCE, the
//! answer caught on this computer (a loopback address), and tokens kept fresh. Twitch keeps
//! its own device sign-in in `twitch.rs`.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Mutex};
use tokio_util::sync::CancellationToken;

/// One service's sign-in.
pub struct Provider {
    pub name: &'static str,
    pub auth_url: &'static str,
    pub token_url: &'static str,
    pub revoke_url: Option<&'static str>,
    pub scope: &'static str,
    /// More parameters for the browser page, like Google's offline access.
    pub extra: &'static [(&'static str, &'static str)],
    /// The host the redirect names, as registered with the service.
    pub host: &'static str,
    /// A fixed port, where the service wants the redirect to match exactly. None takes any free
    /// port, as Google allows for desktop apps.
    pub port: Option<u16>,
    pub path: &'static str,
}

impl Provider {
    pub fn redirect_uri(&self, port: u16) -> String {
        format!("http://{}:{port}{}", self.host, self.path)
    }

    /// The redirect to register with the service, where it is fixed.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn fixed_redirect(&self) -> Option<String> {
        self.port.map(|p| self.redirect_uri(p))
    }
}

/// A sign-in, with the app it was made with, kept in the credential store.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub client_id: String,
    pub client_secret: String,
    pub access: String,
    pub refresh: String,
    /// Seconds since 1970 when `access` runs out; 0 when the service didn't say.
    pub expires_at: i64,
    /// The account's id on the service: Kick's user id, YouTube's channel id.
    pub user_id: String,
    /// Kick's username, lowercase; a YouTube handle, when the channel has one.
    pub login: String,
    pub name: String,
    pub avatar: String,
}

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
    /// Google's reason, like "liveChatEnded" or "quotaExceeded".
    pub reason: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl ApiError {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into(), reason: String::new() }
    }

    pub fn unauthorized(&self) -> bool {
        self.status == 401
    }

    fn from_body(status: StatusCode, v: &Value, service: &str) -> Self {
        let message = v["error"]["message"]
            .as_str()
            .or_else(|| v["message"].as_str())
            .or_else(|| v["error_description"].as_str())
            .or_else(|| v["error"].as_str())
            .filter(|m| !m.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{service} answered {}", status.as_u16()));
        let reason = v["error"]["errors"][0]["reason"].as_str().unwrap_or_default().to_string();
        Self { status: status.as_u16(), message, reason }
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn random(n: usize) -> Result<String, String> {
    let mut buf = vec![0u8; n];
    getrandom::getrandom(&mut buf).map_err(|e| format!("could not make a sign-in code: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

/// The PKCE challenge for a verifier: its SHA-256, base64url without padding.
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder().user_agent(concat!("MoomuChat/", env!("CARGO_PKG_VERSION"))).timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())
}

/// For answers that stay open, like YouTube's chat stream: no limit on the whole answer, only
/// on a quiet connection.
pub fn stream_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("MoomuChat/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(90))
        .build()
        .map_err(|e| e.to_string())
}

const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Moomu Chat</title><body style=\"font-family:sans-serif;background:#14171c;color:#e8ebf0;display:grid;place-items:center;height:90vh\"><p>You're signed in. You can close this tab and go back to Moomu Chat.</p>";
const FAIL_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Moomu Chat</title><body style=\"font-family:sans-serif;background:#14171c;color:#e8ebf0;display:grid;place-items:center;height:90vh\"><p>That sign-in didn't finish. Go back to Moomu Chat and try again.</p>";

async fn respond(mut s: TcpStream, status: &str, body: &str) {
    let r = format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = s.write_all(r.as_bytes()).await;
    let _ = s.shutdown().await;
}

/// The path and query of one HTTP request, read from its first line.
async fn read_target(s: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 16 * 1024 {
        let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut chunk)).await.ok()?.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&buf);
    let mut first = text.lines().next()?.split_whitespace();
    (first.next()? == "GET").then_some(())?;
    first.next().map(str::to_string)
}

/// Listens on the redirect's address. A fixed port listens on both loopback addresses, since
/// a browser may take `localhost` to either.
async fn listen(p: &Provider) -> Result<(Vec<TcpListener>, u16), String> {
    match p.port {
        Some(port) => {
            let mut out = Vec::new();
            for addr in [format!("127.0.0.1:{port}"), format!("[::1]:{port}")] {
                if let Ok(l) = TcpListener::bind(&addr).await {
                    out.push(l);
                }
            }
            if out.is_empty() {
                return Err(format!("Moomu Chat couldn't listen for the {} sign-in on port {port}. Close whatever is using it and try again.", p.name));
            }
            Ok((out, port))
        }
        None => {
            let l = TcpListener::bind("127.0.0.1:0").await.map_err(|e| format!("Moomu Chat couldn't listen for the {} sign-in: {e}", p.name))?;
            let port = l.local_addr().map_err(|e| e.to_string())?.port();
            Ok((vec![l], port))
        }
    }
}

/// Opens the service's sign-in page and waits for its answer, then trades the code for tokens.
/// Gives up after ten minutes or when `cancel` fires.
pub async fn authorize(http: &reqwest::Client, p: &Provider, client_id: &str, client_secret: &str, cancel: &CancellationToken) -> Result<Tokens, String> {
    let (listeners, port) = listen(p).await?;
    let redirect = p.redirect_uri(port);
    let verifier = random(48)?;
    let state = random(16)?;
    let mut params: Vec<(&str, String)> = vec![
        ("client_id", client_id.to_string()),
        ("response_type", "code".into()),
        ("redirect_uri", redirect.clone()),
        ("scope", p.scope.into()),
        ("state", state.clone()),
        ("code_challenge", challenge(&verifier)),
        ("code_challenge_method", "S256".into()),
    ];
    params.extend(p.extra.iter().map(|(k, v)| (*k, v.to_string())));
    let url = Url::parse_with_params(p.auth_url, &params).map_err(|e| e.to_string())?;
    if open::that_detached(url.as_str()).is_err() {
        return Err(format!("Moomu Chat couldn't open your browser for the {} sign-in.", p.name));
    }

    let (tx, mut rx) = mpsc::channel::<TcpStream>(8);
    let stop = CancellationToken::new();
    for l in listeners {
        let (tx, stop) = (tx.clone(), stop.clone());
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    a = l.accept() => match a {
                        Ok((s, _)) => if tx.send(s).await.is_err() { break },
                        Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                    },
                }
            }
        });
    }
    drop(tx);
    let _stop = stop.drop_guard();
    let deadline = tokio::time::sleep(Duration::from_secs(600));
    tokio::pin!(deadline);
    let code = loop {
        let mut s = tokio::select! {
            _ = cancel.cancelled() => return Err("cancelled".into()),
            _ = &mut deadline => return Err(format!("The {} sign-in took too long. Try again.", p.name)),
            s = rx.recv() => s.ok_or_else(|| "sign-in stopped".to_string())?,
        };
        let Some(target) = read_target(&mut s).await else {
            continue;
        };
        let Ok(u) = Url::parse(&format!("http://localhost{target}")) else {
            respond(s, "400 Bad Request", FAIL_PAGE).await;
            continue;
        };
        if u.path() != p.path {
            respond(s, "404 Not Found", "").await;
            continue;
        }
        let q: std::collections::HashMap<String, String> = u.query_pairs().into_owned().collect();
        if q.get("state") != Some(&state) {
            respond(s, "400 Bad Request", FAIL_PAGE).await;
            continue;
        }
        if let Some(err) = q.get("error") {
            respond(s, "200 OK", FAIL_PAGE).await;
            let why = q.get("error_description").cloned().unwrap_or_else(|| err.clone());
            return Err(if err == "access_denied" { format!("The {} sign-in was turned down.", p.name) } else { format!("{} said: {why}", p.name) });
        }
        let Some(code) = q.get("code").filter(|c| !c.is_empty()).cloned() else {
            respond(s, "400 Bad Request", FAIL_PAGE).await;
            continue;
        };
        respond(s, "200 OK", DONE_PAGE).await;
        break code;
    };
    let form = [
        ("grant_type", "authorization_code"),
        ("client_id", client_id),
        ("client_secret", client_secret),
        ("redirect_uri", &redirect),
        ("code_verifier", &verifier),
        ("code", &code),
    ];
    let t = token_call(http, p, &form).await.map_err(|e| format!("{} didn't finish the sign-in: {e}", p.name))?;
    Ok(Tokens { client_id: client_id.into(), client_secret: client_secret.into(), ..t })
}

async fn token_call(http: &reqwest::Client, p: &Provider, form: &[(&str, &str)]) -> Result<Tokens, ApiError> {
    let r = http.post(p.token_url).form(form).send().await.map_err(|e| ApiError::new(0, e.to_string()))?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if !status.is_success() || v["access_token"].as_str().is_none_or(str::is_empty) {
        return Err(ApiError::from_body(status, &v, p.name));
    }
    Ok(Tokens {
        access: v["access_token"].as_str().unwrap_or_default().into(),
        refresh: v["refresh_token"].as_str().unwrap_or_default().into(),
        expires_at: v["expires_in"].as_i64().map_or(0, |s| now() + s),
        ..Tokens::default()
    })
}

/// A fresh access token for `t`. Google keeps the old refresh token when it sends none.
pub async fn refresh(http: &reqwest::Client, p: &Provider, t: &Tokens) -> Result<Tokens, ApiError> {
    if t.refresh.is_empty() {
        return Err(ApiError::new(401, format!("{} needs you to sign in again.", p.name)));
    }
    let form = [("grant_type", "refresh_token"), ("client_id", &t.client_id), ("client_secret", &t.client_secret), ("refresh_token", &t.refresh)];
    let n = token_call(http, p, &form).await?;
    Ok(Tokens { access: n.access, refresh: if n.refresh.is_empty() { t.refresh.clone() } else { n.refresh }, expires_at: n.expires_at, ..t.clone() })
}

/// Asks the service to forget a sign-in. Failing to is fine: the tokens are gone from here.
pub async fn revoke(http: &reqwest::Client, p: &Provider, t: &Tokens) {
    let Some(url) = p.revoke_url else { return };
    let token = if t.refresh.is_empty() { &t.access } else { &t.refresh };
    if let Ok(u) = Url::parse_with_params(url, &[("token", token.as_str())]) {
        let _ = http.post(u).header("Content-Type", "application/x-www-form-urlencoded").send().await;
    }
}

/// A signed-in account on Kick or YouTube: calls its API, refreshing the token as it runs out.
pub struct Account {
    pub provider: &'static Provider,
    http: reqwest::Client,
    stream_http: reqwest::Client,
    tokens: Mutex<Tokens>,
    saved: Box<dyn Fn(&Tokens) + Send + Sync>,
    rejected: Box<dyn Fn() + Send + Sync>,
    /// Set when Moomu keeps this sign-in: renewals ask Moomu, for this platform.
    lent: Option<(std::sync::Arc<crate::moomu::Broker>, &'static str)>,
}

impl Account {
    /// A sign-in Moomu keeps and renews. Nothing about it is saved here.
    pub fn lent(
        provider: &'static Provider,
        tokens: Tokens,
        broker: std::sync::Arc<crate::moomu::Broker>,
        platform: &'static str,
        rejected: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        Ok(Self {
            provider,
            http: http_client()?,
            stream_http: stream_client()?,
            tokens: Mutex::new(tokens),
            saved: Box::new(|_| {}),
            rejected,
            lent: Some((broker, platform)),
        })
    }

    /// True when Moomu keeps this sign-in.
    pub fn is_lent(&self) -> bool {
        self.lent.is_some()
    }

    pub fn new(
        provider: &'static Provider,
        tokens: Tokens,
        saved: Box<dyn Fn(&Tokens) + Send + Sync>,
        rejected: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        Ok(Self { provider, http: http_client()?, stream_http: stream_client()?, tokens: Mutex::new(tokens), saved, rejected, lent: None })
    }

    pub async fn tokens(&self) -> Tokens {
        self.tokens.lock().await.clone()
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// Changes the kept sign-in, like adding who it belongs to, and saves it.
    pub async fn update(&self, f: impl FnOnce(&mut Tokens)) {
        let mut t = self.tokens.lock().await;
        f(&mut t);
        (self.saved)(&t);
    }

    async fn bearer(&self, force: bool) -> Result<String, ApiError> {
        let mut t = self.tokens.lock().await;
        if let Some((broker, platform)) = &self.lent {
            if force || (t.expires_at > 0 && t.expires_at - 60 < now()) {
                use crate::moomu::LendError;
                match broker.lend(platform, force).await {
                    Ok(lent) => {
                        t.access = lent.access;
                        t.expires_at = lent.expires_at;
                    }
                    Err(e @ (LendError::SignedOut | LendError::Needs { .. })) => {
                        (self.rejected)();
                        return Err(ApiError::new(401, e.to_string()));
                    }
                    Err(e) => return Err(ApiError::new(0, e.to_string())),
                }
            }
            return Ok(t.access.clone());
        }
        if force || (t.expires_at > 0 && t.expires_at - 60 < now()) {
            match refresh(&self.http, self.provider, &t).await {
                Ok(n) => {
                    *t = n;
                    (self.saved)(&t);
                }
                Err(e) if e.status == 400 || e.status == 401 => {
                    (self.rejected)();
                    return Err(ApiError::new(401, format!("{} no longer accepts this sign-in. Sign in again in Settings.", self.provider.name)));
                }
                Err(e) => return Err(e),
            }
        }
        Ok(t.access.clone())
    }

    async fn send(
        &self,
        client: &reqwest::Client,
        method: &Method,
        url: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
        force: bool,
    ) -> Result<reqwest::Response, ApiError> {
        let token = self.bearer(force).await?;
        let mut req = client.request(method.clone(), url).bearer_auth(token).query(query).header("Accept", "application/json");
        if let Some(b) = body {
            req = req.json(b);
        }
        req.send().await.map_err(|e| {
            ApiError::new(
                0,
                if e.is_timeout() { format!("{} took too long to answer.", self.provider.name) } else { format!("Couldn't reach {}.", self.provider.name) },
            )
        })
    }

    async fn checked(
        &self,
        client: &reqwest::Client,
        method: Method,
        url: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<reqwest::Response, ApiError> {
        let mut r = self.send(client, &method, url, query, body, false).await?;
        if r.status() == StatusCode::UNAUTHORIZED {
            r = self.send(client, &method, url, query, body, true).await?;
            if r.status() == StatusCode::UNAUTHORIZED {
                (self.rejected)();
            }
        }
        if r.status().is_success() {
            return Ok(r);
        }
        let status = r.status();
        let v: Value = r.json().await.unwrap_or(Value::Null);
        Err(ApiError::from_body(status, &v, self.provider.name))
    }

    /// One call to the service's API, answered as JSON (null when the answer is empty).
    pub async fn call(&self, method: Method, url: &str, query: &[(&str, String)], body: Option<&Value>) -> Result<Value, ApiError> {
        let r = self.checked(&self.http, method, url, query, body).await?;
        let bytes = r.bytes().await.map_err(|e| ApiError::new(0, e.to_string()))?;
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|e| ApiError::new(0, format!("{} sent something unexpected: {e}", self.provider.name)))
    }

    /// A GET whose answer stays open and arrives in pieces.
    pub async fn stream(&self, url: &str, query: &[(&str, String)]) -> Result<reqwest::Response, ApiError> {
        self.checked(&self.stream_http, Method::GET, url, query, None).await
    }
}

/// Pulls whole JSON objects out of text that arrives in pieces, whatever wraps them: a JSON
/// array, one object per line, or server-sent events. Strings may hold braces.
#[derive(Default)]
pub struct ObjectScanner {
    buf: Vec<u8>,
    depth: usize,
    in_str: bool,
    escaped: bool,
    start: usize,
    pos: usize,
}

impl ObjectScanner {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<Value> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while self.pos < self.buf.len() {
            let c = self.buf[self.pos];
            if self.in_str {
                if self.escaped {
                    self.escaped = false;
                } else if c == b'\\' {
                    self.escaped = true;
                } else if c == b'"' {
                    self.in_str = false;
                }
            } else if c == b'"' && self.depth > 0 {
                self.in_str = true;
            } else if c == b'{' {
                if self.depth == 0 {
                    self.start = self.pos;
                }
                self.depth += 1;
            } else if c == b'}' && self.depth > 0 {
                self.depth -= 1;
                if self.depth == 0 {
                    if let Ok(v) = serde_json::from_slice::<Value>(&self.buf[self.start..=self.pos]) {
                        out.push(v);
                    }
                    self.buf.drain(..=self.pos);
                    self.pos = 0;
                    self.start = 0;
                    continue;
                }
            }
            self.pos += 1;
        }
        // Text between objects is never needed again.
        if self.depth == 0 && !self.buf.is_empty() {
            self.buf.clear();
            self.pos = 0;
        }
        // An object that never ends is not worth holding on to.
        if self.buf.len() > 8 * 1024 * 1024 {
            *self = Self::default();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_the_rfc() {
        // RFC 7636, appendix B.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn objects_from_pieces() {
        let mut s = ObjectScanner::default();
        assert!(s.push(b"[{\"a\":\"x}{\\\"").is_empty());
        let got = s.push(b"\",\"b\":{\"c\":1}}\n,{\"d\":2}");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0]["a"], "x}{\"");
        assert_eq!(got[0]["b"]["c"], 1);
        assert_eq!(got[1]["d"], 2);
        let got = s.push(b"\n]data: {\"e\":3}\n\n");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["e"], 3);
    }

    #[test]
    fn redirects() {
        let p = Provider {
            name: "Kick",
            auth_url: "",
            token_url: "",
            revoke_url: None,
            scope: "",
            extra: &[],
            host: "localhost",
            port: Some(51743),
            path: "/kick",
        };
        assert_eq!(p.fixed_redirect().as_deref(), Some("http://localhost:51743/kick"));
    }
}
