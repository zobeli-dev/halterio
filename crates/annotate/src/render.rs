//! Keyframe images and the contact sheet.
//!
//! Images stay visual, as in Scrawl: the screenshot, the red ink drawn on it,
//! a thin ring where a click landed, and the keyframe's number alone on a
//! small white chip (no `#`, no time; the text pairs `[#N · M:SS]` with the
//! words). The chip sits top-left and moves top-right when ink or a click is
//! under it.
use std::path::Path;

use anyhow::{Context, Result};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke as Pen, Transform,
};

use crate::platform::Image;
use crate::{Click, Display, Pt, Stroke};

const INK: (u8, u8, u8) = crate::ink::RED;
/// Contact sheets are at most this long on their long side.
pub const SHEET_LONG_EDGE: u32 = 1600;
const GUTTER: u32 = 6;
const SHEET_BACKGROUND: (u8, u8, u8) = (0x16, 0x16, 0x18);

pub fn write_png(path: &Path, image: &Image) -> Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, image.width, image.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    let rgb: Vec<u8> = image
        .rgba
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    writer.write_image_data(&rgb)?;
    writer.finish()?;
    Ok(())
}

/// Better compression for files that are kept.
pub fn write_png_small(path: &Path, image: &Image) -> Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, image.width, image.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Balanced);
    let mut writer = encoder.write_header()?;
    let rgb: Vec<u8> = image
        .rgba
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    writer.write_image_data(&rgb)?;
    writer.finish()?;
    Ok(())
}

pub fn read_png(path: &Path) -> Result<Image> {
    let decoder = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?,
    ));
    let mut reader = decoder.read_info()?;
    let mut buffer = vec![0; reader.output_buffer_size().context("image too large")?];
    let info = reader.next_frame(&mut buffer)?;
    buffer.truncate(info.buffer_size());
    let rgba = match (info.color_type, info.bit_depth) {
        (png::ColorType::Rgba, png::BitDepth::Eight) => buffer,
        (png::ColorType::Rgb, png::BitDepth::Eight) => buffer
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        other => anyhow::bail!("unexpected sample format {other:?}"),
    };
    Ok(Image {
        width: info.width,
        height: info.height,
        rgba,
    })
}

fn pixmap(image: &Image) -> Result<Pixmap> {
    // Opaque pixels are already premultiplied.
    let size = tiny_skia::IntSize::from_wh(image.width, image.height).context("empty image")?;
    Pixmap::from_vec(image.rgba.clone(), size).context("image size")
}

fn to_image(pixmap: Pixmap) -> Image {
    Image {
        width: pixmap.width(),
        height: pixmap.height(),
        rgba: pixmap.take(),
    }
}

/// Frame pixels per display point.
fn pixels_per_point(image: &Image, display: &Display) -> f32 {
    image.width as f32 / display.width.max(1.0)
}

/// The screenshot with its ink and clicks drawn in, no number yet.
pub fn ink(
    image: &Image,
    display: &Display,
    strokes: &[&Stroke],
    clicks: &[&Click],
) -> Result<Image> {
    let mut canvas = pixmap(image)?;
    let k = pixels_per_point(image, display);
    let to_px = |p: Pt| (p.x * k, p.y * k);
    for stroke in strokes {
        let smooth = crate::ink::smooth(&stroke.points);
        let Some(path) = polyline(smooth.iter().map(|p| to_px(*p))) else {
            continue;
        };
        stroke_path(&mut canvas, &path, (crate::ink::WIDTH * k).max(3.0), INK, 1.0);
    }
    for click in clicks {
        let (x, y) = to_px(click.at);
        let radius = 13.0 * k;
        if let Some(ring) = PathBuilder::from_circle(x, y, radius) {
            stroke_path(&mut canvas, &ring, 4.0 * k, (255, 255, 255), 0.45);
            stroke_path(&mut canvas, &ring, 2.0 * k, INK, 0.85);
        }
        if let Some(dot) = PathBuilder::from_circle(x, y, 2.5 * k) {
            fill_path(&mut canvas, &dot, INK, 0.9);
        }
    }
    Ok(to_image(canvas))
}

