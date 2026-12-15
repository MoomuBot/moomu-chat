//! A channel's chat bot commands, for the message box: typing `!so` lists `!so`, `!song` and
//! the rest that start that way. The list is Moomu's public one, the same the channel's
//! commands page shows, so it needs no sign-in and works in any channel that runs Moomu's bot.
//! The owner uses authenticated GET /v1/channels/{key}/commands. Other rooms
//! use the public GET /v1/public/{login}/commands response in the same format.

use crate::platform::Platform;
use serde_json::Value;

/// Who may use a command. Each level includes the ones above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Everyone,
    Subscriber,
    Vip,
    Moderator,
    Broadcaster,
}

impl Level {
    fn parse(s: &str) -> Level {
        match s {
            "subscriber" => Level::Subscriber,
            "vip" => Level::Vip,
            "moderator" => Level::Moderator,
            "broadcaster" => Level::Broadcaster,
            _ => Level::Everyone,
        }
    }

    /// A word for the end of a row, when not everyone may use it.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Level::Everyone => None,
            Level::Subscriber => Some("Subs"),
            Level::Vip => Some("VIPs"),
            Level::Moderator => Some("Mods"),
            Level::Broadcaster => Some("Streamer"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    /// The trigger without `!`, lower case.
    pub name: String,
    pub aliases: Vec<String>,
    /// What it does: a built-in's description, a custom command's reply as written, or which
    /// counter it shows. One line.
    pub about: String,
    pub level: Level,
    /// Legacy responses omit support data. An explicit empty list means the
    /// bot cannot answer on any active chat.
    platforms: Option<Vec<Platform>>,
}

/// One row of the list: the word to type, and the command it runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    /// What picking it types, without `!`: the name, or the alias that was typed.
    pub word: String,
    /// The command's own name, when `word` is one of its aliases.
    pub alias_of: Option<String>,
    pub about: String,
    pub level: Level,
}

/// Rows in the list at most.
pub const MAX: usize = 8;

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn platforms(value: &Value) -> Option<Vec<Platform>> {
    let entries = value["platforms"].as_array()?;
    Some(
        [Platform::Kick, Platform::Twitch, Platform::YouTube].into_iter().filter(|p| entries.iter().any(|entry| entry.as_str() == Some(p.service()))).collect(),
    )
}

/// Reads Moomu's answer. Commands with no usable name are left out; counters come after the
/// commands, as `!deaths` and the like.
pub fn parse(v: &Value) -> Vec<Command> {
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    let word = |s: &str| s.trim().trim_start_matches('!').to_lowercase();
    let active = platforms(v);
    let mut out: Vec<Command> = Vec::new();
    for c in v["commands"].as_array().into_iter().flatten() {
        let name = word(&text(c, "name"));
        if name.is_empty() || name.contains(char::is_whitespace) || out.iter().any(|o| o.name == name) {
            continue;
        }
        let mut aliases: Vec<String> = Vec::new();
        for a in c["aliases"].as_array().into_iter().flatten().filter_map(Value::as_str).map(word) {
            if !a.is_empty() && a != name && !a.contains(char::is_whitespace) && !aliases.contains(&a) {
                aliases.push(a);
            }
        }
        out.push(Command {
            name,
            aliases,
            about: one_line(&text(c, "text")),
            level: Level::parse(&text(c, "level")),
            platforms: platforms(c).or_else(|| active.clone()),
        });
    }
    for c in v["counters"].as_array().into_iter().flatten() {
        let name = word(&text(c, "name"));
        if name.is_empty() || name.contains(char::is_whitespace) || out.iter().any(|o| o.name == name) {
            continue;
        }
        let label = one_line(&text(c, "label"));
        let label = if label.is_empty() { name.clone() } else { label };
        out.push(Command {
            name,
            aliases: Vec::new(),
            about: format!("Shows the {label} counter"),
            level: Level::Everyone,
            platforms: platforms(c).or_else(|| active.clone()),
        });
    }
    out
}

