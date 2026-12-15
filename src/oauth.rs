//! Kick and YouTube sign-ins and their tokens, kept fresh. Moomu keeps these sign-ins and lends
//! them (see `moomu.rs`). Twitch is in `twitch.rs`.

use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use tokio::sync::Mutex;

/// One service's sign-in.
pub struct Provider {
    pub name: &'static str,
    pub token_url: &'static str,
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
    pub retry_after: Option<Duration>,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl ApiError {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into(), reason: String::new(), retry_after: None }
    }

    pub fn unauthorized(&self) -> bool {
        self.status == 401
    }

    pub(crate) fn quota_exceeded(&self) -> bool {
        matches!(self.reason.as_str(), "quotaExceeded" | "dailyLimitExceeded" | "DAILY_LIMIT_EXCEEDED" | "QUOTA_EXCEEDED")
    }

    pub(crate) fn throttled(&self) -> bool {
        !self.quota_exceeded()
            && (self.status == 429
                || matches!(
                    self.reason.as_str(),
                    "rateLimitExceeded" | "userRateLimitExceeded" | "userRequestsExceedRateLimit" | "RATE_LIMIT_EXCEEDED" | "RESOURCE_EXHAUSTED"
                ))
    }

    pub(crate) fn invalid_page_token(&self) -> bool {
        matches!(self.reason.as_str(), "pageTokenInvalid" | "invalidPageToken" | "INVALID_PAGE_TOKEN")
    }

    pub(crate) fn from_body(status: StatusCode, v: &Value, service: &str) -> Self {
        // Google transcodes a streamed method to a JSON array even when the
        // HTTP request fails. A terminal error may follow successful pages.
        let v = v.as_array().and_then(|a| a.iter().rev().find(|x| x.get("error").is_some())).unwrap_or(v);
        let message = v["error"]["message"]
            .as_str()
            .or_else(|| v["message"].as_str())
            .or_else(|| v["error_description"].as_str())
            .or_else(|| v["error"].as_str())
            .filter(|m| !m.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{service} answered {}", status.as_u16()));
        let error = v.get("error").filter(|e| e.is_object()).unwrap_or(v);
        let reason = google_reason(error);
        let retry_after = error["details"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|detail| detail["retryDelay"].as_str()?.strip_suffix('s')?.parse::<f64>().ok())
            .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
            .map(|seconds| Duration::from_secs_f64(seconds.min(86_400.0)))
            .max();
        Self { status: status.as_u16(), message, reason, retry_after }
    }
}

/// YouTube can return a generic "forbidden" alongside a precise ErrorInfo.
/// A quota's period matters more than the outer 403 or 429 status.
fn google_reason(error: &Value) -> String {
    let reasons = [&error["errors"], &error["details"]]
        .into_iter()
        .flat_map(|list| list.as_array().into_iter().flatten())
        .filter_map(|d| d["reason"].as_str())
        .filter(|s| !s.is_empty());
    let mut reason = "";
    for r in reasons {
        if matches!(r, "dailyLimitExceeded" | "DAILY_LIMIT_EXCEEDED") {
            return r.to_owned();
        }
        if reason.is_empty()
            || matches!(reason, "forbidden" | "badRequest" | "invalidValue" | "PERMISSION_DENIED" | "RESOURCE_EXHAUSTED")
            || matches!(
                r,
                "rateLimitExceeded" | "userRateLimitExceeded" | "userRequestsExceedRateLimit" | "RATE_LIMIT_EXCEEDED" | "quotaExceeded" | "QUOTA_EXCEEDED"
            )
        {
            reason = r;
        }
    }
    for detail in error["details"].as_array().into_iter().flatten() {
        let metadata = &detail["metadata"];
        let limit = metadata["quota_limit"].as_str().unwrap_or_default().to_ascii_lowercase();
        let unit = metadata["quota_unit"].as_str().unwrap_or_default().split('/').nth(1);
        if matches!(unit, Some("d" | "day")) || limit.contains("perday") {
            return "dailyLimitExceeded".into();
        }
        if matches!(unit, Some("s" | "min" | "h")) || limit.contains("perminute") || limit.contains("persecond") {
            return "rateLimitExceeded".into();
        }
    }
    if reason.is_empty() {
        reason = error["status"].as_str().unwrap_or_default();
    }
    reason.to_owned()
}

pub(crate) fn server_delay(response: &reqwest::Response) -> Option<Duration> {
    response.headers().get(reqwest::header::RETRY_AFTER).and_then(|h| h.to_str().ok()).and_then(retry_after)
}