/// Where the number chip goes on an image of `width`: top-left unless ink or
/// a click (given in the image's pixels as boxes) is under it.
fn chip_corner(width: u32, chip: (f32, f32), avoid: &[(f32, f32, f32, f32)]) -> (f32, f32) {
    let inset = 5.0;
    let left = (inset, inset);
    let covered = |(x, y): (f32, f32)| {
        avoid.iter().any(|&(x0, y0, x1, y1)| {
            x0 < x + chip.0 + 4.0 && x1 > x - 4.0 && y0 < y + chip.1 + 4.0 && y1 > y - 4.0
        })
    };
    if !covered(left) {
        return left;
    }
    (width as f32 - inset - chip.0, inset)
}

/// Boxes (in `image` pixels) to keep the chip off.
pub fn marks_boxes(
    image: &Image,
    display: &Display,
    strokes: &[&Stroke],
    clicks: &[&Click],
) -> Vec<(f32, f32, f32, f32)> {
    let k = pixels_per_point(image, display);
    let mut boxes: Vec<_> = strokes
        .iter()
        .map(|s| {
            let (min, max) = s.bounds();
            (min.x * k, min.y * k, max.x * k, max.y * k)
        })
        .collect();
    boxes.extend(clicks.iter().map(|c| {
        let r = 16.0 * k;
        (
            c.at.x * k - r,
            c.at.y * k - r,
            c.at.x * k + r,
            c.at.y * k + r,
        )
    }));
    boxes
}

/// `image` with the keyframe number's chip, `size` pixels tall.
pub fn numbered(
    image: &Image,
    number: usize,
    size: f32,
    avoid: &[(f32, f32, f32, f32)],
) -> Result<Image> {
    let mut canvas = pixmap(image)?;
    let digits = number.to_string();
    // A 5x7 pixel font: each cell is `cell` pixels.
    let cell = (size / 12.0).max(1.0).round();
    let text_w = digits.len() as f32 * 5.0 * cell + (digits.len() as f32 - 1.0) * cell;
    let chip = ((text_w + 5.0 * cell).max(size), size);
    let (x, y) = chip_corner(image.width, chip, avoid);
    let radius = size * 0.22;
    if let Some(rect) = rounded_rect(x, y, chip.0, chip.1, radius) {
        fill_path(&mut canvas, &rect, (255, 255, 255), 1.0);
        stroke_path(
            &mut canvas,
            &rect,
            (size / 16.0).max(1.0),
            (0x1A, 0x1A, 0x1A),
            0.9,
        );
    }
    let mut paint = Paint::default();
    paint.set_color_rgba8(0x11, 0x11, 0x11, 255);
    let tx = x + (chip.0 - text_w) / 2.0;
    let ty = y + (chip.1 - 7.0 * cell) / 2.0;
    for (i, ch) in digits.chars().enumerate() {
        let glyph = DIGITS[ch.to_digit(10).unwrap_or(0) as usize];
        let gx = tx + i as f32 * 6.0 * cell;
        for (row, bits) in glyph.iter().enumerate() {
            for column in 0..5 {
                if bits & (0b10000 >> column) != 0 {
                    if let Some(r) = Rect::from_xywh(
                        gx + column as f32 * cell,
                        ty + row as f32 * cell,
                        cell,
                        cell,
                    ) {
                        canvas.fill_rect(r, &paint, Transform::identity(), None);
                    }
                }
            }
        }
    }
    Ok(to_image(canvas))
}

