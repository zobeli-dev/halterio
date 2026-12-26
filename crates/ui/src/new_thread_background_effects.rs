//! Effects remain cached source-space images; a separate alpha mask follows layout.
use crate::new_thread_background_motion::{Motion, Player};
use crate::settings::{NewThreadBackgroundAdjustment, NewThreadBackgroundEffect};
use crate::theme::Theme;
use gpui::{EntityId, Pixels, px};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What a wallpaper paints this frame. `identity` names the artwork (its
/// source and effect); an animated one changes `image` every frame while its
/// identity stays put, so playback never triggers a crossfade.
#[derive(Clone)]
pub(crate) struct Artwork {
    pub image: Arc<gpui::RenderImage>,
    identity: gpui::ImageId,
}

impl From<Arc<gpui::RenderImage>> for Artwork {
    fn from(image: Arc<gpui::RenderImage>) -> Self {
        Self {
            identity: image.id,
            image,
        }
    }
}

/// Hold the displayed artwork during loading, then crossfade to the ready image.
/// Finish each blend before adopting another image to keep rapid changes smooth.
#[derive(Default)]
pub(crate) struct Readiness {
    current: Option<Arc<gpui::RenderImage>>,
    current_identity: Option<gpui::ImageId>,
    previous: Option<Arc<gpui::RenderImage>>,
    current_adjustment: NewThreadBackgroundAdjustment,
    previous_adjustment: NewThreadBackgroundAdjustment,
    current_path: Option<PathBuf>,
    previous_path: Option<PathBuf>,
    started: Option<Instant>,
}

pub(crate) struct ArtworkFrame {
    pub current: Option<Arc<gpui::RenderImage>>,
    pub previous: Option<Arc<gpui::RenderImage>>,
    pub current_adjustment: NewThreadBackgroundAdjustment,
    pub previous_adjustment: NewThreadBackgroundAdjustment,
    pub mix: f32,
    pub active: bool,
}

fn crossfade_mix(start: Instant, now: Instant) -> f32 {
    let spec = crate::motion::WALLPAPER_CROSSFADE;
    let duration = spec.total().mul_f32(crate::motion::speed_scale());
    spec.progress(now.saturating_duration_since(start).as_secs_f32() / duration.as_secs_f32())
}

impl Readiness {
    pub fn frame(
        &mut self,
        image: Option<Artwork>,
        path: Option<&Path>,
        adjustment: NewThreadBackgroundAdjustment,
        enabled: bool,
        reduced: bool,
        now: Instant,
    ) -> ArtworkFrame {
        let progress = self.started.map_or(1.0, |start| crossfade_mix(start, now));
        if reduced || progress >= 1.0 {
            self.previous = None;
            self.previous_path = None;
            self.started = None;
        }
        // Effects may still be loading, but a crop belongs to the source path,
        // not its effect raster. Replacement images keep their own framing.
        if path.is_some() && path == self.current_path.as_deref() {
            self.current_adjustment = adjustment.normalized();
        }
        if path.is_some() && path == self.previous_path.as_deref() {
            self.previous_adjustment = adjustment.normalized();
        }
        // The next frame of the artwork already showing replaces it in place,
        // mid-blend too: playback is not a change of artwork.
        if enabled
            && let Some(artwork) = &image
            && self.current_identity == Some(artwork.identity)
        {
            self.current = Some(artwork.image.clone());
        }
        // None while enabled means "still loading", not "remove artwork".
        if self.started.is_none() && (!enabled || image.is_some()) {
            let target = if enabled { image } else { None };
            if self.current_identity != target.as_ref().map(|artwork| artwork.identity) {
                self.previous = self.current.take();
                self.previous_adjustment = self.current_adjustment;
                self.previous_path = self.current_path.take();
                self.current_identity = target.as_ref().map(|artwork| artwork.identity);
                self.current = target.map(|artwork| artwork.image);
                self.current_adjustment = adjustment.normalized();
                self.current_path = path.map(Path::to_path_buf);
                if reduced {
                    self.previous = None;
                    self.previous_path = None;
                } else {
                    self.started = Some(now);
                }
            }
        }
        ArtworkFrame {
            current: self.current.clone(),
            previous: self.previous.clone(),
            current_adjustment: self.current_adjustment,
            previous_adjustment: self.previous_adjustment,
            mix: self.started.map_or(1.0, |start| crossfade_mix(start, now)),
            active: self.started.is_some(),
        }
    }
}
type EffectEntry = (
    (NewThreadBackgroundEffect, bool),
    Option<Arc<gpui::RenderImage>>,
);
type EffectKey = (NewThreadBackgroundEffect, bool);

fn effect_key(effect: NewThreadBackgroundEffect, light: bool) -> EffectKey {
    (
        effect,
        light
            && !matches!(
                effect,
                NewThreadBackgroundEffect::Dither | NewThreadBackgroundEffect::None
            ),
    )
}

#[derive(Debug)]
struct BackgroundLuminance {
    width: u32,
    height: u32,
    pixels: Box<[u8]>,
    colors: Box<[[u8; 4]]>,
    effects: Mutex<Vec<EffectEntry>>,
    /// Set for animated artwork; the fields above hold its first frame, the
    /// still shown under reduced motion and while playback starts.
    motion: Option<Motion>,
    /// At most one playing effect at a time bounds memory to one timeline.
    player: Mutex<Option<(EffectKey, Arc<Mutex<Player>>)>>,
}
impl BackgroundLuminance {
    fn from_rgba(rgba: &image::RgbaImage, motion: Option<Motion>) -> Self {
        Self {
            width: rgba.width(),
            height: rgba.height(),
            pixels: image::imageops::grayscale(rgba)
                .into_raw()
                .into_boxed_slice(),
            colors: rgba.pixels().map(|pixel| pixel.0).collect(),
            effects: Mutex::new(Vec::new()),
            motion,
            player: Mutex::new(None),
        }
    }

    /// This frame of the artwork: the still, or for animated artwork the
    /// player's current frame. `animate` names the view to redraw when the
    /// next frame is due; `None` holds the frame on screen.
    fn artwork(
        self: &Arc<Self>,
        effect: NewThreadBackgroundEffect,
        light: bool,
        animate: Option<EntityId>,
        cx: &mut gpui::App,
    ) -> Option<Artwork> {
        let still = self.raster_image(effect, light, cx)?;
        let identity = still.id;
        let Some(motion) = &self.motion else {
            return Some(still.into());
        };
        let key = effect_key(effect, light);
        if crate::motion::reduced_motion(cx) {
            // Reduced motion rests on the first frame and stops decoding.
            self.player.lock().unwrap().take();
            return Some(still.into());
        }
        let player = {
            let mut slot = self.player.lock().unwrap();
            match &*slot {
                Some((playing, player)) if *playing == key => player.clone(),
                _ if animate.is_none() => return Some(still.into()),
                _ => {
                    let render = frame_renderer(key);
                    let player = Arc::new(Mutex::new(Player::start(motion.clone(), render)));
                    *slot = Some((key, player.clone()));
                    player
                }
            }
        };
        let mut player = player.lock().unwrap();
        let image = match animate {
            Some(view) => {
                let now = Instant::now();
                let (image, due) = player
                    .poll(now)
                    .unwrap_or_else(|| (still.clone(), now + Duration::from_millis(16)));
                crate::new_thread_background_motion::schedule(view, due, cx);
                image
            }
            None => player.current().unwrap_or(still),
        };
        Some(Artwork { image, identity })
    }

    fn raster_image(
        self: &Arc<Self>,
        effect: NewThreadBackgroundEffect,
        light: bool,
        cx: &mut gpui::App,
    ) -> Option<Arc<gpui::RenderImage>> {
        let mut effects = self.effects.lock().unwrap();
        let key = effect_key(effect, light);
        if let Some((_, image)) = effects.iter().find(|(cached, _)| *cached == key) {
            return image.clone();
        }
        // None marks the single pending job for this source/effect, not a viewport.
        effects.push((key, None));
        drop(effects);
        let source = self.clone();
        cx.spawn(async move |cx| {
            let worker = source.clone();
            let image = cx
                .background_executor()
                .spawn(async move { worker.render_image(effect, light) })
                .await;
            cx.update(|cx| {
                if let Some((_, ready)) = source
                    .effects
                    .lock()
                    .unwrap()
                    .iter_mut()
                    .find(|(cached, _)| *cached == key)
                {
                    *ready = Some(image);
                }
                cx.refresh_windows();
            });
        })
        .detach();
        None
    }
    fn render_image(
        &self,
        effect: NewThreadBackgroundEffect,
        light: bool,
    ) -> Arc<gpui::RenderImage> {
        let pixels = match effect {
            NewThreadBackgroundEffect::None => {
                image::RgbaImage::from_fn(self.width, self.height, |x, y| {
                    let [r, g, b, a] = self.colors[(y * self.width + x) as usize];
                    image::Rgba([b, g, r, a])
                })
            }
            NewThreadBackgroundEffect::Dither => self.dither_pixels(self.width, self.height),
            NewThreadBackgroundEffect::Halftone => {
                self.halftone_pixels(self.width, self.height, light)
            }
            NewThreadBackgroundEffect::Ascii => self.ascii_pixels(light),
            _ => self.scanline_pixels(light),
        };
        Arc::new(gpui::RenderImage::new([image::Frame::new(pixels)]))
    }
    fn scanline_pixels(&self, light: bool) -> image::RgbaImage {
        image::RgbaImage::from_fn(self.width, self.height, |x, y| {
            let [r, g, b, a] = self.colors[(y * self.width + x) as usize];
            let gain = if y % 3 == 0 { 0.52 } else { 1.0 };
            let channel = |value: u8| {
                if light {
                    (value as f32 + (255.0 - value as f32) * (1.0 - gain)) as u8
                } else {
                    (value as f32 * gain) as u8
                }
            };
            image::Rgba([channel(b), channel(g), channel(r), a])
        })
    }
    fn ascii_pixels(&self, light: bool) -> image::RgbaImage {
        // Five-column bitmap glyphs, one column/row of spacing. These are
        // artwork pixels rather than thousands of shaped UI text runs.
        const GLYPHS: [[u8; 7]; 10] = [
            [0, 0, 0, 0, 0, 0, 0],
            [0, 0, 0, 0, 0, 4, 0],
            [0, 4, 0, 0, 4, 0, 0],
            [0, 0, 0, 14, 0, 0, 0],
            [0, 0, 14, 0, 14, 0, 0],
            [0, 4, 4, 31, 4, 4, 0],
            [0, 21, 14, 31, 14, 21, 0],
            [10, 10, 31, 10, 31, 10, 10],
            [17, 2, 4, 4, 8, 16, 17],
            [14, 17, 23, 21, 23, 16, 14],
        ];
        image::RgbaImage::from_fn(self.width, self.height, |x, y| {
            let sx = (x / 6 * 6 + 3).min(self.width - 1);
            let sy = (y / 8 * 8 + 4).min(self.height - 1);
            let sample = (sy * self.width + sx) as usize;
            let ink_density = if light {
                255 - self.pixels[sample]
            } else {
                self.pixels[sample]
            };
            let index = ((ink_density as f32 / 255.0).sqrt() * 9.0) as usize;
            let ink =
                x % 6 < 5 && y % 8 < 7 && GLYPHS[index][y as usize % 8] & (1 << (4 - x % 6)) != 0;
            let [r, g, b, a] = self.colors[(y * self.width + x) as usize];
            let [cr, cg, cb, _] = self.colors[sample];
            let mix = |base: u8, glyph: u8| {
                let paper = if light { 255.0 } else { 0.0 };
                // Keep a colored image beneath the glyph texture in both themes.
                (base as f32 * 0.60
                    + if ink {
                        glyph as f32 * 0.40
                    } else {
                        paper * 0.40
                    }) as u8
            };
            image::Rgba([mix(b, cb), mix(g, cg), mix(r, cr), a])
        })
    }
    fn halftone_pixels(&self, width: u32, height: u32, light: bool) -> image::RgbaImage {
        let bounds = gpui::size(px(width as f32), px(height as f32));
        let paper = if light { 255 } else { 0 };
        let mut pixels =
            image::RgbaImage::from_pixel(width, height, image::Rgba([paper, paper, paper, 255]));
        for y in (0..height).step_by(4) {
            for x in (0..width).step_by(4) {
                let luma = self.sample_cover(bounds, x as f32, y as f32);
                let luma = if light { 255 - luma } else { luma };
                let radius = 2.0 * (0.3 + 0.7 * (luma as f32 / 255.0).sqrt());
                let [r, g, b, a] =
                    self.colors[self.cover_index(bounds, x as f32 + 2.0, y as f32 + 2.0)];
                for dy in 0..4.min(height - y) {
                    for dx in 0..4.min(width - x) {
                        let distance =
                            ((dx as f32 - 1.5).powi(2) + (dy as f32 - 1.5).powi(2)).sqrt();
                        let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0) * a as f32 / 255.0;
                        let [sr, sg, sb, sa] = self.colors[((y + dy) * width + x + dx) as usize];
                        let blend = |source: u8, dot: u8| {
                            (source as f32 * 0.60
                                + (dot as f32 * coverage + paper as f32 * (1.0 - coverage)) * 0.40)
                                as u8
                        };
                        pixels.put_pixel(
                            x + dx,
                            y + dy,
                            image::Rgba([blend(sb, b), blend(sg, g), blend(sr, r), sa]),
                        );
                    }
                }
            }
        }
        pixels
    }

    fn dither_pixels(&self, width: u32, height: u32) -> image::RgbaImage {
        const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        let bounds = gpui::size(px(width as f32), px(height as f32));
        let mut pixels = image::RgbaImage::new(width, height);
        for y in (0..height).step_by(2) {
            for x in (0..width).step_by(2) {
                // Sample/quantize once per dot, not four times per 2x2 cell.
                let index = self.cover_index(bounds, (x + 1) as f32, (y + 1) as f32);
                let [r, g, b, a] = dither_color(
                    self.colors[index],
                    BAYER[y as usize / 2 % 4][x as usize / 2 % 4],
                );
                for dy in 0..2.min(height - y) {
                    for dx in 0..2.min(width - x) {
                        // RenderImage consumes BGRA.
                        pixels.put_pixel(x + dx, y + dy, image::Rgba([b, g, r, a]));
                    }
                }
            }
        }
        pixels
    }

    fn sample_cover(&self, bounds: gpui::Size<Pixels>, x: f32, y: f32) -> u8 {
        self.pixels[self.cover_index(bounds, x, y)]
    }

    fn cover_index(&self, bounds: gpui::Size<Pixels>, x: f32, y: f32) -> usize {
        let width = f32::from(bounds.width).max(1.0);
        let height = f32::from(bounds.height).max(1.0);
        let source_width = self.width as f32;
        let source_height = self.height as f32;
        let scale = (width / source_width).max(height / source_height);
        let visible_width = width / scale;
        let visible_height = height / scale;
        let source_x = ((source_width - visible_width) * 0.5 + x / scale)
            .clamp(0.0, source_width - 1.0) as u32;
        let source_y = ((source_height - visible_height) * 0.5 + y / scale)
            .clamp(0.0, source_height - 1.0) as u32;
        (source_y * self.width + source_x) as usize
    }
}

