//! The parts of the Windows banners and taskbar dot that need no desktop:
//! the toast's XML and the overlay icon's pixels. Built everywhere for
//! tests; used by `windows.rs`.

/// The toast's XML: title and body, silent (the app plays its own chime),
/// and with a link, a click that opens it.
pub(super) fn toast_xml(title: &str, body: &str, link: Option<&str>) -> String {
    let launch = link
        .map(|link| {
            format!(
                r#" launch="{}" activationType="protocol""#,
                xml_escape(link)
            )
        })
        .unwrap_or_default();
    format!(
        r#"<toast{launch}><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#,
        xml_escape(title),
        xml_escape(body),
    )
}

/// XML 1.0 can't hold most control characters, even escaped: they become
/// spaces, so a model-written title can't make the toast fail to parse.
fn xml_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\t' | '\n' | '\r' => escaped.push(ch),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => escaped.push(' '),
            _ => escaped.push(ch),
        }
    }
    escaped
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The largest PNG-compressed frame of an `.ico` file: the image a toast's
/// `IconUri` can point at, which takes a PNG and not an icon resource.
/// `None` for a malformed file or one with bitmap frames only.
pub(super) fn largest_png_frame(ico: &[u8]) -> Option<&[u8]> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(ico.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(ico.get(at..at + 4)?.try_into().ok()?));
    // ICONDIR: reserved 0, type 1 (icon), then the frame count.
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    (0..usize::from(u16_at(4)?))
        .filter_map(|index| {
            // ICONDIRENTRY: width (0 means 256) at 0, byte length at 8,
            // file offset at 12.
            let entry = 6 + 16 * index;
            let width = match *ico.get(entry)? {
                0 => 256,
                width => u32::from(width),
            };
            let start = u32_at(entry + 12)? as usize;
            let frame = ico.get(start..start.checked_add(u32_at(entry + 8)? as usize)?)?;
            frame.starts_with(PNG_SIGNATURE).then_some((width, frame))
        })
        .max_by_key(|(width, _)| *width)
        .map(|(_, frame)| frame)
}

/// The taskbar overlay for `count`: none at 0; otherwise the dot, the same
/// for every count, with an accessible description that says how many
/// sessions need the user, since the dot doesn't.
pub(super) fn overlay_for(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 session needs you".to_owned()),
        n => Some(format!("{n} sessions need you")),
    }
}

/// The dot's icon handle, built the first time a count needs it and kept
/// after, so a count going from 1 to 2 changes only the overlay's
/// description. Rebuilt when the small-icon size changes (the display scale
/// did). Generic over the handle so it is tested without Windows.
pub(super) struct DotIcon<I> {
    built: Option<(usize, I)>,
}

impl<I: Copy> DotIcon<I> {
    pub(super) const fn new() -> Self {
        Self { built: None }
    }

    /// The dot at `size`: the kept handle when it was built at that size,
    /// otherwise `build` from [`dot_pixels`], with the old handle passed to
    /// `destroy`. `None` when `build` fails.
    pub(super) fn get(
        &mut self,
        size: usize,
        build: impl FnOnce(&[u32], usize) -> Option<I>,
        destroy: impl FnOnce(I),
    ) -> Option<I> {
        if let Some((built, icon)) = self.built
            && built == size
        {
            return Some(icon);
        }
        let icon = build(&dot_pixels(size), size)?;
        if let Some((_, old)) = self.built.replace((size, icon)) {
            destroy(old);
        }
        Some(icon)
    }
}

/// The badge red (#D93025), as BGRA bytes are read from a little-endian u32.
const BADGE: u32 = 0x00D9_3025;

/// The dot's diameter as a share of the overlay square. Measured from Teams'
/// taskbar dot: 21 px across in a 24 px overlay, centred, which is 14 of
/// 16 at 100% scale. The shell picks the corner of the app's icon the
/// overlay sits in (top right on Windows 11, as in that screenshot; bottom
/// right on Windows 10), so the dot is centred and needs no offset.
const DOT_DIAMETER: f32 = 7.0 / 8.0;

/// Samples per pixel along each axis for the dot's anti-aliased edge.
const SUBSAMPLES: usize = 8;