/// Keyframes (already inked, unnumbered) packed in time order, left to right
/// and top to bottom, with tight gutters on a dark canvas; each tile gets its
/// number's chip at one size.
pub fn contact_sheet(frames: &[(usize, Image, Vec<(f32, f32, f32, f32)>)]) -> Result<Image> {
    anyhow::ensure!(!frames.is_empty(), "no keyframes");
    let (fw, fh) = (frames[0].1.width as f32, frames[0].1.height as f32);
    let columns = (frames.len() as f32).sqrt().ceil() as u32;
    let rows = (frames.len() as u32).div_ceil(columns);
    let mut tile_w = (SHEET_LONG_EDGE - GUTTER * (columns + 1)) as f32 / columns as f32;
    let mut tile_h = tile_w * fh / fw;
    let height = rows as f32 * tile_h + (GUTTER * (rows + 1)) as f32;
    if height > SHEET_LONG_EDGE as f32 {
        let fit = (SHEET_LONG_EDGE - GUTTER * (rows + 1)) as f32 / (rows as f32 * tile_h);
        tile_w *= fit;
        tile_h *= fit;
    }
    let (tile_w, tile_h) = (tile_w.floor() as u32, tile_h.floor() as u32);
    let width = columns * tile_w + GUTTER * (columns + 1);
    let height = rows * tile_h + GUTTER * (rows + 1);
    let mut sheet = Pixmap::new(width, height).context("sheet size")?;
    sheet.fill(Color::from_rgba8(
        SHEET_BACKGROUND.0,
        SHEET_BACKGROUND.1,
        SHEET_BACKGROUND.2,
        255,
    ));
    for (i, (number, frame, boxes)) in frames.iter().enumerate() {
        let scale = tile_w as f32 / frame.width as f32;
        let tile = resample(frame, tile_w, tile_h);
        let boxes: Vec<_> = boxes
            .iter()
            .map(|&(a, b, c, d)| (a * scale, b * scale, c * scale, d * scale))
            .collect();
        let tile = numbered(&tile, *number, 24.0, &boxes)?;
        let tile = pixmap(&tile)?;
        let (column, row) = (i as u32 % columns, i as u32 / columns);
        let x = GUTTER + column * (tile_w + GUTTER);
        let y = GUTTER + row * (tile_h + GUTTER);
        sheet.draw_pixmap(
            x as i32,
            y as i32,
            tile.as_ref(),
            &tiny_skia::PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
    Ok(to_image(sheet))
}

/// Area-averaging resize: shrinking a screenshot keeps text legible.
pub fn resample(src: &Image, width: u32, height: u32) -> Image {
    if src.width == width && src.height == height {
        return src.clone();
    }
    let span = |o: u32, out: u32, len: u32| {
        let start = (o as u64 * len as u64 / out as u64) as u32;
        let end = ((o as u64 + 1) * len as u64).div_ceil(out as u64) as u32;
        (start.min(len - 1), end.clamp(start + 1, len))
    };
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for oy in 0..height {
        let (y0, y1) = span(oy, height, src.height);
        for ox in 0..width {
            let (x0, x1) = span(ox, width, src.width);
            let mut sum = [0u32; 4];
            for y in y0..y1 {
                let row = (y as usize * src.width as usize) * 4;
                for x in x0..x1 {
                    let at = row + x as usize * 4;
                    for (acc, v) in sum.iter_mut().zip(&src.rgba[at..at + 4]) {
                        *acc += *v as u32;
                    }
                }
            }
            let n = (y1 - y0) * (x1 - x0);
            rgba.extend(sum.iter().map(|acc| ((acc + n / 2) / n) as u8));
        }
    }
    Image {
        width,
        height,
        rgba,
    }
}

/// A path through `points` (already smoothed: [`crate::ink::smooth`]).
fn polyline(points: impl Iterator<Item = (f32, f32)>) -> Option<tiny_skia::Path> {
    let points: Vec<_> = points.collect();
    let mut pb = PathBuilder::new();
    let (&first, rest) = points.split_first()?;
    pb.move_to(first.0, first.1);
    if rest.is_empty() {
        pb.line_to(first.0 + 0.1, first.1);
    }
    for p in rest {
        pb.line_to(p.0, p.1);
    }
    pb.finish()
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn paint(color: (u8, u8, u8), alpha: f32) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color.0, color.1, color.2, (alpha * 255.0) as u8);
    paint.anti_alias = true;
    paint
}

fn stroke_path(
    canvas: &mut Pixmap,
    path: &tiny_skia::Path,
    width: f32,
    color: (u8, u8, u8),
    alpha: f32,
) {
    let pen = Pen {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Pen::default()
    };
    canvas.stroke_path(
        path,
        &paint(color, alpha),
        &pen,
        Transform::identity(),
        None,
    );
}

fn fill_path(canvas: &mut Pixmap, path: &tiny_skia::Path, color: (u8, u8, u8), alpha: f32) {
    canvas.fill_path(
        path,
        &paint(color, alpha),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

/// 5x7 digits, one row per byte, the high of five bits on the left.
const DIGITS: [[u8; 7]; 10] = [
    [
        0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
    ],
    [
        0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
    ],
    [
        0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
    ],
    [
        0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110,
    ],
    [
        0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
    ],
    [
        0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
    ],
    [
        0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
    ],
    [
        0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
    ],
    [
        0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
    ],
    [
        0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
    ],
];

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(width: u32, height: u32) -> Image {
        Image {
            width,
            height,
            rgba: [200u8, 200, 200, 255].repeat((width * height) as usize),
        }
    }
    fn display() -> Display {
        Display {
            id: 1,
            origin: Pt::default(),
            width: 400.0,
            height: 250.0,
            scale: 2.0,
        }
    }
    fn at(image: &Image, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * image.width + x) * 4) as usize;
        [image.rgba[i], image.rgba[i + 1], image.rgba[i + 2]]
    }

    #[test]
    fn ink_lands_where_it_was_drawn_in_frame_pixels() {
        let frame = gray(800, 500);
        let stroke = Stroke {
            start_ms: 0,
            end_ms: 100,
            points: vec![Pt::new(100.0, 100.0), Pt::new(200.0, 100.0)],
        };
        let out = ink(&frame, &display(), &[&stroke], &[]).unwrap();
        // 2 px per point: the line runs along y = 200 from x = 200 to 400.
        let [r, g, _] = at(&out, 300, 200);
        assert!(r > 200 && g < 120, "{:?}", at(&out, 300, 200));
        assert_eq!(at(&out, 300, 300), [200, 200, 200]);
    }

    #[test]
    fn the_chip_moves_right_when_ink_is_under_it() {
        assert_eq!(chip_corner(800, (24.0, 24.0), &[]), (5.0, 5.0));
        assert_eq!(
            chip_corner(800, (24.0, 24.0), &[(0.0, 0.0, 40.0, 40.0)]),
            (771.0, 5.0)
        );
        let out = numbered(&gray(200, 100), 7, 24.0, &[]).unwrap();
        // White chip at the top-left, dark digit pixels inside it.
        assert_eq!(at(&out, 7, 7), [255, 255, 255]);
        let dark = (5..29)
            .flat_map(|x| (5..29).map(move |y| (x, y)))
            .any(|(x, y)| at(&out, x, y)[0] < 40);
        assert!(dark);
    }

    #[test]
    fn sheets_pack_frames_in_rows_within_the_long_edge() {
        let frames: Vec<_> = (1..=5).map(|n| (n, gray(1920, 1200), vec![])).collect();
        let sheet = contact_sheet(&frames).unwrap();
        assert!(sheet.width <= SHEET_LONG_EDGE && sheet.height <= SHEET_LONG_EDGE);
        // Three columns, two rows.
        assert!(sheet.width > sheet.height);
        assert_eq!(
            at(&sheet, 2, 2),
            [SHEET_BACKGROUND.0, SHEET_BACKGROUND.1, SHEET_BACKGROUND.2]
        );
    }

    #[test]
    fn png_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        let mut image = gray(3, 2);
        image.rgba[0] = 10;
        write_png(&path, &image).unwrap();
        let back = read_png(&path).unwrap();
        assert_eq!((back.width, back.height), (3, 2));
        assert_eq!(back.rgba, image.rgba);
    }
}