/// Turns a decoded frame into what the hero paints, with the same effect the
/// still gets.
fn frame_renderer((effect, light): EffectKey) -> crate::new_thread_background_motion::Render {
    Arc::new(move |frame| match effect {
        // The plain wallpaper only needs GPUI's channel order.
        NewThreadBackgroundEffect::None => Arc::new(gpui::RenderImage::new([image::Frame::new(
            frame.into_bgra(),
        )])),
        _ => BackgroundLuminance::from_rgba(&frame.into_rgba(), None).render_image(effect, light),
    })
}

type Source = Arc<Mutex<Option<Arc<BackgroundLuminance>>>>;
type Cache = Vec<(PathBuf, Source)>;
static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

fn decode_source(path: &Path, bytes: &[u8]) -> Option<Arc<BackgroundLuminance>> {
    let still = crate::new_thread_background_image::decode_still(path, bytes).ok()?;
    let motion = crate::new_thread_background_image::motion(path, bytes);
    Some(source_from_image(&still, motion))
}

fn source_from_image(
    image: &image::DynamicImage,
    motion: Option<Motion>,
) -> Arc<BackgroundLuminance> {
    let proxy = image.thumbnail(2048, 2048);
    let gray = proxy.to_luma8();
    Arc::new(BackgroundLuminance {
        width: gray.width(),
        height: gray.height(),
        pixels: gray.into_raw().into_boxed_slice(),
        colors: proxy.to_rgba8().pixels().map(|pixel| pixel.0).collect(),
        effects: Mutex::new(Vec::new()),
        motion,
        player: Mutex::new(None),
    })
}

