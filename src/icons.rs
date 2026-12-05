//! The app's line icons, drawn from the design guide's SVG paths (24 by 24, round caps
//! and joins) and rasterised once per size at the screen's scale, then tinted when painted.
//!
//! Stroke follows the guide: 1.75 at 16 and 20px, 2 at 14 and 24px and up.

use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Name and inner SVG of each icon. `currentColor` is drawn white and tinted.
const ICONS: &[(&str, &str)] = &[
    ("chat", r#"<path d="M5 5h14a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1h-8l-4 3v-3H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z"/>"#),
    ("star", r#"<path d="M12 3l2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z"/>"#),
    ("spark", r#"<path d="M12 3l2 7 7 2-7 2-2 7-2-7-7-2 7-2z"/>"#),
    ("bot", r#"<rect x="5" y="8" width="14" height="11"/><path d="M12 4v4M9 13h.01M15 13h.01"/>"#),
    ("caret", r#"<path d="M6 9l6 6 6-6"/>"#),
    ("check", r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#),
    ("x", r#"<path d="M6 6l12 12M18 6L6 18"/>"#),
    ("reply", r#"<path d="M9 14L4 9l5-5"/><path d="M4 9h10a6 6 0 0 1 6 6v4"/>"#),
    ("pin", r#"<path d="M12 16v6"/><path d="M8 3h8l-1 6 3 3v2H6v-2l3-3z"/>"#),
    ("copy", r#"<rect x="8" y="8" width="12" height="12"/><path d="M16 8V4H4v12h4"/>"#),
    ("trash", r#"<path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/>"#),
    ("clock", r#"<circle cx="12" cy="12" r="8"/><path d="M12 8v4l3 2"/>"#),
    ("ban", r#"<circle cx="12" cy="12" r="8"/><path d="M6.5 6.5l11 11"/>"#),
    ("more", r#"<path d="M5 12h.01M12 12h.01M19 12h.01" stroke-width="3"/>"#),
    ("down", r#"<path d="M12 5v14M6 13l6 6 6-6"/>"#),
    ("send", r#"<path d="M4 12l16-8-6 16-3-7z"/><path d="M11 13l9-9"/>"#),
    ("user", r#"<circle cx="12" cy="8" r="4"/><path d="M4 21c1-4 4-6 8-6s7 2 8 6"/>"#),
    (
        "gear",
        r#"<circle cx="12" cy="12" r="3"/><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M5.6 18.4l2.1-2.1M16.3 7.7l2.1-2.1"/>"#,
    ),
    ("refresh", r#"<path d="M20 11a8 8 0 0 0-14-5L4 8"/><path d="M4 4v4h4"/><path d="M4 13a8 8 0 0 0 14 5l2-2"/><path d="M20 20v-4h-4"/>"#),
    ("logout", r#"<path d="M15 4h4v16h-4"/><path d="M10 8l-4 4 4 4M6 12h10"/>"#),
    ("ext", r#"<path d="M7 17L17 7M9 7h8v8"/>"#),
    ("mega", r#"<path d="M4 10v4h3l8 5V5L7 10z"/><path d="M18 9a4 4 0 0 1 0 6"/>"#),
    ("raid", r#"<path d="M4 12h12M12 6l6 6-6 6"/>"#),
    ("video", r#"<rect x="3" y="7" width="13" height="10"/><path d="M16 11l5-3v8l-5-3"/>"#),
    ("sword", r#"<path d="M14 4h6v6L9 21l-3-3z"/><path d="M5 14l5 5"/>"#),
    ("at", r#"<circle cx="12" cy="12" r="3.5"/><path d="M15.5 12v1.5a2.5 2.5 0 0 0 5 0V12a8.5 8.5 0 1 0-3.5 6.9"/>"#),
    ("note", r#"<path d="M5 4h14v16H5z"/><path d="M9 9h6M9 13h6M9 17h3"/>"#),
    ("plus", r#"<path d="M12 5v14M5 12h14"/>"#),
    ("minus", r#"<path d="M5 12h14"/>"#),
    (
        "cog",
        r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>"#,
    ),
    ("sliders", r#"<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>"#),
    ("hype", r#"<path d="M13 3L5 13.5h6L10 21l8-10.5h-6z"/>"#),
    ("poll", r#"<path d="M5 20V11M12 20V5M19 20v-6"/>"#),
    ("trend", r#"<path d="M4 16l5-5 4 4 7-7"/><path d="M15 8h5v5"/>"#),
    (
        "users",
        r#"<circle cx="9" cy="8" r="3.5"/><path d="M3 20c.7-3.5 3-5.5 6-5.5s5.3 2 6 5.5"/><path d="M16 4.5a3.5 3.5 0 0 1 0 7M18 14.8c1.6.8 2.6 2.6 3 5.2"/>"#,
    ),
    ("up", r#"<path d="M6 15l6-6 6 6"/>"#),
    ("dl", r#"<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>"#),
    ("warn", r#"<path d="M12 4l9 16H3z"/><path d="M12 10v4M12 17h.01"/>"#),
    ("info", r#"<circle cx="12" cy="12" r="8"/><path d="M12 11v5M12 8h.01"/>"#),
    ("alert", r#"<circle cx="12" cy="12" r="8"/><path d="M12 8v5M12 16h.01"/>"#),
    ("link", r#"<path d="M10 14a4 4 0 0 0 6 0l3-3a4 4 0 0 0-6-6l-1 1"/><path d="M14 10a4 4 0 0 0-6 0l-3 3a4 4 0 0 0 6 6l1-1"/>"#),
    ("doc", r#"<path d="M6 3h9l3 3v15H6z"/><path d="M9 10h6M9 14h6"/>"#),
    ("smile", r#"<circle cx="12" cy="12" r="8.5"/><path d="M8.5 14q3.5 3.5 7 0"/><path d="M9 10h.01M15 10h.01" stroke-width="2.6"/>"#),
    ("search", r#"<circle cx="11" cy="11" r="6"/><path d="M20 20l-4.5-4.5"/>"#),
    (
        "sstar",
        r#"<path fill="currentColor" stroke="none" d="M12 2.6L14.47 9.2L21.51 9.51L15.99 13.9L17.88 20.69L12 16.8L6.12 20.69L8.01 13.9L2.49 9.51L9.53 9.2Z"/>"#,
    ),
    ("crown", r#"<path fill="currentColor" stroke="none" d="M2 17V6l5.5 4.5L12 3l4.5 7.5L22 6v11ZM2 18.5h20V21H2Z"/>"#),
    ("gem", r#"<path fill="currentColor" stroke="none" d="M7 4h10l5 6-10 11L2 10Z"/>"#),
    (
        "dollar",
        r#"<path fill="currentColor" stroke="none" d="M5 4.5h14V7H5ZM5 4.5h2.5v8.75H5ZM5 10.75h14v2.5H5ZM16.5 10.75H19v8.75h-2.5ZM5 17h14v2.5H5ZM10.75 2h2.5v20h-2.5Z"/>"#,
    ),
    // Platform marks: where a line, tab or chatter comes from.
    ("p-twitch", r#"<path d="M5 4h14v10l-4 4h-4l-3 3v-3H5z"/><path d="M11 8v4M15 8v4"/>"#),
    ("p-kick", r#"<path fill="currentColor" stroke="none" d="M4 3h5v5h2V6h2V3h5v6h-2v2h-2v2h2v2h2v6h-5v-3h-2v-2H9v5H4Z"/>"#),
    ("p-yt", r#"<path fill="currentColor" stroke="none" d="M8.5 6.5l9 5.5-9 5.5z"/>"#),
];

/// Solid glyphs: filled, drawn larger in event squares.
pub fn is_solid(name: &str) -> bool {
    matches!(name, "sstar" | "crown" | "gem" | "dollar" | "p-kick" | "p-yt")
}

/// The window keys' own 16px glyphs, with square caps.
const WINDOW: &[(&str, &str)] = &[
    ("win-min", r#"<path d="M3 8h10"/>"#),
    ("win-max", r#"<rect x="3" y="3" width="10" height="10"/>"#),
    ("win-restore", r#"<rect x="3" y="5" width="8" height="8"/><path d="M5.5 5V3h7.5v7.5h-2"/>"#),
    ("win-close", r#"<path d="M3.5 3.5l9 9M12.5 3.5l-9 9"/>"#),
];

/// The leaf: one shape with its veins cut out, so it takes any single colour. Its body runs from
/// the baseline to the top of the l in the wordmark.
const LEAF_PATH: &str = "M289.1 -732.4C462.6 -578.2 539.7 -404.7 539.7 -250.6C539.7 -122 442.8 -16 318 -1.6V-102.3L442.8 -209.3Q464.8 -228.1 446 -250.1Q427.2 -272 405.2 -253.2L318 -178.5V-223.5Q321.5 -232.2 318 -240.4V-539.7Q318 -568.6 289.1 -568.6Q260.2 -568.6 260.2 -539.7V-294.1L173 -368.9Q151.1 -387.7 132.2 -365.7Q113.4 -343.8 135.4 -325L260.2 -218V-124.7Q256.7 -116.6 260.2 -107.9V-1.6C135.4 -16 38.5 -122 38.5 -250.6C38.5 -404.7 115.6 -578.2 289.1 -732.4Z";
/// The Blade wordmark in its small spacing (for 24px type and under), with the 30 degree cut on
/// the l. Outlines, since the cut l is not in any font.
const WORD_PATH: &str = "M1088.7 12.7Q1010.1 12.7 943.9 -11.2Q877.8 -35.2 834.1 -84.5Q790.4 -133.8 778.2 -209.5L935.4 -241.2Q939.3 -174.8 977.1 -142.3Q1015 -109.9 1085.3 -109.9Q1131.7 -109.9 1159.3 -122.1Q1186.9 -134.3 1199.1 -154.5Q1211.3 -174.8 1211.3 -199.2Q1211.3 -238.3 1182.2 -259Q1153.2 -279.8 1106.3 -289.1L1035.5 -302.7Q998.9 -309.6 959.8 -321.5Q920.8 -333.5 887.3 -355.7Q853.9 -377.9 833.1 -413.8Q812.4 -449.7 812.4 -503.9Q812.4 -572.8 847.8 -620.1Q883.2 -667.5 943.9 -691.7Q1004.7 -715.8 1081.9 -715.8Q1157.1 -715.8 1216.9 -692.9Q1276.7 -669.9 1315.8 -626.2Q1354.8 -582.5 1367.5 -519.5L1213.2 -487.8Q1208.8 -520 1195.4 -543.7Q1182 -567.4 1156.1 -580.3Q1130.2 -593.3 1087.3 -593.3Q1049.2 -593.3 1023 -583Q996.9 -572.8 983.5 -554.9Q970.1 -537.1 970.1 -513.2Q970.1 -478.5 1003.5 -459.7Q1037 -440.9 1095.6 -429.7L1168.3 -415Q1219.1 -405.3 1266 -382.6Q1312.8 -359.9 1342.6 -317.9Q1372.4 -275.9 1372.4 -208Q1372.4 -136.7 1336.3 -87.4Q1300.1 -38.1 1236.4 -12.7Q1172.7 12.7 1088.7 12.7ZM3073.9 12.7Q3023.6 12.7 2981.2 -5.1Q2938.7 -22.9 2913 -58.1Q2887.4 -93.3 2887.4 -146Q2887.4 -202.6 2920.1 -242.2Q2952.8 -281.7 3015.3 -302.5Q3077.8 -323.2 3166.2 -323.2H3231.6V-340.3Q3231.6 -392.6 3212.6 -418.2Q3193.6 -443.8 3149.6 -443.8Q3107.6 -443.8 3085.4 -421.6Q3063.2 -399.4 3058.3 -358.4L2909.9 -383.8Q2918.2 -427.7 2947.7 -463.1Q2977.3 -498.5 3029.5 -519.5Q3081.7 -540.5 3157.9 -540.5Q3227.7 -540.5 3276.1 -518.3Q3324.4 -496.1 3349.6 -446.3Q3374.7 -396.5 3374.7 -313V-133.8Q3374.7 -117.2 3379.4 -111.8Q3384 -106.4 3399.1 -106.4H3423.1V0H3353.7Q3296.6 0 3267 -28.6Q3248.1 -46.9 3241.3 -75.5Q3229.6 -54.6 3210.4 -35.9Q3188.7 -14.6 3155.5 -1Q3122.3 12.7 3073.9 12.7ZM1508.1 190.4V84H1596.5Q1607.2 84 1612.4 79.6Q1617.5 75.2 1621.9 63.5L1634.7 28.3L1410.9 -527.3H1573.5L1702.4 -124.7L1831.3 -527.3H1993.5L1748.3 103.5Q1729.3 152.3 1695.1 171.4Q1660.9 190.4 1615 190.4ZM2487 0 2287.3 -527.3H2449.9L2573.6 -125L2696.9 -527.3H2859L2660.3 0ZM2170.8 0Q2112.2 0 2080.7 -28.6Q2049.2 -57.1 2049.2 -110.8V-648.4L2194.7 -732.4V-133.8Q2194.7 -117.7 2199.4 -112.1Q2204 -106.4 2219.2 -106.4H2259.7V0ZM3115.9 -86.9Q3150.1 -86.9 3176.5 -102.5Q3202.8 -118.2 3218 -149.7Q3233.1 -181.2 3233.1 -228V-239.3H3171.6Q3119.3 -239.3 3090.3 -225.6Q3061.2 -211.9 3049.5 -192.1Q3037.8 -172.4 3037.8 -153.8Q3037.8 -139.2 3044.9 -123.5Q3052 -107.9 3068.8 -97.4Q3085.6 -86.9 3115.9 -86.9Z";

/// The leaf and the wordmark in their small spacing, as one lockup: units of 1000 per em, the
/// baseline at 0, the top of the l at -732.4 and the y's tail at 190.4.
pub const LOGO_W: f32 = 3423.1;
pub const LOGO_TOP: f32 = 732.4;
pub const LOGO_H: f32 = 922.9;

fn logo_svg() -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -{LOGO_TOP} {LOGO_W} {LOGO_H}"><g fill="#fff"><path d="{LEAF_PATH}"/><path d="{WORD_PATH}"/></g></svg>"##
    )
}

type Cache = Mutex<HashMap<(String, u32, u32), Option<TextureHandle>>>;

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn stroke_for(size: f32) -> f32 {
    if (15.0..23.0).contains(&size) {
        1.75
    } else {
        2.0
    }
}

fn source(name: &str, size: f32) -> Option<String> {
    if name == "logo" {
        return Some(logo_svg());
    }
    if let Some((_, inner)) = WINDOW.iter().find(|(n, _)| *n == name) {
        return Some(format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#fff" stroke-width="1.75" stroke-linecap="square">{inner}</svg>"##
        ));
    }
    let (_, inner) = ICONS.iter().find(|(n, _)| *n == name)?;
    let inner = inner.replace("currentColor", "#fff");
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round">{inner}</svg>"##,
        stroke_for(size)
    ))
}

fn rasterise(svg: &str, w: u32, h: u32) -> Option<ColorImage> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pix = resvg::tiny_skia::Pixmap::new(w.max(1), h.max(1))?;
    let size = tree.size();
    let t = resvg::tiny_skia::Transform::from_scale(w as f32 / size.width(), h as f32 / size.height());
    resvg::render(&tree, t, &mut pix.as_mut());
    Some(ColorImage::from_rgba_premultiplied([w as usize, h as usize], pix.data()))
}

pub fn texture(ctx: &egui::Context, name: &str, size: egui::Vec2) -> Option<TextureHandle> {
    let ppp = ctx.pixels_per_point();
    let (w, h) = ((size.x * ppp).round().max(1.0) as u32, (size.y * ppp).round().max(1.0) as u32);
    let key = (name.to_string(), w, h);
    let mut map = cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = map.get(&key) {
        return t.clone();
    }
    let tex =
        source(name, size.x).and_then(|svg| rasterise(&svg, w, h)).map(|img| ctx.load_texture(format!("icon-{name}-{w}x{h}"), img, TextureOptions::LINEAR));
    if tex.is_none() {
        log::warn!("icon {name} could not be drawn");
    }
    map.insert(key, tex.clone());
    tex
}

/// Paints the icon `name`, `size` points square, centred on `center`, in `color`.
pub fn paint(painter: &egui::Painter, name: &str, center: Pos2, size: f32, color: Color32) {
    let rect = Rect::from_center_size(center, egui::vec2(size, size));
    if let Some(tex) = texture(painter.ctx(), name, rect.size()) {
        painter.image(tex.id(), rect, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), color);
    }
}

/// The Sylva logo (leaf and wordmark) for `size` point type, in `color`, starting at `left` with
/// its baseline at `baseline`. Returns its right edge.
pub fn paint_logo(painter: &egui::Painter, left: f32, baseline: f32, size: f32, color: Color32) -> f32 {
    let k = size / 1000.0;
    let rect = Rect::from_min_size(egui::pos2(left, baseline - LOGO_TOP * k), egui::vec2(LOGO_W * k, LOGO_H * k));
    if let Some(tex) = texture(painter.ctx(), "logo", rect.size()) {
        painter.image(tex.id(), rect, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), color);
    }
    rect.right()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_draws() {
        for (name, _) in ICONS.iter().chain(WINDOW.iter()).chain([("logo", "")].iter()) {
            let svg = source(name, 16.0).unwrap_or_default();
            let img = rasterise(&svg, 32, 32);
            assert!(img.is_some(), "{name}");
            let img = img.unwrap_or_else(|| ColorImage::new([1, 1], vec![Color32::TRANSPARENT]));
            assert!(img.pixels.iter().any(|p| p.a() > 0), "{name} is blank");
        }
    }

    #[test]
    fn strokes_follow_the_guide() {
        assert_eq!(stroke_for(14.0), 2.0);
        assert_eq!(stroke_for(16.0), 1.75);
        assert_eq!(stroke_for(20.0), 1.75);
        assert_eq!(stroke_for(24.0), 2.0);
    }
}
