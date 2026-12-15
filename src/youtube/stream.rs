//! Google streams a JSON array over HTTP. A final error can follow several
//! complete pages, so commit the token only as each page reaches subscribers.
//! https://developers.google.com/youtube/data/reference/rest/v3/liveChatMessages/streamList

use super::{publish, supports_fallback, Account, ApiError, Publisher, Read, API, POLL_FLOOR};
use crate::oauth::{server_delay, ObjectScanner};
use reqwest::StatusCode;
use serde_json::Value;
use std::borrow::Cow;

pub(super) async fn stream_once(acct: &Account, q: &[(&str, String)], tx: &Publisher, token: &mut Option<String>) -> Result<Read, ApiError> {
    let url = format!("{API}/liveChat/messages/stream");
    match receive(acct, &url, q, tx, token).await {
        Err(e) if supports_fallback(&e) => Ok(Read::NoStream),
        result => result,
    }
}

async fn receive(acct: &Account, url: &str, q: &[(&str, String)], tx: &Publisher, token: &mut Option<String>) -> Result<Read, ApiError> {
    let mut query = Cow::Borrowed(q);
    let mut refreshed = false;
    loop {
        // HTTP 401s are already retried once by Account. Only handle in-band
        // failures here, without replaying pages that preceded the rejection.
        let response = acct.stream(url, &query, &mut refreshed).await?;
        match read_pages(response, tx, token).await {
            Err(e) if e.unauthorized() => {
                if refreshed {
                    acct.stream_rejected();
                    return Err(e);
                }
                refreshed = true;
                if let Some(next) = token.as_ref() {
                    let params = query.to_mut();
                    params.retain(|(key, _)| *key != "pageToken");
                    params.push(("pageToken", next.clone()));
                }
                if let Some(delay) = e.retry_after {
                    tokio::time::sleep(delay).await;
                }
            }
            result => return result,
        }
    }
}

fn stream_error(frame: &Value) -> ApiError {
    let error = &frame["error"];
    let code = error["code"]
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .and_then(|n| StatusCode::from_u16(n).ok())
        .filter(|s| s.is_client_error() || s.is_server_error())
        .unwrap_or_else(|| match error["status"].as_str() {
            Some("UNAUTHENTICATED") => StatusCode::UNAUTHORIZED,
            Some("PERMISSION_DENIED") => StatusCode::FORBIDDEN,
            Some("NOT_FOUND") => StatusCode::NOT_FOUND,
            Some("RESOURCE_EXHAUSTED") => StatusCode::TOO_MANY_REQUESTS,
            Some("INVALID_ARGUMENT") => StatusCode::BAD_REQUEST,
            Some("UNIMPLEMENTED") => StatusCode::NOT_IMPLEMENTED,
            _ => StatusCode::BAD_GATEWAY,
        });
    ApiError::from_body(code, frame, "YouTube")
}