fn retry_after(header: &str) -> Option<Duration> {
    if let Ok(seconds) = header.trim().parse::<u64>() {
        return Some(Duration::from_secs(seconds.min(86_400)));
    }
    let deadline = chrono::DateTime::parse_from_rfc2822(header).ok()?;
    (deadline.to_utc() - chrono::Utc::now()).to_std().ok()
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

/// A signed-in account on Kick or YouTube: calls its API, refreshing the token as it runs out.
pub struct Account {
    pub provider: &'static Provider,
    http: reqwest::Client,
    stream_http: reqwest::Client,
    pub(crate) readers: crate::youtube::Readers,
    tokens: Mutex<Tokens>,
    saved: Box<dyn Fn(&Tokens) + Send + Sync>,
    rejected: Box<dyn Fn() + Send + Sync>,
    /// Set when Moomu keeps this sign-in: renewals ask Moomu, for this platform.
    lent: Option<(std::sync::Arc<crate::moomu::Broker>, &'static str)>,
}

impl Account {
    pub(crate) fn youtube_broker(&self) -> Option<&crate::moomu::Broker> {
        self.lent.as_ref().filter(|(_, p)| *p == "youtube").map(|(broker, _)| broker.as_ref())
    }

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
            readers: Default::default(),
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

    pub async fn tokens(&self) -> Tokens {
        self.tokens.lock().await.clone()
    }

    /// Keep this account's open readers when credentials are renewed in place.
    pub async fn take_lent(&self, next: &Tokens) -> bool {
        let mut current = self.tokens.lock().await;
        if next.user_id.is_empty() || current.user_id != next.user_id {
            return false;
        }
        current.clone_from(next);
        true
    }

    async fn bearer(&self, force: bool) -> Result<String, ApiError> {
        let mut t = self.tokens.lock().await;
        if let Some((broker, platform)) = &self.lent {
            if force || (t.expires_at > 0 && t.expires_at - 60 < now()) {
                use crate::moomu::LendError;
                match broker.lend(platform, force).await {
                    Ok(lent) if lent.user_id.is_empty() || lent.user_id != t.user_id => {
                        return Err(ApiError::new(401, format!("The linked {} account changed. Reconnect before trying again.", self.provider.name)));
                    }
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
        refreshed: &mut bool,
    ) -> Result<reqwest::Response, ApiError> {
        let shared_quota = self.provider.name == "YouTube" && !url.ends_with("/search");
        if shared_quota {
            if let Some(wait) = self.readers.quota_wait() {
                return Err(ApiError { status: 403, reason: "quotaExceeded".into(), message: "YouTube daily limit".into(), retry_after: Some(wait) });
            }
        }
        // A streaming endpoint can reject the token at the HTTP layer or
        // later inside a page. Both use one renewal budget per request.
        let mut r = self.send(client, &method, url, query, body, *refreshed).await?;
        if r.status() == StatusCode::UNAUTHORIZED && !*refreshed {
            *refreshed = true;
            r = self.send(client, &method, url, query, body, true).await?;
        }
        if r.status() == StatusCode::UNAUTHORIZED {
            (self.rejected)();
        }
        if r.status().is_success() {
            return Ok(r);
        }
        let status = r.status();
        let wait = server_delay(&r);
        let v: Value = r.json().await.unwrap_or(Value::Null);
        let mut error = ApiError::from_body(status, &v, self.provider.name);
        error.retry_after = error.retry_after.max(wait);
        if shared_quota && error.quota_exceeded() {
            self.readers.pause_quota(error.retry_after);
        }
        Err(error)
    }

    /// One call to the service's API, answered as JSON (null when the answer is empty).
    pub async fn call(&self, method: Method, url: &str, query: &[(&str, String)], body: Option<&Value>) -> Result<Value, ApiError> {
        let r = self.checked(&self.http, method, url, query, body, &mut false).await?;
        let bytes = r.bytes().await.map_err(|e| ApiError::new(0, e.to_string()))?;
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|e| ApiError::new(0, format!("{} sent something unexpected: {e}", self.provider.name)))
    }

    /// A GET whose answer stays open and arrives in pieces.
    pub async fn stream(&self, url: &str, query: &[(&str, String)], refreshed: &mut bool) -> Result<reqwest::Response, ApiError> {
        self.checked(&self.stream_http, Method::GET, url, query, None, refreshed).await
    }

    pub(crate) fn stream_rejected(&self) {
        (self.rejected)();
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
    invalid: bool,
}

impl ObjectScanner {
    pub fn invalid(&self) -> bool {
        self.invalid
    }
    pub fn incomplete(&self) -> bool {
        self.depth > 0
    }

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
                    match serde_json::from_slice::<Value>(&self.buf[self.start..=self.pos]) {
                        Ok(v) => out.push(v),
                        Err(_) => {
                            // Don't silently jump the resume token past a malformed page.
                            self.invalid = true;
                            break;
                        }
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
            *self = Self { invalid: true, ..Default::default() };
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn refresh_and_relink_cannot_switch_a_readers_identity() {
        let (base, _) = crate::moomu::tests::canned(vec![(200, r#"{"accessToken":"new","userId":"other"}"#)]).await;
        let broker = std::sync::Arc::new(crate::moomu::Broker::new(&base, "test".into(), "channel".into(), Box::new(|_, _, _| {})).unwrap());
        let initial = Tokens { user_id: "first".into(), access: "old".into(), ..Default::default() };
        let account = Account::lent(&crate::youtube::PROVIDER, initial.clone(), broker, "youtube", Box::new(|| {})).unwrap();
        assert!(account.bearer(true).await.unwrap_err().unauthorized());
        assert!(!account.take_lent(&Tokens { user_id: "other".into(), access: "new".into(), ..initial.clone() }).await);
        assert_eq!(account.tokens().await.access, "old");
        assert!(account.take_lent(&Tokens { access: "renewed".into(), ..initial }).await);
        assert_eq!(account.tokens().await.access, "renewed");
    }

    #[test]
    fn google_distinguishes_daily_limits_from_short_throttles() {
        let cases = [
            ("quotaExceeded", "RATE_LIMIT_EXCEEDED", "QueriesPerDayPerProject", true),
            ("userRateLimitExceeded", "RATE_LIMIT_EXCEEDED", "QueriesPerMinutePerUser", false),
            ("forbidden", "QUOTA_EXCEEDED", "QueriesPerMinutePerProject", false),
            ("forbidden", "RATE_LIMIT_EXCEEDED", "", false),
            ("quotaExceeded", "", "", true),
        ];
        for (legacy, reason, limit, daily) in cases {
            let body = serde_json::json!([{"error":{
                "code": 403, "status": "PERMISSION_DENIED",
                "errors": [{"reason":legacy}],
                "details":[
                    {"reason":reason,"metadata":{"quota_limit":limit}},
                    {"retryDelay":"3s"}, {"retryDelay":"42.25s"}
                ]
            }}]);
            let e = ApiError::from_body(StatusCode::FORBIDDEN, &body, "YouTube");
            assert_eq!(e.throttled(), !daily, "{legacy} {reason} {limit}");
            assert_eq!(e.quota_exceeded(), daily, "{legacy} {reason} {limit}");
            assert_eq!(e.retry_after, Some(Duration::from_millis(42250)));
        }
        let body = serde_json::json!({"error":{"status":"RESOURCE_EXHAUSTED",
            "details":[{"reason":"RATE_LIMIT_EXCEEDED", "metadata":{"quota_unit":"1/d/{project}"}}]}});
        let e = ApiError::from_body(StatusCode::TOO_MANY_REQUESTS, &body, "YouTube");
        assert!(e.quota_exceeded());
        assert!(!e.throttled());
    }

    #[test]
    fn both_expired_page_token_spellings_are_recoverable() {
        for reason in ["pageTokenInvalid", "invalidPageToken"] {
            let body = serde_json::json!([{"error":{"code":400,"errors":[{"reason":reason}]}}]);
            assert!(ApiError::from_body(StatusCode::BAD_REQUEST, &body, "YouTube").invalid_page_token());
        }
        let body = serde_json::json!({"error":{"code":403,"errors":[{"reason":"liveChatDisabled"}]}});
        let e = ApiError::from_body(StatusCode::FORBIDDEN, &body, "YouTube");
        assert_eq!(e.reason, "liveChatDisabled");
        assert!(!e.invalid_page_token() && !e.throttled() && !e.quota_exceeded());
    }

    #[test]
    fn accepts_both_retry_after_formats() {
        let body = serde_json::json!({"error":{"status":"RESOURCE_EXHAUSTED", "details":[{"retryDelay":"75.5s"}]}});
        let e = ApiError::from_body(StatusCode::TOO_MANY_REQUESTS, &body, "YouTube");
        assert_eq!(e.retry_after, Some(Duration::from_millis(75500)));
        assert_eq!(retry_after("120"), Some(Duration::from_secs(120)));
        let future = (chrono::Utc::now() + chrono::Duration::minutes(2)).to_rfc2822();
        assert!(retry_after(&future).is_some_and(|d| d.as_secs() > 115));
        assert_eq!(retry_after("not a date"), None);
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
}
