//! Emote and badge images: fetched once, decoded off the UI thread (GIF and WebP animations
//! included), and kept as GPU textures. Animated ones only cost a redraw while on screen.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use image::{AnimationDecoder, ImageFormat};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

const MAX_FRAMES: usize = 400;

/// Chat GIFs are much bigger than emotes, so they are kept within limits of their own: the
/// download is capped, frames are scaled down to what chat shows (twice over, for sharp screens),
/// frames past a pixel budget are skipped with their time folded into the ones kept, and only the
/// GIFs drawn most recently stay in memory.
const GIF_MAX_BYTES: usize = 15 * 1024 * 1024;
const GIF_MAX_SIDE: u32 = 320;
/// About 48 MB of frames for one GIF.
const GIF_PIXEL_BUDGET: u64 = 12_000_000;
const GIF_KEEP: usize = 24;
/// A GIF drawn within this long is never dropped to make room.
const GIF_GRACE: std::time::Duration = std::time::Duration::from_secs(20);
const GIF_PREFIX: &str = "gif:";

pub struct Anim {
    frames: Vec<(TextureHandle, u32)>,
    total_ms: u64,
    /// Size in image pixels.
    pub size: egui::Vec2,
}

impl Anim {
    /// More than one frame.
    pub fn animated(&self) -> bool {
        self.frames.len() > 1 && self.total_ms > 0
    }

    /// The frame to show now, and how long until the next one (None for still images).
    pub fn frame(&self, now_ms: u64) -> (&TextureHandle, Option<u64>) {
        if self.frames.len() == 1 || self.total_ms == 0 {
            return (&self.frames[0].0, None);
        }
        let mut t = now_ms % self.total_ms;
        for (tex, ms) in &self.frames {
            let ms = *ms as u64;
            if t < ms {
                return (tex, Some(ms - t));
            }
            t -= ms;
        }
        (&self.frames[0].0, Some(1))
    }
}

enum Slot {
    Loading,
    Failed,
    /// A download that failed `tries` times, last at `at`: asked for again after a wait, so a
    /// moment offline or a slow server doesn't leave a badge or emote blank for good.
    Retry {
        at: std::time::Instant,
        tries: u8,
    },
    Ready(Arc<Anim>),
}

/// How long to wait before fetching an image again after each failed try. After the last, it
/// stays blank.
const RETRY_AFTER: [std::time::Duration; 3] = [std::time::Duration::from_secs(3), std::time::Duration::from_secs(20), std::time::Duration::from_secs(120)];

/// What an image download came to.
enum Got {
    Bytes(Vec<u8>),
    /// Worth asking again: a network error, a timeout, a busy or failing server.
    Again,
    /// The server says it isn't there; asking again won't change that.
    Gone,
}

#[derive(Clone)]
pub struct Images {
    ctx: egui::Context,
    http: reqwest::Client,
    rt: tokio::runtime::Handle,
    map: Arc<Mutex<HashMap<String, Slot>>>,
    /// When each chat GIF was last asked for, by its key.
    gif_used: Arc<Mutex<HashMap<String, std::time::Instant>>>,
    pub links: crate::links::Links,
}

impl Images {
    pub fn new(ctx: egui::Context, rt: tokio::runtime::Handle) -> Self {
        let http = crate::twitch::http_client().unwrap_or_default();
        let links = crate::links::Links::new(ctx.clone(), rt.clone());
        Self { ctx, http, rt, map: Arc::new(Mutex::new(HashMap::new())), gif_used: Arc::new(Mutex::new(HashMap::new())), links }
    }

    /// Whether something a layout was waiting on has arrived: an image, a link preview (keys
    /// "link:URL"), or a chat GIF, loaded or failed (keys "gif:URL").
    pub fn ready(&self, key: &str) -> bool {
        if let Some(url) = key.strip_prefix("link:") {
            return !matches!(self.links.peek(url), Some(crate::links::State::Loading));
        }
        if key.starts_with(GIF_PREFIX) {
            let map = self.map.lock().unwrap_or_else(|e| e.into_inner());
            return matches!(map.get(key), Some(Slot::Ready(_) | Slot::Failed));
        }
        self.get(key).is_some()
    }