/// A `size`×`size` taskbar overlay: a plain red dot with a transparent
/// margin, as 32-bit ARGB pixels (alpha in the high byte, straight, not
/// premultiplied), rows top to bottom. Each pixel's alpha is the share of it
/// the circle covers, so the edge is smooth at every small-icon size.
pub(super) fn dot_pixels(size: usize) -> Vec<u32> {
    let centre = size as f32 / 2.0;
    let radius = size as f32 * DOT_DIAMETER / 2.0;
    let step = 1.0 / SUBSAMPLES as f32;
    let mut pixels = vec![0u32; size * size];
    for y in 0..size {
        for x in 0..size {
            let mut covered = 0;
            for sy in 0..SUBSAMPLES {
                for sx in 0..SUBSAMPLES {
                    let dx = x as f32 + (sx as f32 + 0.5) * step - centre;
                    let dy = y as f32 + (sy as f32 + 0.5) * step - centre;
                    covered += usize::from(dx * dx + dy * dy <= radius * radius);
                }
            }
            let alpha = (covered * 255).div_ceil(SUBSAMPLES * SUBSAMPLES) as u32;
            if alpha > 0 {
                pixels[y * size + x] = (alpha << 24) | BADGE;
            }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toast_with_a_target_opens_its_link() {
        assert_eq!(
            toast_xml("Fix <bug> & \"ship\"", "Run finished", Some("halterio://notification/chat-1")),
            "<toast launch=\"halterio://notification/chat-1\" activationType=\"protocol\">\
             <visual><binding template=\"ToastGeneric\">\
             <text>Fix &lt;bug&gt; &amp; &quot;ship&quot;</text><text>Run finished</text>\
             </binding></visual><audio silent=\"true\"/></toast>"
        );
        let plain = toast_xml("Connection unavailable", "Offline", None);
        assert!(plain.starts_with("<toast><visual>"), "{plain}");
        // Control characters can't break the document.
        assert_eq!(xml_escape("a\u{1}b\u{7}"), "a b ");
    }

    #[test]
    fn the_toast_icon_is_the_app_icons_largest_frame() {
        let ico = include_bytes!("../../../dist/windows/halterio.ico");
        let png = largest_png_frame(ico).expect("the app icon has PNG frames");
        assert!(png.starts_with(PNG_SIGNATURE));
        // IHDR's width and height follow the signature and the chunk header.
        assert_eq!(png[16..24], [0, 0, 1, 0, 0, 0, 1, 0], "256×256");

        // One 16px frame of bitmap data, a truncated file, another file type.
        let mut bitmap = vec![0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0, 4, 0, 0, 0, 22, 0, 0, 0];
        bitmap.extend([40, 0, 0, 0]);
        assert_eq!(largest_png_frame(&bitmap), None);
        assert_eq!(largest_png_frame(&ico[..64]), None);
        assert_eq!(largest_png_frame(PNG_SIGNATURE), None);
    }

    /// `SM_CXSMICON` at 100%, 125%, 150% and 200% display scale, and the
    /// clamp's ends in `windows.rs`.
    const ICON_SIZES: [usize; 6] = [16, 20, 24, 32, 48, 64];

    #[test]
    fn the_overlay_is_a_plain_red_dot() {
        for size in ICON_SIZES {
            let pixels = dot_pixels(size);
            assert_eq!(pixels.len(), size * size);
            let at = |x: usize, y: usize| pixels[y * size + x];
            // Every pixel is the badge red at some opacity: no digits, no
            // white, no other colour.
            assert!(
                pixels.iter().all(|&p| p & 0x00FF_FFFF == BADGE || p == 0),
                "{size}px"
            );
            // Opaque in the middle.
            let middle = size / 2;
            assert_eq!(at(middle, middle), 0xFF00_0000 | BADGE, "{size}px");
            // A transparent margin: the outermost ring of pixels is empty,
            // corners included.
            for i in 0..size {
                for (x, y) in [(i, 0), (i, size - 1), (0, i), (size - 1, i)] {
                    assert_eq!(at(x, y) >> 24, 0, "{size}px ({x}, {y})");
                }
            }
            // Its painted area is a 7/8-wide circle's, give or take the edge.
            let area: f32 = pixels.iter().map(|&p| (p >> 24) as f32 / 255.0).sum();
            let expected = std::f32::consts::PI * (size as f32 * DOT_DIAMETER / 2.0).powi(2);
            assert!(
                (area - expected).abs() < size as f32 * 0.1,
                "{size}px: {area} vs {expected}"
            );
        }
    }

    #[test]
    fn the_dot_is_round_and_anti_aliased() {
        for size in ICON_SIZES {
            let pixels = dot_pixels(size);
            let alpha = |x: usize, y: usize| pixels[y * size + x] >> 24;
            // The same under every mirror and the diagonal flip.
            for y in 0..size {
                for x in 0..size {
                    let a = alpha(x, y);
                    assert_eq!(a, alpha(size - 1 - x, y), "{size}px ({x}, {y})");
                    assert_eq!(a, alpha(x, size - 1 - y), "{size}px ({x}, {y})");
                    assert_eq!(a, alpha(y, x), "{size}px ({x}, {y})");
                }
            }
            // A soft edge: some pixels are partly covered.
            let partial = (0..size * size)
                .filter(|&i| (1..255).contains(&(pixels[i] >> 24)))
                .count();
            assert!(partial >= 8, "{size}px: {partial} edge pixels");
        }
    }

    #[test]
    fn the_overlay_describes_the_count_the_dot_leaves_out() {
        assert_eq!(overlay_for(0), None);
        assert_eq!(overlay_for(1).as_deref(), Some("1 session needs you"));
        assert_eq!(overlay_for(5).as_deref(), Some("5 sessions need you"));
        assert_eq!(overlay_for(120).as_deref(), Some("120 sessions need you"));
    }

    #[test]
    fn every_count_reuses_one_dot_icon() {
        let mut built = Vec::new();
        let mut destroyed = Vec::new();
        let mut dot = DotIcon::new();
        let mut get = |dot: &mut DotIcon<usize>, size: usize| {
            dot.get(
                size,
                |pixels, size| {
                    assert_eq!(pixels, dot_pixels(size));
                    built.push(size);
                    Some(built.len())
                },
                |old| destroyed.push(old),
            )
        };
        // 1, 5 and 120 sessions: one icon, built once.
        for count in [1, 5, 120] {
            assert!(overlay_for(count).is_some());
            assert_eq!(get(&mut dot, 24), Some(1), "{count} sessions");
        }
        // A new display scale builds it again at the new size, once.
        assert_eq!(get(&mut dot, 32), Some(2));
        assert_eq!(get(&mut dot, 32), Some(2));
        assert_eq!(built, [24, 32]);
        assert_eq!(destroyed, [1]);
        // A failed build leaves the kept icon alone and is tried again.
        let mut failing = DotIcon::<usize>::new();
        assert_eq!(failing.get(16, |_, _| None, |_| unreachable!()), None);
        assert_eq!(failing.get(16, |_, _| Some(7), |_| unreachable!()), Some(7));
    }
}
