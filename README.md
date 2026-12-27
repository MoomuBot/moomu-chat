# Moomu Chat

[Moomu Chat](https://github.com/MoomuBot/moomu-chat/releases/latest) puts Twitch, Kick and YouTube in one native desktop window. Sign in with Moomu, then manage connected channels in Settings → Accounts. A channel can have its own tab, or you can read your own chats together.

[Set up multistream chat](https://moomu.live/tools/multistream-chat) to combine Twitch, Kick and YouTube Live, choose where replies go and check why a Kick tab is quiet.

## Your channel and Control

Chat uses a channel you own. If you also manage someone else's channel, their sign-ins stay private. In **Settings → Accounts**, check which accounts are live, reconnect an expired sign-in, or open the matching channel on moomu.live to edit commands, timers and moderation. Changes to your commands refresh the `!` suggestions across your own chats.

If Chat is using Control's sign-in, changing accounts or signing out in Control ends that Chat session. Signing out in Chat leaves Control signed in. You can also sign in to Chat separately.

### Switching chatbots

Leave the Moomu bot off while you check your imports in **Settings → Import data** on moomu.live. Start with one reply like `!discord` and test it privately in the setup guide.

- **Nightbot** · Review [permissions and skipped commands](https://moomu.live/tools/nightbot-alternative). Moomu maps the Regulars access level to Subscribers. Verify the intended audience before enabling it.
- **StreamElements** · Check [which timers and balances transfer](https://moomu.live/tools/streamelements-alternative). You can keep your OBS scenes in place while you try Moomu Chat.

Disable duplicate replies and reminders in the old bot before turning on the new one.

## Reading and catching up

Open **Settings → Appearance** to change the interface font, scale, theme or motion. The default pairs Inter with Plus Jakarta Sans for headings. JetBrains Mono keeps timestamps, countdowns, login codes and regular expressions aligned. **Settings → Reading** can follow that font or use its own. Adjust the size, weight, line spacing and padding against the sample message. You can reset typography without clearing accounts or moderation rules.

Use **Ctrl+F** to find a name or a phrase in the current tab’s recent messages. Narrow the results by source and message type. **Back to live** or **Ctrl+End** returns to the newest messages. Press **F1** for keyboard help.

## Sending a message

Check the destination above the message field before you send. New installations start with one destination. You can select multiple services, and a reply goes to the service the message came from. A YouTube reply uses an @mention. When three services are available, you can choose any pair. If only some destinations accept a message, the restored draft targets the ones that missed it. Review the recipients and press Enter to retry.

Use **Ctrl+T** to add a channel, **Ctrl+Tab** to switch tabs and **Ctrl+1** through **Ctrl+9** to jump to a tab. Drafts and sent history belong to the channel. A long draft wraps to three lines and scrolls after that. Press **Enter** to send. Use **↑** from an empty field to recall a message. If a connection drops, unsent drafts can return when the same account reconnects to the same room. These drafts stay in memory and disappear when you quit.

## Emotes

Open the smile button or type `:` followed by a name. Pick a result with **Tab** or **Enter**. The picker, autocomplete and message field use the same list for the current destination. When sending to multiple services, choose one destination to see its exclusive sets.

- **Twitch** supplies your subscriptions and eligible follower emotes through [Get User Emotes](https://dev.twitch.tv/docs/api/reference/chat#get-user-emotes). If you connected an earlier version, choose **Connect Twitch emotes** in the picker and approve the additional `user:read:emotes` permission. Twitch, 7TV, BetterTTV and FrankerFaceZ emotes are supported.
- **Kick** uses its public emote catalog, the channel's 7TV set and global extension emotes. Incoming messages support both bracketed codes and character positions. The catalog identifies subscriber restrictions but gives no list of your subscriptions to other creators. Chat offers your own channel's restricted set and leaves unverified restricted sets out of suggestions.
- **YouTube** includes 100 global YouTube emoji shortcuts plus supported extension emotes. Its [live chat API](https://developers.google.com/youtube/v3/live/docs/liveChatMessages) does not provide a per-viewer custom membership emoji catalog. Unknown shortcuts remain visible as text.

## While streaming

- Twitch polls are hidden by default. Turn on **Settings → Reading → Live events → Show Twitch polls** to see an active poll above chat. YouTube polls, Twitch predictions, hype trains and Shared Chat stay visible independently. YouTube results appear only when available.
- Right-click a message for **Pin for me**. A local pin stays in your window. Authorized Twitch moderators can also pin and unpin publicly. Chat reads the current [Twitch pin](https://dev.twitch.tv/docs/api/reference/chat#get-pinned-chat-message) when you join and periodically while connected. Kick gifts respect the timer in the gift event. Ordinary Kick moderator pins are unavailable.
- Open a chatter's card for message history and available moderation actions. Moderator permissions are checked by each service.
- Twitch uses IRC and EventSub. Recent Twitch history comes from [recent-messages.robotty.de](https://recent-messages.robotty.de). Kick sends messages from the connected channel through Moomu's webhooks. Other Kick tabs are send-only.
- Your linked YouTube broadcast uses Moomu’s existing chat reader. The bot, merged chat and separate tabs share that connection. Other broadcasts have their own reader, shared by all tabs for that live chat. Moomu pauses on temporary limits and reconnects after the daily allowance resets at midnight Pacific. A direct video link also works when channel searches are limited.

## Develop

```sh
cargo run
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

Set `MOOMU_CHAT_DEMO=1` for a sample channel without signing in. Add `MOOMU_CHAT_DEMO_SHOWCASE=1` for the mixed chat used in the landing page capture and `MOOMU_CHAT_DEMO_THEME=light` to check the light theme.

On Linux you need `libxkbcommon-dev libgl1-mesa-dev libwayland-dev libx11-dev libssl-dev libdbus-1-dev`.

## Release

Bump `version` in `Cargo.toml`, then run the Release workflow (or push a tag `v<version>`). It builds installers with [cargo-packager](https://github.com/crabnebula-dev/cargo-packager). With the `TAURI_SIGNING_PRIVATE_KEY` secret set, it signs the update files and publishes `latest.json`, and installed copies offer "Restart to update" in a toast and in Settings > About. The matching public key is `UPDATE_PUBKEY` in `src/backend.rs`.

The desktop UI uses Inter, Plus Jakarta Sans and JetBrains Mono. Font licenses are in [assets/fonts](assets/fonts). The application icon source is [assets/logo.svg](assets/logo.svg).
