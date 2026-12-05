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
    ("bell", r#"<path d="M6 16v-5a6 6 0 0 1 12 0v5l2 2H4z"/><path d="M10 21h4"/>"#),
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

/// The Snout mark: a muzzle with two horns and the eyes cut out, so it takes any single colour.
/// It sits on the baseline and its horns rise to about 797 units.
const MARK_PATH: &str = "M308.9 -511.02H625.27C660.8 -642.88 741.71 -756.05 882.72 -790C903.2 -796.83 925.33 -785.77 932.15 -765.29C938.98 -744.82 927.92 -722.69 907.44 -715.86C814.11 -670.78 778.12 -580.45 768.63 -484.1C854.59 -441.54 913.69 -352.92 913.69 -250.5C913.69 -106.62 797.05 10.02 653.17 10.02H281C137.12 10.02 20.48 -106.62 20.48 -250.5C20.48 -352.92 79.58 -441.54 165.54 -484.1C156.05 -580.45 120.06 -670.78 26.73 -715.86C6.25 -722.69 -4.81 -744.82 2.02 -765.29C8.84 -785.77 30.97 -796.83 51.45 -790C192.46 -756.05 273.37 -642.88 308.9 -511.02ZM597.45 -274.65C578.39 -216.01 596.23 -157.65 637.28 -144.31C678.33 -130.97 727.06 -167.7 746.11 -226.35C765.17 -284.99 747.33 -343.35 706.28 -356.69C665.23 -370.03 616.5 -333.3 597.45 -274.65ZM188.06 -226.35C207.12 -167.7 255.84 -130.97 296.89 -144.31C337.95 -157.65 355.78 -216.01 336.72 -274.65C317.67 -333.3 268.94 -370.03 227.89 -356.69C186.84 -343.35 169.01 -284.99 188.06 -226.35Z";
/// The moomu wordmark in its small spacing (for 24px type and under), lower case, set as outlines.
const WORD_PATH: &str = "M3137.65 0V-489H3245.65L3262.92 -433.16Q3272.43 -441.33 3282.65 -449Q3314.65 -473 3352.65 -487Q3390.65 -501 3431.65 -501Q3480.65 -501 3510.15 -484.5Q3539.65 -468 3555.15 -439Q3557.27 -435.03 3559.21 -430.92Q3570.04 -440.29 3581.65 -449Q3613.65 -473 3651.15 -487Q3688.65 -501 3729.65 -501Q3778.65 -501 3808.65 -484.5Q3838.65 -468 3853.65 -439Q3868.65 -410 3874.65 -373.5Q3880.65 -337 3880.65 -298V0H3733.65V-290Q3733.65 -332 3719.15 -345.5Q3704.65 -359 3682.65 -359Q3650.65 -359 3620.65 -340.5Q3599.62 -327.53 3581.53 -309.4Q3581.65 -303.73 3581.65 -298V0H3435.65V-290Q3435.65 -332 3420.65 -345.5Q3405.65 -359 3383.65 -359Q3352.65 -359 3322.65 -340.5Q3301.69 -327.57 3283.65 -309.52V0ZM1174.65 0V-489H1282.65L1299.92 -433.16Q1309.43 -441.33 1319.65 -449Q1351.65 -473 1389.65 -487Q1427.65 -501 1468.65 -501Q1517.65 -501 1547.15 -484.5Q1576.65 -468 1592.15 -439Q1594.27 -435.03 1596.21 -430.92Q1607.04 -440.29 1618.65 -449Q1650.65 -473 1688.15 -487Q1725.65 -501 1766.65 -501Q1815.65 -501 1845.65 -484.5Q1875.65 -468 1890.65 -439Q1905.65 -410 1911.65 -373.5Q1917.65 -337 1917.65 -298V0H1770.65V-290Q1770.65 -332 1756.15 -345.5Q1741.65 -359 1719.65 -359Q1687.65 -359 1657.65 -340.5Q1636.62 -327.53 1618.53 -309.4Q1618.65 -303.72 1618.65 -298V0H1472.65V-290Q1472.65 -332 1457.65 -345.5Q1442.65 -359 1420.65 -359Q1389.65 -359 1359.65 -340.5Q1338.69 -327.57 1320.65 -309.52V0ZM2243.65 12Q2167.65 12 2109.65 -20.5Q2051.65 -53 2019.65 -111Q1987.65 -169 1987.65 -244Q1987.65 -320 2019.65 -378Q2051.65 -436 2109.65 -468.5Q2167.65 -501 2243.65 -501Q2320.65 -501 2378.65 -468.5Q2436.65 -436 2469.15 -378Q2501.65 -320 2501.65 -244Q2501.65 -169 2469.15 -111Q2436.65 -53 2378.65 -20.5Q2320.65 12 2243.65 12ZM2802.65 12Q2726.65 12 2668.65 -20.5Q2610.65 -53 2578.65 -111Q2546.65 -169 2546.65 -244Q2546.65 -320 2578.65 -378Q2610.65 -436 2668.65 -468.5Q2726.65 -501 2802.65 -501Q2879.65 -501 2937.65 -468.5Q2995.65 -436 3028.15 -378Q3060.65 -320 3060.65 -244Q3060.65 -169 3028.15 -111Q2995.65 -53 2937.65 -20.5Q2879.65 12 2802.65 12ZM4148.65 12Q4094.65 12 4061.15 -4Q4027.65 -20 4009.15 -48.5Q3990.65 -77 3984.15 -113.5Q3977.65 -150 3977.65 -191V-489H4123.65V-199Q4123.65 -158 4140.65 -144.5Q4157.65 -131 4182.65 -131Q4204.65 -131 4225.65 -138.5Q4246.65 -146 4266.65 -160.5Q4277.21 -168.15 4286.65 -177.62V-489H4433.65V0H4324.65L4307.46 -55.59Q4298.65 -47.89 4289.15 -40.5Q4257.65 -16 4222.65 -2Q4187.65 12 4148.65 12ZM2243.65 -130Q2292.65 -130 2323.15 -161.5Q2353.65 -193 2353.65 -244Q2353.65 -296 2323.15 -328Q2292.65 -360 2243.65 -360Q2196.65 -360 2166.15 -328.5Q2135.65 -297 2135.65 -245Q2135.65 -193 2166.15 -161.5Q2196.65 -130 2243.65 -130ZM2802.65 -130Q2851.65 -130 2882.15 -161.5Q2912.65 -193 2912.65 -244Q2912.65 -296 2882.15 -328Q2851.65 -360 2802.65 -360Q2755.65 -360 2725.15 -328.5Q2694.65 -297 2694.65 -245Q2694.65 -193 2725.15 -161.5Q2755.65 -130 2802.65 -130Z";

/// The mark and the wordmark in their small spacing, as one lockup: units of 1000 per em, the
/// baseline at 0, the horn tips at about -797 and the round letters' overshoot at 12. A little
/// room on every side keeps the curves from being clipped.
const LOGO_LEFT: f32 = -8.0;
pub const LOGO_W: f32 = 4448.0;
pub const LOGO_TOP: f32 = 800.0;
pub const LOGO_H: f32 = 814.0;

fn logo_svg() -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{LOGO_LEFT} -{LOGO_TOP} {LOGO_W} {LOGO_H}"><g fill="#fff"><path d="{MARK_PATH}"/><path d="{WORD_PATH}"/></g></svg>"##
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
    if name == "snout" {
        return Some(format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-8 -867 948 948"><path fill="#fff" d="{MARK_PATH}"/></svg>"##));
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

/// The Moomu logo (Snout mark and wordmark) for `size` point type, in `color`, starting at `left` with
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
        for (name, _) in ICONS.iter().chain(WINDOW.iter()).chain([("logo", ""), ("snout", "")].iter()) {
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