    /// The layout key for a chat GIF.
    pub fn gif_key(url: &str) -> String {
        format!("{GIF_PREFIX}{url}")
    }

    /// Whether a chat GIF could not be fetched or read.
    pub fn gif_failed(&self, url: &str) -> bool {
        matches!(self.map.lock().unwrap_or_else(|e| e.into_inner()).get(&Self::gif_key(url)), Some(Slot::Failed))
    }

    /// A chat GIF if it is ready; starts fetching it the first time it is asked for. Kept within
    /// the GIF limits above; one dropped to make room is fetched again when it is next drawn.
    pub fn gif(&self, url: &str) -> Option<Arc<Anim>> {
        let key = Self::gif_key(url);
        let now = std::time::Instant::now();
        self.gif_used.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), now);
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        match map.get(&key) {
            Some(Slot::Ready(a)) => return Some(a.clone()),
            Some(_) => return None,
            None => {}
        }
        map.insert(key.clone(), Slot::Loading);
        self.trim_gifs(&mut map, now);
        drop(map);
        let this = self.clone();
        let url = url.to_string();
        self.rt.spawn(async move {
            let bytes = fetch_capped(&this.http, &url, GIF_MAX_BYTES).await;
            let ctx = this.ctx.clone();
            let name = key.clone();
            let anim = match bytes {
                Some(b) => tokio::task::spawn_blocking(move || decode_gif(&ctx, &name, &b)).await.ok().flatten(),
                None => None,
            };
            let mut map = this.map.lock().unwrap_or_else(|e| e.into_inner());
            // Dropped while it loaded: leave it for the next ask.
            if matches!(map.get(&key), Some(Slot::Loading)) {
                map.insert(key, anim.map_or(Slot::Failed, |a| Slot::Ready(Arc::new(a))));
            }
            drop(map);
            this.ctx.request_repaint();
        });
        None
    }

    /// Drops the GIFs drawn longest ago while more than GIF_KEEP are held, sparing any drawn in
    /// the last few seconds. Their textures go with the last reference to them.
    fn trim_gifs(&self, map: &mut HashMap<String, Slot>, now: std::time::Instant) {
        let mut used = self.gif_used.lock().unwrap_or_else(|e| e.into_inner());
        let held: Vec<String> = map.keys().filter(|k| k.starts_with(GIF_PREFIX)).cloned().collect();
        if held.len() <= GIF_KEEP {
            return;
        }
        let mut old: Vec<(std::time::Instant, String)> =
            held.into_iter().map(|k| (used.get(&k).copied().unwrap_or(now), k)).filter(|(t, _)| now.duration_since(*t) > GIF_GRACE).collect();
        old.sort();
        let extra = map.keys().filter(|k| k.starts_with(GIF_PREFIX)).count().saturating_sub(GIF_KEEP);
        for (_, k) in old.into_iter().take(extra) {
            map.remove(&k);
            used.remove(&k);
        }
    }

    /// The image if it is ready; starts fetching it the first time it is asked for, and again a
    /// while after a download failed.
    pub fn get(&self, url: &str) -> Option<Arc<Anim>> {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let tries = match map.get(url) {
            Some(Slot::Ready(a)) => return Some(a.clone()),
            Some(Slot::Retry { at, tries }) if at.elapsed() >= RETRY_AFTER[(*tries as usize - 1).min(RETRY_AFTER.len() - 1)] => *tries,
            Some(_) => return None,
            None => 0,
        };
        map.insert(url.to_string(), Slot::Loading);
        drop(map);
        let this = self.clone();
        let url = url.to_string();
        // Kick's badges are built in: drawn from their SVG, no download.
        if let Some(svg) = crate::kick_badges::svg(&url) {
            self.rt.spawn_blocking(move || {
                let slot = match draw_svg(&this.ctx, &url, svg, BUILT_IN_PX) {
                    Some(a) => Slot::Ready(Arc::new(a)),
                    None => Slot::Failed,
                };
                this.map.lock().unwrap_or_else(|e| e.into_inner()).insert(url, slot);
                this.ctx.request_repaint();
            });
            return None;
        }
        self.rt.spawn(async move {
            let got = match this.http.get(&url).send().await {
                Ok(r) if r.status().is_success() => r.bytes().await.map_or(Got::Again, |b| Got::Bytes(b.to_vec())),
                Ok(r) if r.status().is_client_error() && r.status().as_u16() != 429 && r.status().as_u16() != 408 => Got::Gone,
                _ => Got::Again,
            };
            let slot = match got {
                Got::Bytes(b) => {
                    let ctx = this.ctx.clone();
                    let name = url.clone();
                    match tokio::task::spawn_blocking(move || decode(&ctx, &name, &b)).await.ok().flatten() {
                        Some(a) => Slot::Ready(Arc::new(a)),
                        None => Slot::Failed,
                    }
                }
                Got::Gone => Slot::Failed,
                Got::Again if (tries as usize) < RETRY_AFTER.len() => {
                    let wait = RETRY_AFTER[tries as usize];
                    log::debug!("image {url}: trying again in {wait:?}");
                    // Drawn again then, which asks for it again.
                    this.ctx.request_repaint_after(wait);
                    Slot::Retry { at: std::time::Instant::now(), tries: tries + 1 }
                }
                Got::Again => Slot::Failed,
            };
            this.map.lock().unwrap_or_else(|e| e.into_inner()).insert(url, slot);
            this.ctx.request_repaint();
        });
        None
    }
}

