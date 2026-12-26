//! Captured pixels: resampling into frame images, a coarse fingerprint for
//! "did the screen change", and PNG encoding.

/// Tightly packed 8-bit RGBA, rows top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Rgba {
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> anyhow::Result<Rgba> {
        anyhow::ensure!(
            width > 0 && height > 0 && data.len() == width as usize * height as usize * 4,
            "capture returned {} bytes for {width}x{height}",
            data.len()
        );
        Ok(Rgba {
            width,
            height,
            data,
        })
    }

    fn pixel(&self, x: u32, y: u32) -> &[u8] {
        let at = (y as usize * self.width as usize + x as usize) * 4;
        &self.data[at..at + 4]
    }
}

/// Resize to `width`x`height`. Shrinking averages each output pixel's
/// footprint, so text stays legible; growing repeats pixels, so a zoom shows
/// the real pixel edges the model aims at rather than an invented blur.
pub fn resample(src: &Rgba, width: u32, height: u32) -> Rgba {
    if src.width == width && src.height == height {
        return src.clone();
    }
    let span = |o: u32, out: u32, len: u32| {
        let start = (o as u64 * len as u64 / out as u64) as u32;
        let end = ((o as u64 + 1) * len as u64).div_ceil(out as u64) as u32;
        (start.min(len - 1), end.clamp(start + 1, len))
    };
    let mut data = Vec::with_capacity(width as usize * height as usize * 4);
    for oy in 0..height {
        let (y0, y1) = span(oy, height, src.height);
        for ox in 0..width {
            let (x0, x1) = span(ox, width, src.width);
            let mut sum = [0u32; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    for (acc, v) in sum.iter_mut().zip(src.pixel(x, y)) {
                        *acc += *v as u32;
                    }
                }
            }
            let n = (y1 - y0) * (x1 - x0);
            data.extend(sum.iter().map(|acc| ((acc + n / 2) / n) as u8));
        }
    }
    Rgba {
        width,
        height,
        data,
    }
}

const PRINT_WIDTH: u32 = 96;
const PRINT_HEIGHT: u32 = 54;
/// Luma difference (0..=255) at which a fingerprint cell counts as changed.
const CELL_THRESHOLD: u8 = 6;

/// A coarse grayscale fingerprint of a capture. Each cell averages a patch of
/// the display, so sensor-level noise vanishes while a menu, dialog, page or
/// highlighted row still moves several cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint(Vec<u8>);

pub fn fingerprint(src: &Rgba) -> Fingerprint {
    let small = resample(
        src,
        PRINT_WIDTH.min(src.width),
        PRINT_HEIGHT.min(src.height),
    );
    Fingerprint(
        small
            .data
            .chunks_exact(4)
            .map(|p| ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8)
            .collect(),
    )
}

/// Share of fingerprint cells that changed, 0.0..=1.0.
pub fn changed_fraction(before: &Fingerprint, after: &Fingerprint) -> f32 {
    if before.0.len() != after.0.len() || before.0.is_empty() {
        return 1.0;
    }
    let changed = before
        .0
        .iter()
        .zip(&after.0)
        .filter(|(a, b)| a.abs_diff(**b) >= CELL_THRESHOLD)
        .count();
    changed as f32 / before.0.len() as f32
}

pub fn encode_png(image: &Rgba) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder.write_header()?.write_image_data(&image.data)?;
    }
    Ok(out)
}
