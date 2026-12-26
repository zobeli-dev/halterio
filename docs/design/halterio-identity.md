# Halterio identity ("Wings")

Status: **WP0 to WP7 shipped and WP8's tokens done** — merged as PR #221 and
shipped in v0.6.0; the site was redone in PR #270.

Halterio's first look was charcoal neutrals, Geist, Solar icons, a frosted window, a
pixel-glyph spinner, and a composer and sounds that could belong to any app. Only the
accent, the mark and the sidebar structure were its own. This document fixes one identity, taken from
the app icon (`dist/halterio.svg`: a gold butterfly "H" on an indigo tile), and lists the
work packages that apply it.

The bar for every package: a person using the app all day must find the result **better**
than before, not only different. Legibility, contrast, density and speed never get worse.

## 1. The idea

- **The sidebar is a quiet step down.** In Halterio Dark the sidebar is a little darker
  than the content beside it, almost flat, so it reads as its own place without a hard
  line. Dark is a calm neutral gray like Dracula's, not blue. The icon's indigo tile
  (`#1A1D45` to `#0B0C1F`) lives on in the app icon, in the colour mark's tile on light
  themes and in Halterio Light's indigo tint.
- **Amber means "yours".** One flat amber (`#FF9F23`, Ink label) is the primary action
  in both appearances, and amber marks "Needs you". Nothing else is amber. The
  gold-to-orange gradient stays in the mark's wings only; no button carries a gradient
  (the owner's call, 2026-11-12: "this gradient in all the buttons is ugly… just a flat
  color please").
- **Wings mean "working".** A small two-wing indicator, the mark drawn in dots, replaces
  the old 2×3 pixel glyph wherever an agent is running.

One signature, used with restraint. Everything else stays quiet.

## 2. Colour

Brand constants, from the mark:

| Name | Hex | Use |
| --- | --- | --- |
| Tile top / bottom | `#1A1D45` / `#0B0C1F` | the icon's tile (and the colour mark's on light themes); no dark surface |
| Ink | `#0D0F3A` | text and glyphs on the plate and on gold |
| Plate | `#FF9F23` | the primary action, flat, both appearances |
| Gold | `#FDD622` | the wings' gradient start (the mark only) |
| Amber | `#FDBA0C` | "Needs you" |
| Orange | `#FA8A0A` | the wings' gradient end (the mark only) |
| Periwinkle | `#A5B4FC` | "Running" (the second brand hue) |

**Halterio Dark and Halterio Light** (the defaults; ids stay `halterio-dark` /
`halterio-light`). Shipped values, defined in `crates/theme/src/builtins/halterio.rs`
(Dark repainted gray on 2026-11-12, see below). Other surfaces (site, web app, mobile)
copy these. Washes are alpha over whatever sits beneath; the hex in brackets is the
result on the dark shell.