/// Fully decoded source and selected effect, built on the background executor.
pub(crate) struct PreloadedArtwork(Arc<BackgroundLuminance>);

impl PreloadedArtwork {
    /// Takes the image the caller already decoded to validate the candidate,
    /// so a full-resolution wallpaper is decoded once per preload.
    pub fn load(
        image: &image::DynamicImage,
        motion: Option<Motion>,
        effect: NewThreadBackgroundEffect,
        light: bool,
    ) -> Self {
        let source = source_from_image(image, motion);
        let (effect, light) = effect_key(effect, light);
        let image = source.render_image(effect, light);
        source
            .effects
            .lock()
            .unwrap()
            .push(((effect, light), Some(image)));
        Self(source)
    }

    pub fn color(&self) -> Option<halterio_theme::Color> {
        let stride = (self.0.colors.len() / 4096).max(1);
        crate::settings::wallpaper_colors::extract(self.0.colors.iter().step_by(stride).copied())
    }

    pub fn install(self, path: &Path) {
        let mut cache = CACHE.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap();
        cache.retain(|(key, _)| key != path);
        cache.push((path.to_path_buf(), Arc::new(Mutex::new(Some(self.0)))));
        if cache.len() > 4 {
            cache.remove(0);
        }
    }
}

fn background_luminance(path: &Path, cx: &mut gpui::App) -> Option<Arc<BackgroundLuminance>> {
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    if let Some(source) = cache
        .lock()
        .ok()?
        .iter()
        .find_map(|(key, source)| (key == path).then(|| source.clone()))
    {
        return source.lock().ok()?.clone();
    }
    let pending = Arc::new(Mutex::new(None));
    {
        let mut cache = cache.lock().ok()?;
        cache.push((path.to_path_buf(), pending.clone()));
        if cache.len() > 4 {
            cache.remove(0);
        }
    }
    let path = path.to_path_buf();
    cx.spawn(async move |cx| {
        let source = cx
            .background_executor()
            .spawn(async move {
                let bytes = crate::new_thread_background_image::read(&path).ok()?;
                decode_source(&path, &bytes)
            })
            .await;
        cx.update(|cx| {
            *pending.lock().unwrap() = source;
            cx.refresh_windows();
        });
    })
    .detach();
    None
}

