//! Kick and YouTube sign-ins and their tokens, kept fresh. Moomu keeps these sign-ins and lends
//! them (see `moomu.rs`); a sign-in saved here before that still renews itself. Twitch keeps its
//! own device sign-in in `twitch.rs`.

use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use tokio::sync::Mutex;

/// One service's sign-in.
pub struct Provider {
    pub name: &'static str,
    pub token_url: &'static str,
    pub revoke_url: Option<&'static str>,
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
}
