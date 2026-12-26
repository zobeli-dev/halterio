//! The Halterio mark in colour (docs/design/halterio-identity.md §7): the
//! gold butterfly "H" from `dist/`, used in four places only (the boot
//! splash, the onboarding welcome, the new-session canvas, Settings → About).
//! Everything else keeps the single-colour `HALTERIO_LOGO` icon.
//!
//! Gold on white paper is weak, so light themes show the app-icon tile (the
//! mark on its indigo rounded square); dark themes show the bare mark.
//!
//! The art is embedded once and served through the app's asset source under
//! `brand/`, sized in the asset path (`brand/mark-48.svg`) so gpui rasterizes
//! each size crisply, once, and caches it.

use std::borrow::Cow;

use gpui::{AssetSource, Img, Result, SharedString, Styled as _, img, px};

use crate::theme::{Appearance, Theme};

const PREFIX: &str = "brand/";
/// The bare mark: viewBox 1130 × 980.
const MARK: &str = include_str!("../../../dist/halterio-mark.svg");
/// The app icon: the mark on its tile, inside 100 px of margin on 1024.
const TILE: &str = include_str!("../../../dist/halterio.svg");
/// The bare mark's height over its width.
const MARK_ASPECT: f32 = 980.0 / 1130.0;

/// Which art [`brand_mark`] paints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrandArt {
    /// The bare gold mark (dark themes).
    Mark,
    /// The mark on its indigo tile (light themes).
    Tile,
}

impl BrandArt {
    pub fn for_theme(theme: &Theme) -> Self {
        match theme.appearance {
            Appearance::Dark => Self::Mark,
            Appearance::Light => Self::Tile,
        }
    }
}

/// The mark in colour, `size` logical pixels square: the bare mark (its
/// width is `size`, centred vertically) on dark themes, the tile filling the
/// square on light ones. A plain image element; size and spacing around it
/// are the caller's.
///
/// ```ignore
/// .child(crate::brand_mark::brand_mark(48.0, &theme))
/// ```
pub fn brand_mark(size: f32, theme: &Theme) -> Img {
    brand_art(BrandArt::for_theme(theme), size)
}

/// [`brand_mark`] with the art chosen by the caller.
pub fn brand_art(art: BrandArt, size: f32) -> Img {
    let pixels = size.round().max(1.0) as u32;
    let (name, height) = match art {
        BrandArt::Mark => ("mark", size * MARK_ASPECT),
        BrandArt::Tile => ("tile", size),
    };
    img(SharedString::from(format!("{PREFIX}{name}-{pixels}.svg")))
        .flex_none()
        .w(px(size))
        .h(px(height))
}

/// The SVG for an asset path under `brand/`, with its intrinsic size set to
/// the size in the path (gpui rasterizes an SVG image at its intrinsic size).
fn art_svg(path: &str) -> Option<String> {
    let name = path.strip_prefix(PREFIX)?.strip_suffix(".svg")?;
    let (art, pixels) = name.rsplit_once('-')?;
    let pixels: u32 = pixels.parse().ok().filter(|p| (1..=1024).contains(p))?;
    match art {
        "mark" => {
            let height = pixels as f32 * MARK_ASPECT;
            Some(MARK.replacen(
                "<svg ",
                &format!(r#"<svg width="{pixels}" height="{height:.2}" "#),
                1,
            ))
        }
        // Crop the icon's margin: the tile spans 100..924.
        "tile" => Some(
            TILE.replacen(
                r#"width="1024" height="1024" viewBox="0 0 1024 1024""#,
                &format!(r#"width="{pixels}" height="{pixels}" viewBox="100 100 824 824""#),
                1,
            ),
        ),
        _ => None,
    }
}

/// The `brand/` part of the application's composite asset source.
pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(art_svg(path).map(|svg| Cow::Owned(svg.into_bytes())))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        // Sizes are generated on demand; there is nothing fixed to list.
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_art_is_sized_by_its_path() {
        let mark = art_svg("brand/mark-48.svg").unwrap();
        assert!(mark.starts_with(r#"<svg width="48" height="41.63" "#), "{}", &mark[..80]);
        let tile = art_svg("brand/tile-32.svg").unwrap();
        assert!(tile.contains(r#"width="32" height="32" viewBox="100 100 824 824""#));
        assert!(art_svg("brand/mark-0.svg").is_none());
        assert!(art_svg("brand/other-12.svg").is_none());
        assert!(art_svg("icons/mark-12.svg").is_none());
    }

    #[test]
    fn the_embedded_art_still_has_the_shapes_we_rewrite() {
        // The rewrites above key on these; a redrawn icon must keep them.
        assert!(TILE.contains(r#"width="1024" height="1024" viewBox="0 0 1024 1024""#));
        assert!(TILE.contains(r#"<rect x="100" y="100" width="824" height="824""#));
        assert!(MARK.contains(r#"viewBox="150 30 1130 980""#));
    }

    #[test]
    fn light_themes_get_the_tile() {
        assert_eq!(BrandArt::for_theme(&Theme::dark()), BrandArt::Mark);
        assert_eq!(BrandArt::for_theme(&Theme::light()), BrandArt::Tile);
    }

    #[test]
    fn both_arts_parse() {
        for path in ["brand/mark-48.svg", "brand/tile-48.svg"] {
            let svg = art_svg(path).unwrap();
            let tree = usvg::Tree::from_data(svg.as_bytes(), &usvg::Options::default());
            assert!(tree.is_ok(), "{path}: {:?}", tree.err());
        }
    }
}