/// The body of a successful response, or None past `cap` bytes.
async fn fetch_capped(http: &reqwest::Client, url: &str, cap: usize) -> Option<Vec<u8>> {
    let mut r = http.get(url).send().await.ok().filter(|r| r.status().is_success())?;
    if r.content_length().is_some_and(|n| n as usize > cap) {
        return None;
    }
    let mut out = Vec::new();
    while let Some(chunk) = r.chunk().await.ok()? {
        if out.len() + chunk.len() > cap {
            return None;
        }
        out.extend_from_slice(&chunk);
    }
    Some(out)
}

/// The size a frame is scaled to so its longer side is at most `max`.
fn fit(w: u32, h: u32, max: u32) -> (u32, u32) {
    if w <= max && h <= max || w == 0 || h == 0 {
        return (w.max(1), h.max(1));
    }
    let k = max as f64 / w.max(h) as f64;
    (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
}

/// A chat GIF (or animated WebP, or a still), scaled down and kept within the pixel budget. When
/// there are more frames than fit, every n-th is kept and holds for the frames skipped, so the
/// GIF still runs at its own speed.
fn decode_gif(ctx: &egui::Context, name: &str, bytes: &[u8]) -> Option<Anim> {
    let format = image::guess_format(bytes).ok()?;
    let frames: Box<dyn Iterator<Item = (image::RgbaImage, u32)>> = match format {
        ImageFormat::Gif => {
            let d = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?;
            Box::new(d.into_frames().filter_map(Result::ok).map(|f| {
                let ms = delay_ms(f.delay());
                (f.into_buffer(), ms)
            }))
        }
        ImageFormat::WebP => {
            let d = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
            if d.has_animation() {
                Box::new(d.into_frames().filter_map(Result::ok).map(|f| {
                    let ms = delay_ms(f.delay());
                    (f.into_buffer(), ms)
                }))
            } else {
                Box::new(std::iter::once((image::DynamicImage::from_decoder(d).ok()?.to_rgba8(), 0)))
            }
        }
        _ => Box::new(std::iter::once((image::load_from_memory(bytes).ok()?.to_rgba8(), 0))),
    };
    let mut kept: Vec<(image::RgbaImage, u32)> = Vec::new();
    let mut step = 1usize;
    let mut pixels = 0u64;
    for (i, (img, ms)) in frames.enumerate().take(MAX_FRAMES * 4) {
        if i % step != 0 {
            if let Some(last) = kept.last_mut() {
                last.1 = last.1.saturating_add(ms);
            }
            continue;
        }
        let (w, h) = fit(img.width(), img.height(), GIF_MAX_SIDE);
        let img = if (w, h) == img.dimensions() { img } else { image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle) };
        pixels += w as u64 * h as u64;
        kept.push((img, ms));
        // Over budget: keep every other frame from here on, folding the dropped ones' time in.
        while (pixels > GIF_PIXEL_BUDGET || kept.len() >= MAX_FRAMES) && kept.len() > 1 {
            let mut thinned: Vec<(image::RgbaImage, u32)> = Vec::with_capacity(kept.len() / 2 + 1);
            for (j, f) in kept.drain(..).enumerate() {
                if j % 2 == 0 {
                    thinned.push(f);
                } else if let Some(last) = thinned.last_mut() {
                    last.1 = last.1.saturating_add(f.1);
                }
            }
            kept = thinned;
            pixels = kept.iter().map(|(f, _)| f.width() as u64 * f.height() as u64).sum();
            step *= 2;
        }
    }
    let first = kept.first()?;
    let size = egui::vec2(first.0.width() as f32, first.0.height() as f32);
    let total_ms = kept.iter().map(|f| f.1 as u64).sum();
    let frames =
        kept.iter().enumerate().map(|(i, (img, ms))| (ctx.load_texture(format!("{name}#{i}"), to_color_image(img), TextureOptions::LINEAR), *ms)).collect();
    Some(Anim { frames, total_ms, size })
}