| Role | Dark | Light | Notes |
| --- | --- | --- | --- |
| shell (the content plane the window paints) | `#282A36` | `#F6F6FB` | what people read on |
| background (editor, files, panels) | `#21222C` | `#FFFFFF` | one step deeper in dark, white paper in light |
| raised (opaque chips, plates) | `#3B3E4F` | `#E3E5F2` | |
| input (composer plate) | raised at 64% (`#3B3E4FA3`) = `#323442` over background, `#343746` over shell | `#FFFFFF` | |
| card | `#2E303D` | `#FFFFFF` | |
| dialog / popover | `#303340` / `#323543` | `#FEFEFE` / `#FEFEFF` | card mixed toward raised (18% / 34% dark, 4% / 2% light) |
| text | `#F4F5FA` | `#141436` | 13.1:1 / 16.5:1 on shell |
| muted | `#C3C6D8` | `#444865` | 8.4:1 / 8.3:1 on shell |
| faint | `#A7AAC1` | `#606480` | 6.2:1 / 5.4:1 on shell; dark 4.6:1, light 4.6:1 on raised |
| hover / border / strong border | white 11% / 10% / 18% (`#40414C` / `#3E404A` / `#4F505A`) | Ink 6% / 12% / 22% | |
| accent | `#FF9F23` (oklch 0.79 0.17 64) | `#B74700` (oklch 0.54 0.165 48) | 6.9:1 / 5.0:1 on shell |
| on-accent | Ink `#0D0F3A` (8.9:1) | `#FFFFFF` (5.4:1) | |
| running | Periwinkle `#A5B4FC` | `#4243B0` | busy, running pill, working glyph |
| needs you | Amber `#FDBA0C` | `#8A5200` | light: 4.6:1 on the selected row at the sidebar's foot, 5.5:1 / 5.1:1 on its ends |
| danger / warning / success | `#FC8888` / `#FACC15` / `#34D399` | `#DC2626` / `#896600` / `#187A3B` | dark danger lifted from `#F87171` to clear 4.5:1 on raised, dialogs and popovers |
| danger / warning / success muted | `#FAA7A8` / `#F9D64E` / `#64DCB1` | derived | each mixed toward text |
| sidebar gradient (top → bottom) | `#22232D` → `#1E1F28` | `#EDEEF8` → `#E4E6F3` | dark: a quiet step below the shell |
| nav active / hover, row selected / border | white 8% / 4%, 6% / 12% | Ink 7% / 4%, 6% / 12% | dark selected row = `#30313A` on the sidebar top |
| canvas glows (top right, bottom) | Amber 7%, Periwinkle 5% | Amber 14%, `#6366F1` 9% | dark: fainter so the gray stays gray |
| inline code | text on white 7% | text on Ink 5.5% | |
| list markers, quote rail | muted | muted | |
| diff hunk wash | Periwinkle 8% | Ink 5% | |
| primary plate | flat `#FF9F23`, Ink `#0D0F3A` label (8.9:1) | same | `Theme::primary_plate()`; no gradient; Graphite too |
| plate hover / pressed | `#FFAC42` / `#F98C00` (HSL lightness +6% / −8%), Ink 9.8:1 / 7.7:1 | same | `primary_plate_hover()` / `primary_plate_pressed()`; a disabled Send is the neutral 9% wash with a muted arrow |
| terminal background | `#21222C` (foreground text, selection white 22%) | `#FAFAFC` | ANSI unchanged |
| syntax (dark) | comment `#9599B3`, keyword `#9B8EF8`, string `#34D399`, number `#FACC15`, type `#C084FC`, function `#60A5FA`, property / tag `#F472B6`, variable `#F4F5FA`, punctuation `#A7ABC2`, attribute `#22D3EE`, invalid `#FC8888` | unchanged | dark keyword lifted from `#8B7CF6` (4.3:1 on shell) |
| surface | opaque | opaque | Frosted still selectable |

