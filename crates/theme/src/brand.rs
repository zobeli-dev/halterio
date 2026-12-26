//! Brand constants from the Halterio mark (`dist/halterio.svg`): the indigo
//! tile, the gold-to-orange wings and the Ink that sits on them
//! (docs/design/halterio-identity.md §2).

use crate::Color;

/// Top and bottom of the icon's indigo tile, as drawn in `dist/halterio.svg`
/// (the colour mark's tile on light themes). No dark theme surface uses them.
pub const TILE_TOP: Color = Color::rgb(0x1a, 0x1d, 0x45);
pub const TILE_BOTTOM: Color = Color::rgb(0x0b, 0x0c, 0x1f);
/// Text and glyphs on gold.
pub const INK: Color = Color::rgb(0x0d, 0x0f, 0x3a);
/// The wings' gradient in the mark runs Gold to Orange (`dist/halterio.svg`);
/// it is the mark's own, never a button fill.
pub const GOLD: Color = Color::rgb(0xfd, 0xd6, 0x22);
/// "Needs you".
pub const AMBER: Color = Color::rgb(0xfd, 0xba, 0x0c);
/// End of the wings' gradient in the mark.
pub const ORANGE: Color = Color::rgb(0xfa, 0x8a, 0x0a);
/// "Running": the second brand hue.
pub const PERIWINKLE: Color = Color::rgb(0xa5, 0xb4, 0xfc);
/// The primary-action plate: one flat amber with Ink on it, the same in
/// both appearances (the owner's call, 2026-11-12: no gradient on buttons).
pub const PLATE: Color = Color::rgb(0xff, 0x9f, 0x23);