async fn read_pages(mut response: reqwest::Response, tx: &Publisher, token: &mut Option<String>) -> Result<Read, ApiError> {
    let header = server_delay(&response);
    let interrupted = || ApiError { retry_after: header, status: 0, message: "YouTube chat was interrupted. Reconnecting…".into(), reason: String::new() };
    let mut scan = ObjectScanner::default();
    // The stream endpoint normally omits pollingIntervalMillis. Keep the
    // conservative reconnect floor even for an empty but valid response.
    let mut wait = POLL_FLOOR.max(header.unwrap_or_default());
    while let Some(chunk) = response.chunk().await.map_err(|_| interrupted())? {
        for frame in scan.push(&chunk) {
            if frame.get("error").is_some() {
                let mut e = stream_error(&frame);
                e.retry_after = e.retry_after.max(header);
                return Err(e);
            }
            match publish(tx, frame, false, token) {
                Read::Again(duration) => wait = wait.max(duration),
                end => return Ok(end),
            }
        }
        if scan.invalid() {
            return Err(interrupted());
        }
    }
    if scan.incomplete() {
        return Err(interrupted());
    }
    Ok(Read::Again(wait))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moomu::{tests::canned, Broker};
    use crate::oauth::Tokens;
    use crate::youtube::{Update, PROVIDER};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::Duration;

    const RENEW: &str = r#"{"accessToken":"renewed","userId":"channel"}"#;
    const AUTH_ERROR: &str = r#"[{"error":{"code":401,"status":"UNAUTHENTICATED","errors":[{"reason":"authError"}]}}]"#;

    fn account(base: &str) -> (Account, Arc<AtomicUsize>) {
        let broker = Arc::new(Broker::new(base, "test".into(), "channel".into(), Box::new(|_, _, _| {})).unwrap());
        let tokens = Tokens { user_id: "channel".into(), access: "test".into(), ..Tokens::default() };
        let rejected = Arc::new(AtomicUsize::new(0));
        let count = rejected.clone();
        let acct = Account::lent(
            &PROVIDER,
            tokens,
            broker,
            "youtube",
            Box::new(move || {
                count.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
        (acct, rejected)
    }

    #[tokio::test]
    async fn refresh_resumes_from_last_good_page_even_for_an_error_inside_http_200() {
        let (url, requests) = canned(vec![
            (200, r#"[{"nextPageToken":"after-one","items":[{"id":"one"}]},{"error":{"code":401,"status":"UNAUTHENTICATED"}}]"#),
            (200, RENEW),
            (200, r#"[{"nextPageToken":"after-two","items":[{"id":"two"}],"pollingIntervalMillis":90000},{"nextPageToken":"end"}]"#),
        ])
        .await;
        let (acct, rejected) = account(&url);
        let (mut rx, tx, _) = acct.readers.subscribe("chat");
        let mut token = Some("old".to_owned());
        let q = [("liveChatId", "chat".to_string()), ("pageToken", "old".to_string())];
        let result = receive(&acct, &url, &q, &tx.unwrap(), &mut token).await;
        assert!(matches!(result, Ok(Read::Again(d)) if d == Duration::from_secs(90)));
        assert_eq!(token.as_deref(), Some("end"));
        assert_eq!(rejected.load(Ordering::Relaxed), 0);
        assert!(matches!(rx.try_recv(), Ok(Update::Page(v, false, true)) if v["items"][0]["id"] == "one"));
        assert!(matches!(rx.try_recv(), Ok(Update::Page(v, false, false)) if v["items"][0]["id"] == "two"));
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[1].contains("fresh=1"));
        assert!(requests[2].contains("liveChatId=chat&pageToken=after-one"));
        assert!(!requests[2].contains("pageToken=old"));
    }

    #[tokio::test]
    async fn one_refresh_across_http_and_in_band_failures() {
        for (first, last) in [(401, 200), (200, 401), (401, 401)] {
            let (url, requests) = canned(vec![(first, AUTH_ERROR), (200, RENEW), (last, AUTH_ERROR)]).await;
            let (acct, rejected) = account(&url);
            let (_rx, tx, _) = acct.readers.subscribe("chat");
            let result = receive(&acct, &url, &[], &tx.unwrap(), &mut None).await;
            assert!(matches!(result, Err(e) if e.unauthorized() && e.reason == "authError"));
            assert_eq!(requests.lock().unwrap().len(), 3);
            assert_eq!(rejected.load(Ordering::Relaxed), 1);
        }
    }

    #[tokio::test]
    async fn throttling_keeps_its_reason_and_delay_inside_or_outside_the_stream() {
        let body = r#"[{"error":{"code":403,"message":"slow down","errors":[{"reason":"rateLimitExceeded"}],"details":[{"retryDelay":"75.5s"}]}}]"#;
        for status in [200, 403] {
            let (url, requests) = canned(vec![(status, body)]).await;
            let (acct, rejected) = account(&url);
            let (mut rx, tx, _) = acct.readers.subscribe("chat");
            let result = receive(&acct, &url, &[], &tx.unwrap(), &mut None).await;
            assert!(matches!(result, Err(e) if e.throttled() && e.message == "slow down" && e.retry_after == Some(Duration::from_millis(75500))));
            assert_eq!(requests.lock().unwrap().len(), 1);
            assert_eq!(rejected.load(Ordering::Relaxed), 0);
            assert!(rx.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn empty_stream_reopens_and_malformed_pages_never_advance_the_token() {
        let (url, _) = canned(vec![
            (200, "[]"),
            (200, r#"[{"nextPageToken":"good"}, {broken}, {"nextPageToken":"missed"}]"#),
            (200, r#"[{"nextPageToken":"partial""#),
            (200, r#"[{"items":[{"snippet":{"type":"chatEndedEvent"}}]}]"#),
        ])
        .await;
        let (acct, _) = account(&url);
        let (_rx, tx, _) = acct.readers.subscribe("chat");
        let tx = tx.unwrap();
        let mut token = None;
        assert!(matches!(receive(&acct, &url, &[], &tx, &mut token).await, Ok(Read::Again(d)) if d == POLL_FLOOR));
        for _ in 0..2 {
            assert!(receive(&acct, &url, &[], &tx, &mut token).await.is_err());
            assert_eq!(token.as_deref(), Some("good"));
        }
        assert!(matches!(receive(&acct, &url, &[], &tx, &mut token).await, Ok(Read::Ended)));
    }
}