**Halterio Dark is gray (owner's decision, 2026-11-12).** The first Halterio Dark was
deep indigo (shell `#0C0D1B`, background `#080915`, the tile as the sidebar). The owner
found it too dark blue and asked for something more black or gray, like Dracula's gray.
So Halterio Dark takes Dracula's grays (`#282A36` / `#21222C`, raised near its selection
`#44475A`) and the indigo palette is gone, not kept as another theme: **dark blue is
Halterio Night, near-black is Graphite.** Halterio Light did not change. Everything else
in the identity stays (amber accent, Ink on accent, the plate, periwinkle, amber "Needs
you", neutral inline code, muted markers, opaque surface, the wings). Because the gray
plane is lighter, contrast is lower than on the near-black planes; it is held to
absolute floors instead of to Graphite's: text at least 12:1 on the shell and
background, muted 7:1, and faint, muted and every status colour 4.5:1 as text on every
surface they are painted on (shell, background, card, raised, dialog, popover, the
composer, the sidebar and its selected row). Faint (`#9EA1B8` → `#A7AAC1`), danger and
the keyword colour were lifted to meet them.

Changes from the first seeds: the seed "background" became `shell`, because the shell
tone is what the window paints behind content; background is one step deeper. Neutrals
were darkened slightly and their chroma lowered so every text tone keeps at least the
contrast the old charcoal palette had (tested against Graphite; since the gray repaint
only Light is held to that). The dark accent moved
from hue 68 to 64 and the light accent to `#B74700` so they stay clearly apart from
warning yellow (`#FACC15` dark, `#896600` light, which moved from `#A16207` for the same
reason). Light text is Ink-like `#141436`, paired by contrast with dark.

- Light neutrals carry the tile's indigo hue (about 279) at low chroma; dark neutrals are
  gray with only a hair of cool (blue leads by at most 20 of 255). This is a work surface
  read for hours: tint, never saturate.
- The accent stays visibly distinct from `warning` (yellow) and `danger` (red).
- The primary action plate is one flat amber `#FF9F23` with Ink on top, the same in Light
  (where the text accent stays the darker `#B74700`: the plate is a fill, not text). With
  a preset accent (Violet, …) the plate is the solid accent with its own label.

**Graphite.** The first charcoal pair moves to a new family `halterio-graphite`
(`halterio-graphite` "Graphite", `halterio-graphite-light` "Graphite Light") with the
same accent and accent discipline, so nobody loses it. It keeps the old frosted
recommendation and the old sidebar.

**Halterio Night** stays as it is: it is the dark blue choice.

**Surface.** Halterio Dark and Light recommend **opaque** surfaces. The `Frosted`
preference keeps working for people who choose it.

Shipped: a new install starts on `ThemeDefault` (it used to be set to `Frosted`, which
overrode the theme). Because every install had `Frosted` written out, a stored `Frosted`
can't be told from "never chose", so `ui-settings.json` files from before the
`identityDefaults` marker (generation 1, `crates/ui/src/settings.rs`) move `Frosted` to
`ThemeDefault` once: opaque on Halterio, still frosted on Graphite. `Opaque` is never
touched, and `Frosted` chosen after the move is kept. The same marker covers the font
move in §3.

**Accent discipline.** Today the accent paints inline code, list bullets, the busy state
and "Running" as well as actions. Change the roles, not the call sites, where possible:

| Role | Now | New |
| --- | --- | --- |
| primary action, focus ring, caret, selection | accent | accent (unchanged) |
| "Needs you" | accent | Amber |
| busy / "Running" | accent | Periwinkle (deep indigo in light) |
| inline code text | accent | text colour on a neutral wash |
| list bullets, ordered numbers, quote rail | accent | muted |
| diff hunk header wash | accent | cool wash |

Imported and VS Code themes keep their own behaviour.

## 3. Type

- UI: **Hanken Grotesk** (OFL). Code and terminal: **JetBrains Mono** (OFL).
- They become the defaults for new installs and for people who never chose a font. Geist
  and Geist Mono stay bundled and selectable. Shipped: every save wrote the default faces
  out, so files from before the `identityDefaults` marker move Geist to Hanken Grotesk
  and Geist Mono to JetBrains Mono once (UI, terminal and code font each); installed
  fonts stay, and Geist chosen after the move is kept (§2, Surface, for the marker).
- Sizes and weights do not change. If the new face is harder to read at 12 to 13 px in
  fixture captures, stop and report with captures. Second and third choices: Figtree,
  IBM Plex Sans.

## 4. Icons

The interface glyphs in `crates/ui/assets/icons` are IBM's **Carbon** icons
(`@carbon/icons`, Apache-2.0), chosen by the owner on 2026-11-25 to replace Phosphor,
keeping every file name. Carbon's 16 px drawing is used where it has one, else the 32 px
one, which is 1 px lines at 16 px like Phosphor's regular weight. Several names share one
Carbon glyph. Provider and product marks (`*-mark.svg`, `halterio-logo.svg`),
`pull-request-draft` and the Linux caption glyphs stay. Icons must keep `currentColor`
and render crisply at 14 to 16 px. Credit Carbon in `THIRD_PARTY_NOTICES.md`.

The take from the owner's Figma design system (a Carbon subset) is not used: its copies
have 0.6 px lines at 16 px, lighter than the rest of the interface. Take new icons from
the `@carbon/icons` package.

The panel toggles (sidebar, Changes, terminal, session card) are Carbon's
`open-panel--*` glyphs drawn from quads in `icons.rs`, on a 32-unit box: a 28 × 24
frame with a 2-unit stroke and corner radius 2, split by a 2-unit divider. The panel side
fills from the frame's edge as the panel opens, ending as `open-panel--filled--*`; the
owner asked to keep that animation. The Files toggle (`folder-tree`) is Carbon's plain
folder, which matches that frame; Carbon's tree glyphs were too busy at 16 px and, as
on 2026-11-12, did not say "files".

## 5. Shape

- Panel radius 10 to 12, control radius 6 to 8. Bubble radius stays 16. Shipped (WP7):
  `Theme::PANEL_RADIUS` / `CONTROL_RADIUS` and the surface toolbars' control radius. The
  20 px bordered retry chips keep 6, because 8 turns them into pills. Most radii in the app
  are still literals; they were left alone.
- The user's message bubble gets one tight corner (bottom right, 6): the wing cut.
  (`Theme::BUBBLE_TAIL_RADIUS`, transcript only.)
- ~~The selected sidebar row gets a short leaf-shaped marker on its left edge in the
  accent.~~ Tried and left out (WP7): at 3 × 14 px the leaf reads as a dot, an accent dot
  beside the row is easily taken for the amber "Needs you" dot, and the selected row's
  wash already marks it.

## 6. Motion and loaders

- `wing_spinner`: the mark as a 5 × 5 dot matrix (upper wings flaring out, the bar
  joining them, lower wings tapering in), in the theme's three glyph tones from the top
  row to the bottom. The dots do not move: a fold dims them from the wing tips inward to
  a faint floor (16%) and lights them again, a 1.4 s raised-cosine beat at 15 Hz. It
  respects reduced motion like the loaders it replaces (every dot lit, the brightness
  breathing under the system setting; still under the app's own).
  The owner asked for dots, "like the one that was before the butterfly" (2026-11-12);
  the first version drew two smooth vector wings that narrowed.
  `loaders::wing_spinner` / `wing_spinner_mono` / `wing_spinner_square`
  (`crates/ui/src/loaders/wings.rs`, motion in `motion/wings.rs`): round quads snapped
  to device pixels, a 2 px pitch in sidebar rows (10 × 10) and 2.5 px on the
  transcript's working line (12.5 × 12.5). The web app's `Wings` is the same matrix.
- Boot splash: the colour mark instead of the dot-matrix spinner, with the wings beside
  the status line (connecting can take long enough to look frozen).

## 7. The mark in colour

Four places only: boot splash, onboarding welcome, the new-session canvas, Settings →
About. Empty states stay plain. `brand_mark::brand_mark(size, &theme)`: the bare mark on
dark themes, the mark on its indigo tile on light ones (gold on white is weak).

## 8. New-session canvas and composer

- Canvas: the theme's glows, the colour mark (small), the headline "What should your
  agents build?", and below the composer a live line such as "3 running · 2 need you".
  "N need you" opens the oldest waiting session. With nothing running, the line is absent.
- Background image and effects (dither, ASCII, halftone, scanlines) stay in Settings →
  Appearance and leave onboarding.
- Placeholder: new session "Describe a task for your agent…"; in a session "Reply to
  {agent}…".
- Send button: the flat amber plate with an Ink arrow when there is something to
  send. Stop and disabled states keep their meaning.
- New-session composer only: the installed agents as chips, the chosen one expanded with
  its model, one click to switch. It falls back to today's picker when space is tight.

Shipped (WP6):

- Canvas (`canvas_hero::heading`, `shell/canvas_summary.rs`): the colour mark (28 px;
  14 px to the headline), "What should your agents build?" (22 px / 28 px line,
  semibold, text colour), 18 px above the project and computer chips, which sit 28 px
  above the pill. Below the composer's slot, a 22 px line at 12 px: a 6 px Periwinkle
  dot and "N running" (muted), a faint "·", an Amber dot and "N need you" ("1 needs
  you"), 10 px apart. The counts are the sidebar's Running and Needs you groups over the
  rows its project filter lists; "need you" is a button (hover wash, focus ring, tooltip)
  that opens the session that has waited longest. No line when both are zero. The
  composer moves down by half the difference between what sits above and below it
  (`DockState::hero_shift`), so the group is what sits centred. When the window is short
  the mark goes first, then the headline (24 px of air kept beyond the titlebar band at
  both ends). The glows are unchanged: they show on Dark and Light at the §2 strengths,
  behind everything.
- Placeholder: "Describe a task for your agent…" on the canvas (and an unsent side
  chat), "Reply to {agent}…" in a session (the catalog's name, else the provider
  table's; the model chip's agent when the row has no config yet), "Reply to your
  agent…" otherwise. Question-panel placeholders are untouched.
- Send: the flat primary plate with an Ink arrow when Send has something to send (a
  step lighter on hover, darker while pressed; flat since 2026-11-12, see §1); a neutral
  9% wash with a muted arrow when the composer is empty or sending is blocked. Queue
  keeps its light disc, Stop its square. On themes without a brand plate (Night) the plate
  is the solid accent. The PR comment box's send uses the same disc.
- No agent chips beside the model chip (removed 2026-11-13): the model picker's rail
  lists every agent ready on the target computer, so choosing one lives there alone.
- Onboarding's "Make it yours" no longer offers the background image and effect; the
  welcome and closing buttons use the primary plate.
- The titlebar activity hairline (any visible session working) takes `busy`.
- The Cloud boot card shows the working wings instead of its dot-matrix cloud.

Left out: the web app's boot card and canvas were not changed here.

## 9. Sounds

Six new sounds in one family, the same file names, format, length and loudness as today.

## 10. Other surfaces

`site/`, `apps/web`, `apps/ios` and `apps/android` take the same tokens. The site's violet
goes. Site screenshots are regenerated from the fixtures at the end.

## 11. Work packages

| # | Package | Sections |
| --- | --- | --- |
| WP0 | capture harness and baseline screenshots | — |
| WP1 | palette, surface default, accent roles | 2 |
| WP2 | typefaces | 3 |
| WP3 | icons | 4 |
| WP4 | wing spinner, splash, colour mark | 6, 7 |
| WP5 | sounds | 9 |
| WP6 | canvas and composer | 8 |
| WP7 | shape | 5 |
| WP8 | site, web and mobile tokens; site screenshots | 10 |

Rules that apply to all of them:

- New behaviour goes in new modules. Keep edits to the large shared files small
  ([AGENTS.md](../../AGENTS.md)).
- Every UI change is looked at in a fixture capture, in dark and light.
- Words follow the UI vocabulary: session, agent, computer, sentence case, ’ not '.