fn to_color_image(img: &image::RgbaImage) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
}

fn delay_ms(d: image::Delay) -> u32 {
    let (n, den) = d.numer_denom_ms();
    let ms = n.checked_div(den).unwrap_or(100);
    // Browsers treat very short GIF delays as 100 ms; match them so emotes look the same.
    if ms <= 10 {
        100
    } else {
        ms
    }
}

/// Built-in pictures are drawn this many pixels square: sharp at badge size on any screen, and in
/// the card's hover picture.
const BUILT_IN_PX: u32 = 112;

/// A built-in SVG drawn `px` pixels square, as a still image.
fn draw_svg(ctx: &egui::Context, name: &str, svg: &str, px: u32) -> Option<Anim> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pix = resvg::tiny_skia::Pixmap::new(px, px)?;
    let size = tree.size();
    let t = resvg::tiny_skia::Transform::from_scale(px as f32 / size.width(), px as f32 / size.height());
    resvg::render(&tree, t, &mut pix.as_mut());
    let img = ColorImage::from_rgba_premultiplied([px as usize, px as usize], pix.data());
    let tex = ctx.load_texture(format!("{name}#0"), img, TextureOptions::LINEAR);
    Some(Anim { frames: vec![(tex, 0)], total_ms: 0, size: egui::vec2(px as f32, px as f32) })
}

fn decode(ctx: &egui::Context, name: &str, bytes: &[u8]) -> Option<Anim> {
    let format = image::guess_format(bytes).ok()?;
    let frames: Vec<(image::RgbaImage, u32)> = match format {
        ImageFormat::Gif => {
            let d = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?;
            d.into_frames()
                .take(MAX_FRAMES)
                .filter_map(Result::ok)
                .map(|f| {
                    let ms = delay_ms(f.delay());
                    (f.into_buffer(), ms)
                })
                .collect()
        }
        ImageFormat::WebP => {
            let d = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
            if d.has_animation() {
                d.into_frames()
                    .take(MAX_FRAMES)
                    .filter_map(Result::ok)
                    .map(|f| {
                        let ms = delay_ms(f.delay());
                        (f.into_buffer(), ms)
                    })
                    .collect()
            } else {
                vec![(image::DynamicImage::from_decoder(d).ok()?.to_rgba8(), 0)]
            }
        }
        _ => vec![(image::load_from_memory(bytes).ok()?.to_rgba8(), 0)],
    };
    let first = frames.first()?;
    let size = egui::vec2(first.0.width() as f32, first.0.height() as f32);
    let total_ms = frames.iter().map(|f| f.1 as u64).sum();
    let frames =
        frames.iter().enumerate().map(|(i, (img, ms))| (ctx.load_texture(format!("{name}#{i}"), to_color_image(img), TextureOptions::LINEAR), *ms)).collect();
    Some(Anim { frames, total_ms, size })
}
