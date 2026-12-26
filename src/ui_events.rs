//! What background work tells the window. Each send also asks the window to redraw.

use crate::lines::ChatEvent;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct User {
    pub login: String,
    pub user_id: String,
    /// Moomu keeps this sign-in.
    pub moomu: bool,
    /// Your own tab: your Twitch login, or your Kick or YouTube chat's key when the channel
    /// has no Twitch. Empty when none of them is linked.
    pub home: String,
}

/// What Twitch says about a chatter, for their card.
#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub login: String,
    pub name: String,
    pub avatar: String,
    /// "2020-07-17", as Twitch gives it.
    pub created: String,
    pub followers: Option<u64>,
    /// When they followed the channel the card is for: None where you may not see it, and
    /// empty when they do not follow.
    pub following_since: Option<String>,
    /// The channel the card was opened in.
    pub channel: String,
    /// Their subscription to that channel, where Twitch tells you: your own channel only.
    pub sub: SubCheck,
}

/// What Twitch said when asked whether someone subscribes to your channel.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum SubCheck {
    /// Not asked: someone else's channel, or the answer hasn't come yet.
    #[default]
    Unknown,
    /// The sign-in is from before Moomu Chat asked for subscriber lists.
    NoScope,
    No,
    Yes {
        tier: u8,
        gift_from: Option<String>,
    },
}

/// What went wrong with the Twitch account or connection.
#[derive(Clone, Copy, PartialEq)]
pub enum Problem {
    /// Twitch no longer accepts the sign-in.
    Rejected,
    /// Signed in before some permissions were asked for.
    Scopes,
    /// Chat cannot reach Twitch.
    Offline,
    /// Moomu keeps Twitch signed in once Twitch allows it in the browser.
    Allow,
}

/// Where a Kick or YouTube sign-in stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum AccountState {
    #[default]
    Off,
    /// The browser is open for the sign-in.
    Waiting,
    On {
        name: String,
        avatar: String,
        /// Moomu keeps this sign-in for this computer.
        moomu: bool,
    },
    /// The sign-in didn't work, and why.
    Failed(String),
}

/// Where the Moomu sign-in stands. Moomu relays your own Kick chat.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum MoomuState {
    #[default]
    Off,
    /// Waiting for the code to be approved in the browser.
    Waiting {
        code: String,
    },
    /// Signed in, for this channel. `control` says the sign-in is Moomu Control's.
    On {
        name: String,
        control: bool,
        live: bool,
    },
    Failed(String),
}

pub enum Ui {
    /// A reader is waiting, with the actual delay assigned by its retry loop.
    /// A successful read reports None so the timed notice disappears immediately.
    YouTubeReader {
        channel: String,
        pause: Option<(&'static str, std::time::Duration)>,
    },
    Delivery {
        room: String,
        attempt: u64,
        result: Result<(), String>,
        failed: Vec<crate::platform::Platform>,
    },
    /// The Moomu sign-in, or its live feed, changed.
    Moomu(MoomuState),
    Workspace(crate::moomu::Me),
    Checks(crate::moomu::Checks),
    CommandsChanged,
    /// A Kick or YouTube sign-in changed. `client_id` is the app it uses or would use, and
    /// `has_secret` says whether its secret is saved.
    Account {
        platform: crate::platform::Platform,
        state: AccountState,
        client_id: String,
        has_secret: bool,
    },
    /// Something the person can fix by reconnecting or signing out.
    Problem {
        kind: Problem,
        text: String,
    },
    /// The connection came back.
    ProblemGone,
    /// Restored or finished signing in.
    SignedIn(User),
    SignedOut {
        /// Signed in to Moomu, which needs Twitch's OK once at this page.
        allow: Option<String>,
    },
    /// Moomu needs Twitch's OK once at `url` to keep Twitch signed in here.
    Allow {
        url: String,
        text: String,
    },
    /// Lines for one channel's chat, by its login.
    Chat {
        channel: String,
        batch: Vec<ChatEvent>,
    },
    /// A platform's available emotes changed after the tab opened.
    EmotesChanged {
        channel: String,
        platform: crate::platform::Platform,
    },
    /// A channel's emotes and badges are loaded.
    ChatReady {
        channel: String,
    },
    /// A hype train, poll, prediction or Shared Chat change in a channel.
    Live {
        channel: String,
        live: crate::live::Live,
    },
    /// Moomu Chat is in a channel's chat now: its id and display name.
    Joined {
        channel: String,
        id: String,
        name: String,
    },
    /// A channel could not be joined, and why.
    JoinFailed {
        channel: String,
        why: String,
    },
    /// What the signed-in person may do in a channel, from Twitch's USERSTATE.
    Role {
        channel: String,
        moderator: bool,
        broadcaster: bool,
    },
    /// A passing line for the title bar; `bad` ones also wait in the bell.
    Note {
        text: String,
        bad: bool,
    },
    /// Who someone is, for their card.
    Profile(Profile),
    /// Channel pictures by channel id, for Shared Chat.
    Avatars(Vec<(String, String)>),
    /// Which of the `checked` channels are streaming now.
    OnAir {
        checked: Vec<String>,
        live: Vec<String>,
    },
    /// A newer version is ready to install.
    UpdateReady(String),
    UpdateChecked(bool),
    InstallFailed(String),
}

pub type Notify = Arc<dyn Fn(Ui) + Send + Sync>;