/// Safe to call on both routes: loading/decoding/effects happen once off-thread,
/// before the hero is requested, and never depend on composer/sidebar geometry.
/// The wallpaper's artwork for this frame. Pass the view painting it as
/// `animate` to keep animated artwork playing (see [`animate_in`]); `None`
/// holds the frame on screen.
pub(super) fn prepare(
    effect: NewThreadBackgroundEffect,
    theme: &Theme,
    path: &Path,
    animate: Option<EntityId>,
    cx: &mut gpui::App,
) -> Option<Artwork> {
    crate::new_thread_background_motion::flush_retired(cx);
    let light = matches!(theme.appearance, crate::theme::Appearance::Light);
    background_luminance(path, cx).and_then(|source| source.artwork(effect, light, animate, cx))
}

/// The first frame of an animated or video wallpaper, for small previews that
/// shouldn't play it. `None` for a still image, or while it loads.
pub(crate) fn motion_still(path: &Path, cx: &mut gpui::App) -> Option<Arc<gpui::RenderImage>> {
    let source = background_luminance(path, cx)?;
    source.motion.as_ref()?;
    source.raster_image(NewThreadBackgroundEffect::None, false, cx)
}

/// Animated wallpapers play only in the focused window; elsewhere they hold
/// their frame, so a window in the background costs no redraws.
pub(crate) fn animate_in(window: &gpui::Window, view: EntityId) -> Option<EntityId> {
    window.is_window_active().then_some(view)
}
fn dither_color([r, g, b, a]: [u8; 4], threshold: u8) -> [u8; 4] {
    let peak = r.max(g).max(b) as f32;
    let bright = peak / 255.0 > (threshold as f32 + 0.5) / 16.0;
    let gain = if bright { 255.0 / peak.max(1.0) } else { 0.08 };
    [
        (r as f32 * gain).round() as u8,
        (g as f32 * gain).round() as u8,
        (b as f32 * gain).round() as u8,
        a,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artwork() -> Arc<gpui::RenderImage> {
        Arc::new(gpui::RenderImage::new([image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]))
    }

    #[test]
    fn wallpaper_crossfade_holds_while_loading_and_handles_rapid_changes() {
        let first = artwork();
        let next = artwork();
        let latest = artwork();
        let mut ready = Readiness::default();
        let now = Instant::now();
        let path = Some(Path::new("background.png"));
        let adjustment = NewThreadBackgroundAdjustment::default();
        ready.frame(
            Some(first.clone().into()),
            path,
            adjustment,
            true,
            true,
            now,
        );
        let loading = ready.frame(None, path, adjustment, true, false, now);
        assert_eq!(loading.current.unwrap().id, first.id);
        assert!(!loading.active);
        let start = ready.frame(
            Some(next.clone().into()),
            path,
            adjustment,
            true,
            false,
            now,
        );
        assert_eq!(start.mix, 0.0);
        assert_eq!(start.previous.unwrap().id, first.id);
        let halfway = now
            + std::time::Duration::from_secs_f32(
                crate::motion::WALLPAPER_CROSSFADE.total().as_secs_f32()
                    * crate::motion::speed_scale()
                    * 0.5,
            );
        let frame = ready.frame(
            Some(latest.clone().into()),
            path,
            adjustment,
            true,
            false,
            halfway,
        );
        assert!((frame.mix - 0.875).abs() < 0.001);
        assert_eq!(frame.current.unwrap().id, next.id);
        let done = now + std::time::Duration::from_secs(1);
        let frame = ready.frame(
            Some(latest.clone().into()),
            path,
            adjustment,
            true,
            false,
            done,
        );
        assert_eq!(frame.previous.unwrap().id, next.id);
        assert_eq!(frame.current.unwrap().id, latest.id);
        assert_eq!(frame.mix, 0.0);
        let frame = ready.frame(Some(latest.into()), path, adjustment, true, true, done);
        assert!(!frame.active);
        assert!(frame.previous.is_none());
        assert_eq!(frame.mix, 1.0);
        let removed = ready.frame(None, None, adjustment, false, true, done);
        assert!(removed.current.is_none() && removed.previous.is_none());
    }

    #[test]
    fn wallpaper_replacement_and_removal_keep_the_departing_crop() {
        let first = artwork();
        let next = artwork();
        let first_path = Some(Path::new("first.png"));
        let next_path = Some(Path::new("next.png"));
        let cropped = NewThreadBackgroundAdjustment {
            focal_x: 0.2,
            focal_y: 0.8,
            zoom: 2.0,
        };
        let centered = NewThreadBackgroundAdjustment::default();
        let mut ready = Readiness::default();
        let now = Instant::now();
        ready.frame(
            Some(first.clone().into()),
            first_path,
            cropped,
            true,
            true,
            now,
        );
        let loading = ready.frame(None, next_path, centered, true, false, now);
        assert_eq!(loading.current.as_ref().unwrap().id, first.id);
        assert_eq!(loading.current_adjustment, cropped);
        let start = ready.frame(Some(next.into()), next_path, centered, true, false, now);
        assert_eq!(start.previous_adjustment, cropped);
        assert_eq!(start.current_adjustment, centered);
        let latest = artwork();
        let latest_path = Some(Path::new("latest.png"));
        let waiting = ready.frame(
            Some(latest.clone().into()),
            latest_path,
            cropped,
            true,
            false,
            now,
        );
        assert_eq!(waiting.previous_adjustment, cropped);
        assert_eq!(waiting.current_adjustment, centered);
        let done = now + std::time::Duration::from_secs(1);
        let adopted = ready.frame(Some(latest.into()), latest_path, cropped, true, false, done);
        assert_eq!(adopted.previous_adjustment, centered);
        assert_eq!(adopted.current_adjustment, cropped);

        let mut ready = Readiness::default();
        ready.frame(Some(first.into()), first_path, cropped, true, true, now);
        let removed = ready.frame(None, None, centered, false, false, now);
        assert!(removed.current.is_none());
        assert!(removed.previous.is_some());
        assert_eq!(removed.previous_adjustment, cropped);
    }

    #[test]
    fn applying_crop_during_effect_loading_updates_the_same_source_without_a_fade() {
        let first = artwork();
        let effect = artwork();
        let path = Some(Path::new("background.png"));
        let centered = NewThreadBackgroundAdjustment::default();
        let cropped = NewThreadBackgroundAdjustment {
            zoom: 2.0,
            ..centered
        };
        let latest = NewThreadBackgroundAdjustment {
            zoom: 3.0,
            ..centered
        };
        let mut ready = Readiness::default();
        let now = Instant::now();
        ready.frame(Some(first.into()), path, centered, true, true, now);
        let loading = ready.frame(None, path, cropped, true, false, now);
        assert_eq!(loading.current_adjustment, cropped);
        assert!(!loading.active);
        let start = ready.frame(Some(effect.clone().into()), path, cropped, true, false, now);
        assert_eq!(start.previous_adjustment, cropped);
        assert_eq!(start.current_adjustment, cropped);
        let applied = ready.frame(Some(effect.clone().into()), path, latest, true, false, now);
        assert_eq!(applied.previous_adjustment, latest);
        assert_eq!(applied.current_adjustment, latest);
        let done = now + std::time::Duration::from_secs(1);
        let applied = ready.frame(Some(effect.into()), path, cropped, true, false, done);
        assert_eq!(applied.current_adjustment, cropped);
        assert!(!applied.active);
    }

    #[gpui::test]
    fn prewarming_decodes_off_thread_and_reuses_artwork_without_hero_geometry(
        cx: &mut gpui::TestAppContext,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("background.png");
        image::RgbaImage::from_pixel(32, 24, image::Rgba([173, 89, 231, 180]))
            .save(&path)
            .unwrap();
        cx.update(|cx| assert!(background_luminance(&path, cx).is_none()));
        cx.run_until_parked();
        let source = cx.update(|cx| background_luminance(&path, cx).unwrap());
        cx.update(|cx| {
            assert!(
                source
                    .raster_image(NewThreadBackgroundEffect::None, false, cx)
                    .is_none()
            )
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let warm = background_luminance(&path, cx).unwrap();
            assert!(Arc::ptr_eq(&source, &warm));
            let image = warm
                .raster_image(NewThreadBackgroundEffect::None, false, cx)
                .unwrap();
            assert_eq!(image.as_bytes(0).unwrap()[..4], [231, 89, 173, 180]);
            for _ in 0..20 {
                assert!(Arc::ptr_eq(
                    &image,
                    &warm
                        .raster_image(NewThreadBackgroundEffect::None, false, cx)
                        .unwrap()
                ));
            }
        });
    }
    fn fixture() -> Arc<BackgroundLuminance> {
        Arc::new(BackgroundLuminance {
            width: 60,
            height: 32,
            pixels: vec![128; 1920].into_boxed_slice(),
            colors: vec![[128, 64, 32, 200]; 1920].into_boxed_slice(),
            effects: Mutex::new(Vec::new()),
            motion: None,
            player: Mutex::new(None),
        })
    }

    #[test]
    fn the_plain_frame_fast_path_matches_the_effect_raster() {
        use crate::new_thread_background_motion::Pixels;
        let rgba = image::RgbaImage::from_fn(5, 3, |x, y| {
            image::Rgba([x as u8 * 40, y as u8 * 70, 9, 200])
        });
        let raster = BackgroundLuminance::from_rgba(&rgba, None)
            .render_image(NewThreadBackgroundEffect::None, false);
        let fast = Pixels::rgba(rgba.clone()).into_bgra();
        assert_eq!(raster.as_bytes(0).unwrap(), fast.as_raw().as_slice());
        let back = Pixels {
            image: fast,
            bgra: true,
        };
        assert_eq!(back.into_rgba(), rgba);
    }

    #[test]
    fn animation_frames_replace_the_artwork_in_place_without_a_crossfade() {
        let first = artwork();
        let path = Some(Path::new("background.gif"));
        let adjustment = NewThreadBackgroundAdjustment::default();
        let mut ready = Readiness::default();
        let now = Instant::now();
        ready.frame(
            Some(first.clone().into()),
            path,
            adjustment,
            true,
            true,
            now,
        );
        let next_frame = Artwork {
            image: artwork(),
            identity: first.id,
        };
        let frame = ready.frame(Some(next_frame.clone()), path, adjustment, true, false, now);
        assert_eq!(frame.current.unwrap().id, next_frame.image.id);
        assert!(frame.previous.is_none());
        assert!(!frame.active);
        assert_eq!(frame.mix, 1.0);

        // Mid-blend into an animated wallpaper, its frames still advance.
        let mut ready = Readiness::default();
        let still = artwork();
        ready.frame(
            Some(still.clone().into()),
            path,
            adjustment,
            true,
            true,
            now,
        );
        let animated = artwork();
        let start = ready.frame(
            Some(animated.clone().into()),
            path,
            adjustment,
            true,
            false,
            now,
        );
        assert!(start.active);
        let later = Artwork {
            image: artwork(),
            identity: animated.id,
        };
        let blending = ready.frame(Some(later.clone()), path, adjustment, true, false, now);
        assert!(blending.active);
        assert_eq!(blending.current.unwrap().id, later.image.id);
        assert_eq!(blending.previous.unwrap().id, still.id);
    }

    #[gpui::test]
    fn animated_artwork_keeps_its_identity_while_it_plays(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("background.gif");
        {
            let file = std::fs::File::create(&path).unwrap();
            let mut encoder = image::codecs::gif::GifEncoder::new(file);
            for shade in [40u8, 200] {
                encoder
                    .encode_frame(image::Frame::from_parts(
                        image::RgbaImage::from_pixel(
                            16,
                            8,
                            image::Rgba([shade, shade, shade, 255]),
                        ),
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(100, 1),
                    ))
                    .unwrap();
            }
        }
        let theme = crate::theme::Theme::default();
        let effect = NewThreadBackgroundEffect::None;
        cx.update(|cx| assert!(prepare(effect, &theme, &path, None, cx).is_none()));
        cx.run_until_parked();
        // Effect raster for the still.
        cx.update(|cx| assert!(prepare(effect, &theme, &path, None, cx).is_none()));
        cx.run_until_parked();
        let view = cx.update(|cx| cx.new(|_| crate::new_thread_background_motion::WallpaperTick));
        let still = cx
            .update(|cx| prepare(effect, &theme, &path, None, cx))
            .unwrap();
        // Holding (no view) never starts playback.
        cx.update(|cx| {
            let source = background_luminance(&path, cx).unwrap();
            assert!(source.motion.is_some());
            assert!(source.player.lock().unwrap().is_none());
        });
        let mut seen = vec![still.image.id];
        for _ in 0..400 {
            let artwork = cx
                .update(|cx| prepare(effect, &theme, &path, Some(view.entity_id()), cx))
                .unwrap();
            assert_eq!(artwork.identity, still.identity);
            if !seen.contains(&artwork.image.id) {
                seen.push(artwork.image.id);
            }
            if seen.len() >= 3 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            cx.run_until_parked();
        }
        assert!(seen.len() >= 3, "playback never advanced: {seen:?}");
    }

    #[gpui::test]
    fn every_effect_is_generated_once_independently_of_viewport(cx: &mut gpui::TestAppContext) {
        let source = fixture();
        for effect in [
            NewThreadBackgroundEffect::Dither,
            NewThreadBackgroundEffect::Ascii,
            NewThreadBackgroundEffect::Halftone,
            NewThreadBackgroundEffect::Scanlines,
        ] {
            cx.update(|cx| {
                for _ in 0..100 {
                    assert!(source.raster_image(effect, false, cx).is_none());
                }
                assert_eq!(
                    source
                        .effects
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|(key, _)| *key == (effect, false))
                        .count(),
                    1
                );
            });
            cx.run_until_parked();
            cx.update(|cx| {
                let first = source.raster_image(effect, false, cx).unwrap();
                assert_eq!(first.size(0).width.0, 60);
                assert_eq!(first.size(0).height.0, 32);
                for _ in 0..100 {
                    assert!(Arc::ptr_eq(
                        &first,
                        &source.raster_image(effect, false, cx).unwrap()
                    ));
                }
            });
        }
    }
    #[test]
    fn light_treatments_use_light_paper_without_inverting_source_hues() {
        let source = fixture();
        for (light, dark) in [
            (source.ascii_pixels(true), source.ascii_pixels(false)),
            (source.scanline_pixels(true), source.scanline_pixels(false)),
            (
                source.halftone_pixels(60, 32, true),
                source.halftone_pixels(60, 32, false),
            ),
        ] {
            let brightness = |image: &image::RgbaImage| -> u64 {
                image
                    .pixels()
                    .map(|p| p.0[..3].iter().map(|c| u64::from(*c)).sum::<u64>())
                    .sum()
            };
            assert!(brightness(&light) > brightness(&dark));
            assert_eq!(light.dimensions(), dark.dimensions());
            // Raster output is BGRA; the warm source remains warm on light paper.
            assert!(light.pixels().all(|p| p.0[2] >= p.0[1] && p.0[1] >= p.0[0]));
        }
    }

    #[gpui::test]
    fn appearance_changes_cache_both_variants_and_share_unchanged_dither(
        cx: &mut gpui::TestAppContext,
    ) {
        let source = fixture();
        for effect in [
            NewThreadBackgroundEffect::Ascii,
            NewThreadBackgroundEffect::Halftone,
            NewThreadBackgroundEffect::Scanlines,
            NewThreadBackgroundEffect::Dither,
        ] {
            cx.update(|cx| {
                source.raster_image(effect, false, cx);
                source.raster_image(effect, true, cx);
            });
            cx.run_until_parked();
            cx.update(|cx| {
                let dark = source.raster_image(effect, false, cx).unwrap();
                let light = source.raster_image(effect, true, cx).unwrap();
                assert_eq!(
                    Arc::ptr_eq(&dark, &light),
                    effect == NewThreadBackgroundEffect::Dither
                );
                for _ in 0..100 {
                    assert!(Arc::ptr_eq(
                        &dark,
                        &source.raster_image(effect, false, cx).unwrap()
                    ));
                    assert!(Arc::ptr_eq(
                        &light,
                        &source.raster_image(effect, true, cx).unwrap()
                    ));
                }
            });
        }
        assert_eq!(source.effects.lock().unwrap().len(), 7);
    }

    #[test]
    fn raster_treatments_preserve_source_dimensions_and_alpha() {
        let source = fixture();
        for image in [
            source.dither_pixels(60, 32),
            source.ascii_pixels(false),
            source.scanline_pixels(false),
            source.ascii_pixels(true),
            source.scanline_pixels(true),
        ] {
            assert_eq!(image.dimensions(), (60, 32));
            assert!(image.pixels().all(|pixel| pixel.0[3] == 200));
        }
        assert_eq!(source.halftone_pixels(60, 32, false).dimensions(), (60, 32));
    }
}
