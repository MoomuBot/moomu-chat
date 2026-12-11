//! Kick's own chat badge icons (see `assets/kick-badges/README.md`), built into the app. Kick
//! lines carry them as `kick-badge:<file>` image keys, which [`crate::images`] draws from here.

/// The image key prefix for a built-in Kick badge.
pub const SCHEME: &str = "kick-badge:";

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!("../assets/kick-badges/", $name, ".svg")))),*]
    };
}

#[rustfmt::skip]
const ICONS: &[(&str, &str)] = icons![
    "broadcaster", "moderator", "vip", "og", "founder", "subscriber", "verified", "staff", "bot", "sidekick",
    "sub_gifter-1", "sub_gifter-5", "sub_gifter-10", "sub_gifter-25", "sub_gifter-50", "sub_gifter-100", "sub_gifter-150",
    "sub_gifter-200", "sub_gifter-250", "sub_gifter-300", "sub_gifter-350", "sub_gifter-400", "sub_gifter-450",
    "sub_gifter-500", "sub_gifter-550", "sub_gifter-600", "sub_gifter-650", "sub_gifter-700", "sub_gifter-750",
    "sub_gifter-800", "sub_gifter-850", "sub_gifter-900", "sub_gifter-950", "sub_gifter-1000", "sub_gifter-2000",
    "sub_gifter-3000", "sub_gifter-4000", "sub_gifter-5000",
];

/// Gift counts where the sub gifter badge changes, as kick.com has them.
const GIFT_TIERS: &[u64] =
    &[1, 5, 10, 25, 50, 100, 150, 200, 250, 300, 350, 400, 450, 500, 550, 600, 650, 700, 750, 800, 850, 900, 950, 1000, 2000, 3000, 4000, 5000];

/// The icon file for one of Kick's badge types, `count` being the gifts for a sub gifter.
pub fn file(kind: &str, count: Option<u64>) -> Option<String> {
    match kind {
        "sub_gifter" => {
            let n = count.unwrap_or(1).max(1);
            let tier = GIFT_TIERS.iter().rev().find(|t| n >= **t).copied().unwrap_or(1);
            Some(format!("sub_gifter-{tier}"))
        }
        k if ICONS.iter().any(|(n, _)| *n == k) => Some(k.to_string()),
        _ => None,
    }
}

/// The image key for a Kick badge type, when Moomu Chat has Kick's icon for it.
pub fn key(kind: &str, count: Option<u64>) -> Option<String> {
    file(kind, count).map(|f| format!("{SCHEME}{f}"))
}

/// The SVG behind an image key, when it is a built-in Kick badge.
pub fn svg(key: &str) -> Option<&'static str> {
    let name = key.strip_prefix(SCHEME)?;
    ICONS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gifter_tiers_follow_kick() {
        assert_eq!(file("sub_gifter", Some(1)).as_deref(), Some("sub_gifter-1"));
        assert_eq!(file("sub_gifter", Some(4)).as_deref(), Some("sub_gifter-1"));
        assert_eq!(file("sub_gifter", Some(24)).as_deref(), Some("sub_gifter-10"));
        assert_eq!(file("sub_gifter", Some(149)).as_deref(), Some("sub_gifter-100"));
        assert_eq!(file("sub_gifter", Some(1999)).as_deref(), Some("sub_gifter-1000"));
        assert_eq!(file("sub_gifter", Some(90_000)).as_deref(), Some("sub_gifter-5000"));
        assert_eq!(file("sub_gifter", None).as_deref(), Some("sub_gifter-1"));
        assert_eq!(file("sub_gifter", Some(0)).as_deref(), Some("sub_gifter-1"));
    }

    #[test]
    fn known_types_only() {
        assert_eq!(key("moderator", None).as_deref(), Some("kick-badge:moderator"));
        assert_eq!(file("og", None).as_deref(), Some("og"));
        assert_eq!(file("level", Some(3)), None);
        assert_eq!(file("../moderator", None), None);
        assert!(svg("kick-badge:vip").is_some_and(|s| s.starts_with("<svg")));
        assert!(svg("kick-badge:nope").is_none() && svg("https://x/vip").is_none());
    }

    #[test]
    fn every_icon_draws() {
        for (name, svg) in ICONS {
            let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default());
            assert!(tree.is_ok(), "{name} doesn't parse");
        }
        for t in GIFT_TIERS {
            assert!(svg(&key("sub_gifter", Some(*t)).unwrap()).is_some(), "no icon for tier {t}");
        }
    }
}