/// The commands that start with `query` (typed after the `!`), by name or alias, that someone
/// at `level` may use. A name that starts with it beats an alias that does; then the shorter
/// word, then the alphabet. An empty query lists them all in the alphabet's order. At most
/// [`MAX`].
pub fn matches(list: &[Command], query: &str, level: Level, targets: &[Platform]) -> Vec<Match> {
    if targets.is_empty() {
        return Vec::new();
    }
    let q = query.to_lowercase();
    let mut found: Vec<(bool, Match)> = Vec::new();
    for c in list.iter().filter(|c| c.level <= level) {
        // A single message goes to every selected destination. A suggestion
        // must work everywhere it will be sent, including when using an alias.
        if c.platforms.as_ref().is_some_and(|supported| targets.iter().any(|p| !supported.contains(p))) {
            continue;
        }
        let hit = if c.name.starts_with(&q) {
            Some((false, c.name.clone(), None))
        } else {
            // The shortest alias that fits: the closest to what's typed.
            c.aliases.iter().filter(|a| a.starts_with(&q)).min_by_key(|a| (a.len(), a.as_str())).map(|a| (true, a.clone(), Some(c.name.clone())))
        };
        if let Some((alias, word, alias_of)) = hit {
            found.push((alias, Match { word, alias_of, about: c.about.clone(), level: c.level }));
        }
    }
    if q.is_empty() {
        // Nothing typed yet: the alphabet is the order to look through.
        found.sort_by(|(_, x), (_, y)| x.word.cmp(&y.word));
    } else {
        found.sort_by(|(a, x), (b, y)| (x.word != q, *a, x.word.len(), &x.word).cmp(&(y.word != q, *b, y.word.len(), &y.word)));
    }
    found.into_iter().map(|(_, m)| m).take(MAX).collect()
}

/// Moomu's command list for a Twitch channel. `Ok` with none when the channel doesn't use
/// Moomu or its bot is off; `Err` when Moomu couldn't be asked, so the old list can stay.
pub async fn fetch(http: &reqwest::Client, login: &str) -> Result<Vec<Command>, String> {
    if std::env::var_os("MOOMU_CHAT_DEMO").is_some() {
        return Ok(if login == "haruxee" { parse(&demo()) } else { Vec::new() });
    }
    match fetch_from(http, crate::moomu::BASE, login).await {
        // moomu.live unreachable on this network: the same server at its first address.
        Err(e) if e.is_connect() || e.is_timeout() => fetch_from(http, crate::moomu::OLD_BASE, login).await.map_err(|e| e.to_string()),
        r => r.map_err(|e| e.to_string()),
    }
}

async fn fetch_from(http: &reqwest::Client, base: &str, login: &str) -> Result<Vec<Command>, reqwest::Error> {
    let resp = http.get(format!("{base}/v1/public/{login}/commands")).timeout(std::time::Duration::from_secs(10)).send().await?;
    if !resp.status().is_success() {
        return Ok(Vec::new());
    }
    Ok(resp.json::<Value>().await.map(|v| parse(&v)).unwrap_or_default())
}

