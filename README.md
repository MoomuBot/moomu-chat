# Moomu Chat

Twitch, Kick and YouTube chat as its own desktop app, in Moomu's look. Fully native Rust: the window is drawn on the GPU with [egui](https://github.com/emilk/egui), with no web view, so it starts fast and stays light in busy chats.

## What it does

- Any number of Twitch chats in tabs: your own and any other channel, whether or not you moderate there. Join with + or Ctrl+T, switch with Ctrl+Tab or Ctrl+1 to 9, reorder or leave from a tab's right-click menu. The tabs come back on the next launch, and a dot marks unread lines (red when someone mentions you).
- Reads each chat over Twitch IRC (`wss://irc-ws.chat.twitch.tv`), with the last 150 messages from [recent-messages.robotty.de](https://recent-messages.robotty.de) so it is never empty on open.
- Emotes from Twitch, 7TV, BTTV and FFZ, including animated and zero width ones. Twitch badges come from Helix.
- Highlights drawn as Twitch does: the row tinted, a colored edge, and a label in the same color (Mentions you, Replying to you, First message, First this stream, Hype Chat, Suspicious, Restricted).
- Live channel events above your own channel's chat, from Twitch EventSub: hype trains (regular, Golden Kappa, Treasure, Mythic and shared trains, with level, progress, time left and top contributors), polls, predictions (with lock, winner and refunds), and Shared Chat (which channels are in it, and a tag on messages from the other channels). Whatever is running when the app opens shows straight away.
- Announcements in their color, raids, subs and gifts as cards in chat, and Hype Chat amounts on paid messages.
- Pin any message above chat from its right-click menu. Twitch has no public API for its own pinned messages, so these pins live in Moomu Chat.
- Sends as you (Helix Send Chat Message), with replies, Tab completion of emotes and names, and Up/Down for what you sent. Typing `:` and two letters lists matching emotes and emoji (arrows or the mouse to pick, Tab or Enter to put one in, Esc to close), and emotes show as pictures in the message box once a space follows them.
- Each tab shows whether that channel is live, offline or still joining.
- Moderation shows only in chats where Twitch says you are a mod, and in your own. Right-click a message to copy, reply, pin or delete it. Click a name for their card, which opens as its own window beside chat: followers, account age and follow date, mention and Open on Twitch, timeouts from 1s to 1w, ban (it asks once), unban, shoutout, mod and VIP in your own chat, and their messages in that chat. Typed commands: `/ban`, `/unban`, `/timeout name [10m] [reason]`, `/untimeout`, `/clear`.
- Built for busy chats: lines arrive in batches every 50 ms, each line is laid out once, only rows on screen are drawn, the list keeps 600 rows, and chat holds still while your pointer moves over it.
- Kick and YouTube chats beside Twitch. Paste a kick.com or youtube.com link into + to open one in its own tab. Once you sign in to Kick or YouTube in Settings > Account, your own chats there also show in your Twitch tab, each line with a small square saying where it came from, and what you send there goes to every platform in it (both can be turned off). Badges, emotes where the platform has them, Super Chats and memberships show as they do on the platform, and delete, timeout, ban and unban work where you moderate. YouTube messages are cut at 200 characters, as YouTube does. TikTok has no official chat API, so it is not supported.
- Keep on top, dark, light or system theme, reduced motion, and a Settings window with search. The window remembers its size and place.

## Sign in

The usual way is **Sign in with Moomu**: approve the code on moomu.live, and allow Moomu on Twitch once. Moomu keeps the Twitch sign-in (and Kick's, once Kick is linked on moomu.live's Platforms page) and renews it, and Moomu Chat asks it for a working token whenever Twitch or Kick says the old one ran out (`GET /v1/channels/{key}/platforms/{twitch|kick}/token`, see `src/moomu.rs`). Nothing that renews a sign-in is kept on this computer, so the sign-in never runs out here. Moomu Control's Moomu sign-in on the same computer works too, so one sign-in covers both apps.

Or sign in with your own Twitch app: Moomu Chat uses Twitch's device sign-in, so it needs a Twitch application with Client Type **Public**. If Moomu Control is signed in to Twitch on the same computer, its Client ID is filled in for you. Scopes: `chat:read user:write:chat moderator:manage:banned_users moderator:manage:chat_messages channel:read:hype_train channel:read:polls channel:read:predictions`. Tokens live in the operating system's credential store under `app.moomu.chat` (copied from `app.sylva.chat` the first time Moomu Chat opens). If you signed in before the last three scopes were added, chat says so; sign out and in again.

### Kick

Make an app at [kick.com/settings/developer](https://kick.com/settings/developer) with the redirect URL `http://localhost:51743/kick`, then paste its Client ID and Client secret into Settings > Account > Kick and press Sign in with Kick. Scopes: `user:read channel:read chat:write moderation:ban moderation:chat_message:manage events:subscribe`. Sending and moderation use Kick's public API. Kick only delivers chat messages to webhooks, so lines from your own Kick channel come in through Moomu: sign in under Settings > Account > Moomu (or let Moomu Chat use Moomu Control's sign-in on the same computer), and Moomu's live feed at moomu.live passes Kick's `chat.message.sent` events on (`src/moomu.rs`, parsed in `src/kick.rs`). Other people's Kick channels can be sent to, but their lines don't show.

### YouTube

In a [Google Cloud](https://console.cloud.google.com/apis/credentials) project, turn on the YouTube Data API v3, set up the OAuth consent screen, and make an OAuth client of the type **Desktop app**. Paste its Client ID and Client secret into Settings > Account > YouTube and press Sign in with YouTube. Scope: `https://www.googleapis.com/auth/youtube.force-ssl`. Every read and send counts against the project's daily quota (10,000 units by default); Google takes requests for more in the console.

Kick and YouTube tokens and secrets live in the same credential store as Twitch's.

## Develop

```sh
cargo run                      # MOOMU_CHAT_DEMO=1 cargo run shows sample chat without signing in
cargo test && cargo clippy --all-targets
```

On Linux you need `libxkbcommon-dev libgl1-mesa-dev libwayland-dev libx11-dev libssl-dev libdbus-1-dev`.

## Release

Bump `version` in `Cargo.toml`, then run the Release workflow (or push a tag `v<version>`). It builds installers with [cargo-packager](https://github.com/crabnebula-dev/cargo-packager). With the `TAURI_SIGNING_PRIVATE_KEY` secret set, it signs the update files and publishes `latest.json`, and installed copies offer "Restart to update" in a toast and in Settings > About. The matching public key is `UPDATE_PUBKEY` in `src/backend.rs`.

Fonts: Stack Sans Text, Headline and Notch (SIL Open Font License, `assets/fonts/LICENSE-StackSans.txt`) and Geist Mono (SIL Open Font License, `assets/fonts/LICENSE-Geist.txt`). Icons are the design guide's own, drawn in `src/icons.rs`.
