//! Link previews: a page's title, description and picture, read from its Open Graph tags. Fetched
//! off the UI thread. Limit outstanding work and retained metadata during link bursts.

use regex::Regex;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

const CACHE_LIMIT: usize = 512;
const MAX_FETCHES: usize = 6;
const MAX_BODY: usize = 2 * 1024 * 1024;

pub struct Preview {
    pub site: String,
    pub title: String,
    pub description: String,
    pub image: Option<String>,
}

#[derive(Clone)]
pub enum State {
    Loading,
    /// Why no preview could be made, in words the person can read.
    Failed(String),
    Ready(Arc<Preview>),
}

#[derive(Clone)]
pub struct Links {
    ctx: eframe::egui::Context,
    http: reqwest::Client,
    rt: tokio::runtime::Handle,
    map: Arc<Mutex<HashMap<String, State>>>,
    permits: Arc<tokio::sync::Semaphore>,
}

impl Links {
    pub fn new(ctx: eframe::egui::Context, rt: tokio::runtime::Handle) -> Self {
        let http = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
            .timeout(std::time::Duration::from_secs(8))
            .build()
            .unwrap_or_default();
        Self { ctx, http, rt, map: Arc::new(Mutex::new(HashMap::new())), permits: Arc::new(tokio::sync::Semaphore::new(MAX_FETCHES)) }
    }

    /// Where a preview stands, without starting a fetch.
    pub fn peek(&self, url: &str) -> Option<State> {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).get(url).cloned()
    }

    /// The preview for a link; starts fetching it the first time it is asked for.
    pub fn get(&self, url: &str) -> State {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = map.get(url) {
            return s.clone();
        }
        // No task per waiting URL. The next completion repaints the window,
        // and a still-visible provisional card can then claim a permit.
        let Ok(permit) = self.permits.clone().try_acquire_owned() else { return State::Loading };
        if map.len() >= CACHE_LIMIT {
            if let Some(key) = map.iter().find(|(_, state)| !matches!(state, State::Loading)).map(|(key, _)| key.clone()) {
                map.remove(&key);
            }
        }
        map.insert(url.to_string(), State::Loading);
        drop(map);
        let this = self.clone();
        let url = url.to_string();
        self.rt.spawn(async move {
            let state = match fetch(&this.http, &url).await {
                Ok(p) => State::Ready(Arc::new(p)),
                Err(why) => {
                    log::info!("link preview for {url}: {why}");
                    State::Failed(why)
                }
            };
            this.map.lock().unwrap_or_else(|e| e.into_inner()).insert(url, state);
            drop(permit);
            this.ctx.request_repaint();
        });
        State::Loading
    }
}

/// Sites that hand out a clean title and picture through oEmbed, which is steadier than reading
/// their pages: YouTube's pages are huge and sometimes a cookie notice instead.
fn oembed_endpoint(url: &str) -> Option<String> {
    let h = host(url);
    let base = match h.as_str() {
        "youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be" => "https://www.youtube.com/oembed",
        "vimeo.com" | "player.vimeo.com" => "https://vimeo.com/api/oembed.json",
        _ => return None,
    };
    Some(format!("{base}?format=json&url={}", encode(url)))
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

async fn oembed(http: &reqwest::Client, url: &str) -> Option<Preview> {
    let api = oembed_endpoint(url)?;
    let mut resp = http.get(api).send().await.ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if chunk.len() > MAX_BODY - bytes.len() { return None; }
        bytes.extend_from_slice(&chunk);
    }
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(squash).filter(|s| !s.is_empty());
    let site = text("provider_name").unwrap_or_else(|| host(url));
    let description = text("description").or_else(|| text("author_name")).unwrap_or_default();
    Some(Preview { site, title: text("title")?, description, image: v.get("thumbnail_url").and_then(|x| x.as_str()).filter(|i| i.len() <= 4096).and_then(|i| absolute(i, url)) })
}

async fn fetch(http: &reqwest::Client, url: &str) -> Result<Preview, String> {
    if is_public(url) {
        if let Some(p) = oembed(http, url).await {
            return Ok(p);
        }
    }
    fetch_page(http, url).await
}