/// A sample list for checking the look without Moomu (MOOMU_CHAT_DEMO=1), shaped like
/// Moomu's answer.
fn demo() -> Value {
    let row = |name: &str, aliases: &[&str], text: &str, level: &str| serde_json::json!({ "name": name, "aliases": aliases, "text": text, "level": level });
    serde_json::json!({
        "commands": [
            row("lurk", &[], "${user} is lurking. Enjoy the stream!", "everyone"),
            row("discord", &["dc"], "Join the community: discord.gg/moomu", "everyone"),
            row("so", &["shoutout"], "Shouts out another streamer with what they last played, plus Twitch's own shoutout while live", "moderator"),
            row("song", &["currentsong", "nowplaying", "np"], "Says which song is playing, and who asked for it when it was a request", "everyone"),
            row("sr", &["songrequest", "request"], "Adds a song to the streamer's Spotify queue, from a Spotify or YouTube link or a search", "everyone"),
            row("skipsong", &["skip"], "Skips the song that is playing", "moderator"),
            row("songs", &["queue", "sl"], "Links to the song request queue", "everyone"),
            row("settitle", &[], "Changes the stream title", "moderator"),
            row("setgame", &[], "Changes the stream category", "moderator"),
            row("uptime", &[], "How long the stream has been live, or offline", "everyone"),
            row("commands", &[], "Links to this channel's list of commands", "everyone"),
            row("filesay", &[], "Posts each line of a text file, one every 2 seconds", "broadcaster"),
        ],
        "counters": [{ "name": "deaths", "label": "Deaths", "value": 6, "enabled": true }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list() -> Vec<Command> {
        parse(&json!({
            "channel": "Haruxee", "login": "haruxee",
            "commands": [
                {"name": "lurk", "aliases": [], "text": "${user} is   lurking\n now", "usage": "!lurk", "level": "everyone", "cooldown": 0, "builtin": false},
                {"name": "so", "aliases": ["shoutout"], "text": "Shouts out another streamer", "usage": "!so @name", "level": "moderator", "cooldown": 0, "builtin": true},
                {"name": "song", "aliases": ["currentsong", "nowplaying", "np"], "text": "Says which song is playing", "usage": "!song", "level": "everyone", "cooldown": 10, "builtin": true},
                {"name": "sr", "aliases": ["songrequest", "request"], "text": "Adds a song", "usage": "!sr", "level": "everyone", "cooldown": 0, "builtin": true},
                {"name": "settitle", "aliases": [], "text": "Changes the title", "usage": "!settitle words", "level": "broadcaster", "cooldown": 0, "builtin": true},
                {"name": "", "aliases": [], "text": "nameless", "level": "everyone"},
                {"name": "two words", "aliases": [], "text": "bad", "level": "everyone"}
            ],
            "counters": [{"name": "deaths", "label": "Deaths", "value": 6, "enabled": true}, {"name": "lurk", "label": "Dup", "value": 1, "enabled": true}]
        }))
    }

    fn words(m: &[Match]) -> Vec<&str> {
        m.iter().map(|m| m.word.as_str()).collect()
    }

    #[test]
    fn reads_moomus_list() {
        let l = list();
        assert_eq!(l.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["lurk", "so", "song", "sr", "settitle", "deaths"]);
        assert_eq!(l[0].about, "${user} is lurking now");
        assert_eq!(l[1].level, Level::Moderator);
        assert_eq!(l[5].about, "Shows the Deaths counter");
        assert!(parse(&json!({})).is_empty());
        assert!(parse(&json!("not found")).is_empty());
    }

    #[test]
    fn platform_support_applies_before_alias_matching_and_result_limit() {
        use Platform::*;
        let scoped = parse(&json!({
            "platforms":["kick","twitch","youtube"],
            "commands":[
                {"name":"shout","aliases":["so"],"platforms":["twitch"]},
                {"name":"song","platforms":["kick","youtube"]},
                {"name":"shared","platforms":["kick","twitch","youtube"]},
                {"name":"closed","platforms":[]},
                {"name":"other","platforms":["future"]}
            ],
            "counters":[{"name":"deaths"}]
        }));
        let selected = |targets: &[Platform]| matches(&scoped, "", Level::Broadcaster, targets);
        assert_eq!(words(&selected(&[Kick])), ["deaths", "shared", "song"]);
        assert_eq!(words(&selected(&[YouTube])), ["deaths", "shared", "song"]);
        assert_eq!(words(&selected(&[Twitch])), ["deaths", "shared", "shout"]);
        assert_eq!(words(&selected(&[Kick, YouTube])), ["deaths", "shared", "song"]);
        assert_eq!(words(&selected(&[Twitch, YouTube])), ["deaths", "shared"]);
        assert!(selected(&[]).is_empty());
        assert_eq!(words(&matches(&scoped, "so", Level::Broadcaster, &[Twitch])), ["so"]);
        assert_eq!(words(&matches(&scoped, "so", Level::Broadcaster, &[Kick])), ["song"]);
        let mut rows: Vec<_> = (0..MAX).map(|i| json!({"name":format!("a{i}"),"platforms":["twitch"]})).collect();
        rows.push(json!({"name":"zed","platforms":["kick"]}));
        assert_eq!(words(&matches(&parse(&json!({"commands":rows})), "", Level::Everyone, &[Kick])), ["zed"]);
    }

    #[test]
    fn unscoped_commands_from_older_servers_work_on_every_chat() {
        use Platform::*;
        assert_eq!(words(&matches(&list(), "", Level::Everyone, &[Kick, YouTube, Twitch])), ["deaths", "lurk", "song", "sr"]);
        let scoped = parse(&json!({"platforms":["youtube"],"commands":[{"name":"discord"}],"counters":[{"name":"deaths"}]}));
        assert!(matches(&scoped, "", Level::Everyone, &[Kick]).is_empty());
        assert_eq!(words(&matches(&scoped, "", Level::Everyone, &[YouTube])), ["deaths", "discord"]);
    }

    #[test]
    fn so_lists_so_then_song() {
        let m = matches(&list(), "so", Level::Broadcaster, &[Platform::Twitch]);
        assert_eq!(words(&m), ["so", "song", "songrequest"]);
        // Shoutout fits by its alias too, but !so is already listed for that command.
        assert_eq!(m.iter().map(|m| m.alias_of.as_deref()).collect::<Vec<_>>(), [None, None, Some("sr")]);
    }

    #[test]
    fn aliases_fit_too() {
        let m = matches(&list(), "np", Level::Everyone, &[Platform::Twitch]);
        assert_eq!(words(&m), ["np"]);
        assert_eq!(m[0].alias_of.as_deref(), Some("song"));
        let m = matches(&list(), "re", Level::Everyone, &[Platform::Twitch]);
        assert_eq!(words(&m), ["request"]);
        assert_eq!(m[0].alias_of.as_deref(), Some("sr"));
        // Names come before aliases.
        let m = matches(&list(), "s", Level::Broadcaster, &[Platform::Twitch]);
        assert_eq!(words(&m), ["so", "sr", "song", "settitle"]);
    }

    #[test]
    fn hides_what_you_may_not_use() {
        assert_eq!(words(&matches(&list(), "s", Level::Everyone, &[Platform::Twitch])), ["sr", "song"]);
        assert_eq!(words(&matches(&list(), "s", Level::Moderator, &[Platform::Twitch])), ["so", "sr", "song"]);
    }

    #[test]
    fn typed_word_first_then_short() {
        assert_eq!(words(&matches(&list(), "", Level::Everyone, &[Platform::Twitch])), ["deaths", "lurk", "song", "sr"]);
        assert_eq!(words(&matches(&list(), "SONG", Level::Everyone, &[Platform::Twitch])), ["song", "songrequest"]);
        assert!(matches(&list(), "zzz", Level::Broadcaster, &[Platform::Twitch]).is_empty());
        assert!(matches(&[], "", Level::Broadcaster, &[Platform::Twitch]).is_empty());
    }

    #[test]
    fn at_most_eight() {
        let many: Vec<Command> =
            (0..20).map(|i| Command { name: format!("c{i:02}"), aliases: vec![], about: String::new(), level: Level::Everyone, platforms: None }).collect();
        assert_eq!(matches(&many, "c", Level::Everyone, &[Platform::Twitch]).len(), MAX);
    }

    #[tokio::test]
    async fn asks_moomus_public_list() {
        let (base, seen) = crate::moomu::tests::canned(vec![
            (200, r#"{"commands":[{"name":"lurk","aliases":[],"text":"lurking","level":"everyone"}],"counters":[]}"#),
            (404, r#"{"error":"off"}"#),
        ])
        .await;
        let http = crate::moomu::http_client().unwrap();
        let got = fetch_from(&http, &base, "haruxee").await.unwrap();
        assert_eq!(got.len(), 1);
        assert!(fetch_from(&http, &base, "nobody").await.unwrap().is_empty());
        let seen = seen.lock().unwrap();
        assert!(seen[0].starts_with("GET /v1/public/haruxee/commands HTTP"));
        assert!(!seen[0].to_lowercase().contains("authorization"));
    }
}
