# Kick badges

Kick's own chat badge icons, so Kick lines in Moomu Chat carry the same badges kick.com shows.

Kick doesn't publish these as image files or through its public API: kick.com's web app draws them from SVG icon data in its scripts. These files are that icon data written out as SVG, unchanged (shapes and colours), as collected in [Jarchi](https://github.com/MamadPoker/Jarchi/tree/main/assets/kick-badges) (checked against kick.com in October 2026). Kick's founder icon also blends a small PNG texture over its "1"; `founder.svg` leaves that layer out.

| File | Kick badge type |
| --- | --- |
| `broadcaster.svg` | `broadcaster` (Host) |
| `moderator.svg` | `moderator` |
| `vip.svg` | `vip` |
| `og.svg` | `og` |
| `founder.svg` | `founder` |
| `subscriber.svg` | `subscriber`, Kick's default for channels without their own sub badges |
| `verified.svg` | `verified` |
| `staff.svg` | `staff` |
| `bot.svg` | `bot` |
| `sidekick.svg` | `sidekick` |
| `sub_gifter-N.svg` | `sub_gifter`: kick.com shows tier N from N gifted subs until the next tier |

A channel's own subscriber badges aren't in Kick's public API, so subscribers get Kick's default badge.

These icons belong to Kick and are used only to show the badges Kick shows in its own chat.
