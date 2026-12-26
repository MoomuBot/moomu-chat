//! Keep moderation state with the message, including in longer-lived viewer history.
use super::*;
use crate::settings::Settings;

impl Row {
    pub(super) fn snapshot(&self, seq: u64) -> Self {
        Self { gone: self.gone, mark: self.mark, faded: self.faded, ..Self::new(seq, self.ev.clone()) }
    }

    pub(super) fn hidden(&self, prefs: &Settings) -> bool {
        (self.gone && prefs.hide_deleted) || (!prefs.show_blocked && self.login().is_some_and(|login| prefs.is_blocked(login)))
    }
}

impl Room {
    pub(super) fn remove_content(&mut self, ev: &ChatEvent, card: Option<&mut VecDeque<Row>>) {
        let matches = |id: &str, login: &str| match ev {
            ChatEvent::Deleted { id: target } => !id.is_empty() && target == id,
            ChatEvent::UserCleared { login: target } => !login.is_empty() && target == login,
            // Only Twitch emits room-wide CLEARCHAT, even when this tab merges several sources.
            ChatEvent::Cleared => !login.is_empty() && Platform::of(login) == Platform::Twitch,
            _ => false,
        };
        let mut removed = HashSet::new();
        if let ChatEvent::Deleted { id } = ev {
            removed.insert(id.clone());
        }
        for row in self.rows.iter_mut().chain(&mut self.held).chain(self.history.values_mut().flatten()).chain(card.into_iter().flatten()) {
            if matches(row.id().unwrap_or_default(), row.login().unwrap_or_default()) {
                if let Some(id) = row.id() {
                    removed.insert(id.to_owned());
                }
                row.gone = true;
                row.layout = None;
            }
            if let ChatEvent::Msg { reply, reply_me, .. } = &mut row.ev {
                if reply.as_ref().is_some_and(|r| matches(&r.id, &r.login)) {
                    if let Some(parent) = reply.take() {
                        removed.insert(parent.id);
                    }
                    *reply_me = false;
                    row.layout = None;
                }
            }
        }
        if let Some(pin) = self.live.pin.take() {
            if matches(&pin.id, &pin.login) {
                removed.insert(pin.id);
            } else {
                self.live.pin = Some(pin);
            }
        }
        if let Some(pin) = self.live.twitch_pin.take() {
            if matches(&pin.id, &pin.name.to_lowercase()) || removed.contains(&pin.id) {
                removed.insert(pin.id);
            } else {
                self.live.twitch_pin = Some(pin);
            }
        }
        self.live.kick_gifts.retain(|gift| !matches("", &format!("kick:{}", gift.name.to_lowercase())));
        // A delayed pin refresh or quote may arrive after a deletion.
        self.removed.extend(removed.into_iter().filter(|id| !id.is_empty()));
        while self.removed.len() > MAX_HELD + MAX_ROWS {
            self.removed.pop_front();
        }
    }
}

impl App {
    pub(super) fn resolve_block(&self, typed: &str) -> Result<String, String> {
        resolve(typed, self.rooms.iter().flat_map(|room| room.rows.iter().chain(&room.held)))
    }
}

fn resolve<'a>(typed: &str, rows: impl Iterator<Item = &'a Row>) -> Result<String, String> {
    const HELP: &str = "Use twitch:name, kick:name or yt:channelID.";
    let name = typed.trim().trim_start_matches('@');
    if let Some((prefix, key)) = name.split_once(':') {
        let key = key.trim().trim_start_matches('@');
        if key.is_empty() || key.contains(':') || key.chars().any(char::is_whitespace) {
            return Err(HELP.into());
        }
        return match prefix.to_ascii_lowercase().as_str() {
            "twitch" => Ok(key.to_lowercase()),
            "kick" => Ok(format!("kick:{}", key.to_lowercase())),
            "yt" | "youtube" => Ok(format!("yt:{key}")),
            _ => Err(HELP.into()),
        };
    }
    let mut found = HashSet::new();
    for row in rows.filter(|row| !row.gone) {
        if let ChatEvent::Msg { login, name: display, .. } = &row.ev {
            let bare = crate::platform::bare(login);
            let by_id = if login.starts_with("yt:") { bare == name } else { bare.eq_ignore_ascii_case(name) };
            if by_id || display.trim_start_matches('@').eq_ignore_ascii_case(name) {
                found.insert(login);
            }
        }
    }
    match found.len() {
        1 => Ok(found.into_iter().next().unwrap().clone()),
        0 => Err(format!("No recent match. {HELP}")),
        _ => Err(format!("Multiple people match. {HELP}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_resolve_only_to_an_unambiguous_identity() {
        let twitch = Row::new(1, super::super::tests::msg("hi", false));
        let mut yt = twitch.snapshot(2);
        if let ChatEvent::Msg { login, .. } = &mut yt.ev {
            *login = "yt:UCAbC".into();
        }
        assert_eq!(resolve("@Ana", [&yt].into_iter()).unwrap(), "yt:UCAbC");
        assert!(resolve("ana", [&yt, &twitch].into_iter()).is_err());
        assert!(resolve("unknown", [&yt, &twitch].into_iter()).is_err());
        for (input, key) in [("yt:UCAbC", "yt:UCAbC"), ("kick:AnA", "kick:ana"), ("twitch:Ana", "ana")] {
            assert_eq!(resolve(input, std::iter::empty()).unwrap(), key);
        }
    }
}