async fn fetch_page(http: &reqwest::Client, url: &str) -> Result<Preview, String> {
    if !is_public(url) {
        return Err("This address is not a public website".into());
    }
    let mut resp = http
        .get(url)
        .header("Accept", "text/html,application/xhtml+xml,image/*;q=0.8")
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Cookie", "CONSENT=YES+1; SOCS=CAI")
        .send()
        .await
        .map_err(|e| if e.is_timeout() { "The site took too long to answer".to_string() } else { "Could not reach the site".to_string() })?;
    if !resp.status().is_success() {
        return Err(format!("The site answered with an error ({})", resp.status().as_u16()));
    }
    let kind = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    if kind.starts_with("image/") {
        let name = url.split(['?', '#']).next().unwrap_or(url).rsplit('/').next().unwrap_or("").to_string();
        return Ok(Preview {
            site: host(url),
            title: if name.is_empty() { "Image".into() } else { name },
            description: String::new(),
            image: Some(url.to_string()),
        });
    }
    if !kind.is_empty() && !kind.contains("html") {
        return Err(format!("Not a web page ({})", kind.split(';').next().unwrap_or("")));
    }
    let mut body = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                body.extend_from_slice(&chunk[..chunk.len().min(MAX_BODY - body.len())]);
                let tail = body.len().saturating_sub(chunk.len() + 7);
                if body.len() >= MAX_BODY || body[tail..].windows(7).any(|w| w.eq_ignore_ascii_case(b"</head>")) {
                    break;
                }
            }
            Ok(None) => break,
            Err(_) if !body.is_empty() => break,
            Err(_) => return Err("The page could not be read".into()),
        }
    }
    let page = url.to_owned();
    tokio::task::spawn_blocking(move || parse(&String::from_utf8_lossy(&body), &page))
        .await.ok().flatten().ok_or_else(|| "The page has no title".to_string())
}

/// Links to this computer or the local network are never fetched.
pub fn is_public(url: &str) -> bool {
    // Only for trying the feature against a page on this computer, never in a release build.
    if cfg!(debug_assertions) && std::env::var_os("MOOMU_CHAT_LOCAL_LINKS").is_some() {
        return url.starts_with("http://") || url.starts_with("https://");
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return false;
    }
    let h = host(url);
    if h.is_empty() || h == "localhost" || h.ends_with(".local") || h.ends_with(".internal") || !h.contains('.') && !h.contains(':') {
        return false;
    }
    if let Ok(ip) = h.parse::<std::net::Ipv4Addr>() {
        return !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast());
    }
    !h.contains(':')
}

/// The site a link goes to, lowercase and without "www.".
pub fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let auth = auth.rsplit('@').next().unwrap_or(auth);
    let auth = if auth.starts_with('[') { auth } else { auth.split(':').next().unwrap_or(auth) };
    let h = auth.to_lowercase();
    h.strip_prefix("www.").map(str::to_string).unwrap_or(h)
}

/// Whether the person's site list lets this link have a preview.
pub fn allowed(s: &crate::settings::Settings, url: &str) -> bool {
    if !s.link_previews || !is_public(url) {
        return false;
    }
    let h = host(url);
    let listed = s.link_sites.iter().any(|x| {
        let x = x.trim().trim_start_matches("www.").to_lowercase();
        !x.is_empty() && (h == x || h.ends_with(&format!(".{x}")))
    });
    listed == s.link_sites_only
}

fn re(cell: &'static OnceLock<Regex>, src: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(src).unwrap())
}

fn parse(html: &str, url: &str) -> Option<Preview> {
    static META: OnceLock<Regex> = OnceLock::new();
    static ATTR: OnceLock<Regex> = OnceLock::new();
    static TITLE: OnceLock<Regex> = OnceLock::new();
    let mut tags: HashMap<String, String> = HashMap::new();
    for m in re(&META, r#"(?is)<meta\s[^>]*>"#).find_iter(html).take(512) {
        let (mut key, mut content) = (None, None);
        for a in re(&ATTR, r#"(?is)([a-z:_-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).captures_iter(m.as_str()) {
            let v = a.get(2).or_else(|| a.get(3)).map_or("", |x| x.as_str());
            match a[1].to_lowercase().as_str() {
                "property" | "name" if key.is_none() => key = Some(v.to_lowercase()),
                "content" => content = Some(decode(v)),
                _ => {}
            }
        }
        if let (Some(k), Some(c)) = (key, content) {
            if k.len() > 128 || c.len() > 8192 { continue; }
            tags.entry(k).or_insert(c);
        }
    }
    let pick = |names: &[&str]| names.iter().find_map(|n| tags.get(*n).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    let title = pick(&["og:title", "twitter:title"])
        .or_else(|| re(&TITLE, r"(?is)<title[^>]*>(.*?)</title>").captures(html).map(|c| decode(c[1].trim())).filter(|s| !s.is_empty()))?;
    let description = pick(&["og:description", "twitter:description", "description"]).unwrap_or_default();
    let site = pick(&["og:site_name"]).unwrap_or_else(|| host(url));
    let image = pick(&["og:image", "og:image:url", "twitter:image", "twitter:image:src"]).and_then(|i| absolute(&i, url));
    Some(Preview { site: squash(&site), title: squash(&title), description: squash(&description), image })
}

fn squash(s: &str) -> String {
    s.chars().take(2048).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn absolute(img: &str, page: &str) -> Option<String> {
    let scheme = page.split_once("://")?.0;
    let out = if img.starts_with("http://") || img.starts_with("https://") {
        img.to_string()
    } else if let Some(r) = img.strip_prefix("//") {
        format!("{scheme}://{r}")
    } else if img.starts_with('/') {
        let rest = page.split_once("://")?.1;
        let auth = rest.split(['/', '?', '#']).next()?;
        format!("{scheme}://{auth}{img}")
    } else {
        return None;
    };
    is_public(&out).then_some(out)
}

fn decode(s: &str) -> String {
    static ENT: OnceLock<Regex> = OnceLock::new();
    re(&ENT, r"&(#x[0-9a-fA-F]+|#[0-9]+|[a-zA-Z]+);")
        .replace_all(s, |c: &regex::Captures| {
            let e = &c[1];
            let ch = if let Some(h) = e.strip_prefix("#x") {
                u32::from_str_radix(h, 16).ok().and_then(char::from_u32)
            } else if let Some(d) = e.strip_prefix('#') {
                d.parse().ok().and_then(char::from_u32)
            } else {
                match e {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ => None,
                }
            };
            ch.map(String::from).unwrap_or_else(|| c[0].to_string())
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn limits_long_preview_text_at_character_boundaries() {
        let html = format!("<title>{}</title>", "猫".repeat(10000));
        let p = parse(&html, "https://example.com").unwrap();
        assert_eq!(p.title, "猫".repeat(2048));
    }

    #[test]
    fn reads_open_graph_tags() {
        let html = r#"<html><head><title>Fallback</title>
            <meta property="og:title" content="Cats &amp; dogs">
            <meta content='A  long
              line' property='og:description'>
            <meta property="og:image" content="/pic.png"></head>"#;
        let p = parse(html, "https://example.com/a/b").unwrap();
        assert_eq!(p.title, "Cats & dogs");
        assert_eq!(p.description, "A long line");
        assert_eq!(p.site, "example.com");
        assert_eq!(p.image.as_deref(), Some("https://example.com/pic.png"));
    }

    #[test]
    fn falls_back_to_the_title_tag() {
        let p = parse("<title> Plain page </title>", "https://www.site.org/x").unwrap();
        assert_eq!(p.title, "Plain page");
        assert!(parse("<p>no title</p>", "https://a.com").is_none());
    }

    #[test]
    fn oembed_covers_video_sites() {
        let e = oembed_endpoint("https://www.youtube.com/watch?v=VVB9j4dStJE").unwrap();
        assert_eq!(e, "https://www.youtube.com/oembed?format=json&url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DVVB9j4dStJE");
        assert!(oembed_endpoint("https://youtu.be/abc").is_some());
        assert!(oembed_endpoint("https://example.com/").is_none());
    }

    #[test]
    fn local_links_are_not_fetched() {
        assert!(!is_public("http://localhost:3000/x"));
        assert!(!is_public("http://192.168.1.5/"));
        assert!(!is_public("http://127.0.0.1/"));
        assert!(!is_public("ftp://example.com/"));
        assert!(is_public("https://example.com/x"));
    }

    #[test]
    fn site_list_works_both_ways() {
        let mut s = Settings { link_sites: vec!["youtube.com".into()], ..Default::default() };
        assert!(!allowed(&s, "https://www.youtube.com/watch?v=1"));
        assert!(!allowed(&s, "https://m.youtube.com/x"));
        assert!(allowed(&s, "https://example.com"));
        s.link_sites_only = true;
        assert!(!allowed(&s, "https://youtu.be/x"));
        assert!(allowed(&s, "https://www.youtube.com/watch?v=1"));
        s.link_previews = false;
        assert!(!allowed(&s, "https://www.youtube.com/watch?v=1"));
    }
}
