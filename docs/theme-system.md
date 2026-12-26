# Theme system

Halterio themes are complete, source-neutral `ThemeVariant` values owned by the
`halterio-theme` crate. Runtime components consume only Halterio semantic roles. VS
Code workbench ids and TextMate selectors stop at the source compiler.

## Runtime model

- `ThemeFamily` groups related variants.
- `ThemeVariant` is one completely resolved light or dark palette.
- `ThemeSelection` stores independent light and dark variant ids.
- `AccentSelection::ThemeDefault` preserves the variant's authored accent.
- `AccentSelection::Preset` derives a contrast-checked interaction overlay.
- Every variant records a recommended `SurfaceTreatment`: Halterio Dark and
  Light recommend opaque surfaces (a work surface read for hours; the sidebar
  gradient and content planes are authored as solid colours), Graphite keeps
  the old frost, and VS Code-derived themes recommend opaque surfaces
  because that is what their authors targeted. The `Frosted` preference still
  frosts any of them.
- `SurfacePreference` is a separate device-local choice: `Theme default`,
  `Frosted`, or `Opaque`. It does not change appearance, theme, or accent
  selection.
- Terminal background, foreground, selection and ANSI16 colors belong to the
  variant instead of the terminal renderer.

Accent overlays affect controls, focus, selections, caret, activity and the
three-tone glyph. They do not recolor syntax, terminal ANSI, status, or diff
semantics. A variant that authors its running status (Halterio, Graphite) keeps
activity and the glyph on that tone under any accent preset; see "Accent
discipline" below.

Surface preference affects only surface composition. Theme default preserves
the variant's recommendation; either override remains active while users move
between built-in, imported, and linked themes. Forced frost derives window,
floating, input, card, and hover tints from the variant's mapped shell roles
instead of fixed Halterio greys. Its window tint becomes denser when necessary to
keep primary text at 4.5:1 and muted text at 3:1 against the adverse desktop
luminance. Floating overlays, settings cards, and inputs run the same
composited-background check independently; a delicate palette can therefore
receive a thicker material on one surface without disabling frost everywhere.

macOS and Windows can frost the main window (native vibrancy and Acrylic,
respectively). Linux keeps the main window opaque because compositor blur is
not guaranteed. Supported floating surfaces can frost on macOS, Linux, and
Windows using their in-app renderers. Windows uses the bounded Direct3D
`BackdropBlur` implementation; native window Acrylic remains independent.
The preference remains portable even where a particular surface cannot honor blur.

The built-in registry contains 34 variants across 21 families:

- Halterio Light and Dark (the default; "Wings", from the app icon)
- Graphite and Graphite Light (the first charcoal pair, with the
  amber accent)
- Halterio Night and Night Light
- VS Code Light+ and Dark+
- Catppuccin Latte and Mocha
- Tokyo Night Light and Tokyo Night
- Dracula
- GitHub Light and Dark
- Ayu Light, Dark, and Mirage
- Gruvbox Light and Dark
- Rosé Pine Dawn and Moon
- Nord
- One Dark Pro
- Atom One Dark
- Night Owl and Night Owl Light
- Winter is Coming Dark Blue and Light
- Palenight
- SynthWave '84
- Shades of Purple
- Cobalt2
- Andromeda

Every bundled variant records source URL, exact upstream revision, license, and
a SHA-256 hash of the resolved curated definition.

Appearance settings keep light and dark choices in ordinary settings rows.
Each row opens a palette-preview menu, which allows the catalog to grow without
turning the page into a grid of bespoke buttons. Accent remains a compact
right-aligned swatch control; its three-tone first swatch means “Theme default.”
Glass is an adjacent conventional settings row with a compact
`Theme default` / `Frosted` / `Opaque` selector.

## Shell roles

The redesigned sidebar and shell ([design/sidebar-redesign.md](design/sidebar-redesign.md)
§4) paint from a second set of roles: sidebar gradient stops, nav and selected-row
fills, status (running, needs you, failed), row diff stats, usage meter bands, the
usage dock, count badges, and the new-thread canvas with two optional glows.

A variant authors any of them in `shellRoles` (`ShellRoleOverrides`). Every role it
leaves out is derived from its other roles by `ThemeVariant::resolved_shell_roles`:
the sidebar uses `shell`, fills are white (dark) or black (light) washes, statuses and
meters use `warning` / `danger` / `success` and the accent, the dock uses `overlay`,
the canvas uses `background`, and there are no glows. Imported VS Code themes and
older library entries carry no `shellRoles`, so they get the derived set; an empty
set is not serialized, which keeps existing asset hashes stable. The UI resolves
them into `Theme::shell` (`ShellPaint`).

Halterio Dark and Light author them from the app icon
([design/halterio-identity.md](design/halterio-identity.md) §2): Dark is a
Dracula-like gray whose sidebar is a quiet step darker than the content, Light's
sidebar carries the icon's indigo tint, running is periwinkle, "Needs you" is amber,
and the canvas has a faint gold bloom (top right) and a periwinkle bloom (bottom).
Halterio Night (navy gradient, lime accent, two canvas glows) authors its own and is
opt-in: it is the dark blue choice, and Graphite the near-black one. Graphite
authors only the accent-discipline roles and keeps the old sidebar.

### Accent discipline

Shell roles also carry the roles that decide where the accent appears outside
actions. Each falls back to the accent, so imported themes behave as before:

| Role | Fallback | Halterio, Graphite |
| --- | --- | --- |
| `statusRunning` (busy, running pill, working glyph) | accent | periwinkle / deep indigo |
| `statusAttention` ("Needs you") | warning | amber |
| `codeText`, `codeWash` (inline code) | accent, accent wash | text on a neutral wash |
| `proseMarker` (list bullets, numbers, quote rail) | accent | muted text |
| `plate`, `plateOn` (primary action) | accent strong, on-accent | flat amber `#FF9F23`, Ink |

In the UI, `theme::identity` routes these into `Theme::busy`, `glyph`, `code_text`
and `code_wash`; prose markers read `theme.shell.prose_marker`. The primary-action
plate is `Theme::primary_plate()` (one flat fill, never a gradient) with
`Theme::on_primary_plate()` on top, and `primary_plate_hover()` / `primary_plate_pressed()`
a step lighter and darker; `Theme::has_brand_plate()` says whether the theme authors its
own plate. `popover::btn_primary` and the settings `ActionTone::Solid` paint it where
the theme has one and keep their solid plate otherwise.

`Theme::dark()` / `Theme::light()` resolve the shipped `halterio-dark` /
`halterio-light` variants through the same path as a user's selection, so the
hand-authored token base in `theme.rs` only supplies what a variant does not define
(fonts, syntax fallbacks).

## VS Code import

The importer supports JSONC, trailing commas,
`include` inheritance, inline or external token rules, TextMate plist files,
workbench colors, semantic token colors, and terminal ANSI colors.

Appearance settings accept a single theme file, an extension `package.json`, or
an extension folder. Packages are detected from `contributes.themes`; variants
are classified by `uiTheme`, an explicit theme `type`, or the resolved editor
background. Each package variant compiles independently so a broken variant is
reported without hiding valid siblings. Users can select all or individual
variants, preview representative workbench/code/terminal/diff roles, and open
the optional mapping review.

The importer records `Opaque` as the variant's recommended surface treatment
and reports that inference. This preserves the source palette by default while
still allowing the independent Halterio surface preference to force frost.

After source mapping, a deterministic hardening pass checks Halterio's shared
roles across every solid surface where they are painted. It keeps VS Code's
semantic distinctions (`foreground`, `descriptionForeground`,
`editor.foreground`, and component-specific foregrounds), promotes a stronger
related source role when the preferred one cannot carry the Halterio role, and
only then adjusts the original color toward a contrast-safe anchor. Primary,
muted, button, terminal, focus/status, and interaction roles are covered.
Foundational surfaces with alpha are flattened against the resolved theme
background so an opaque import cannot accidentally expose the desktop. Syntax,
terminal ANSI, diff, warning, error, and success identity remain theme-owned;
their unresolved quality findings stay visible in the report.

The custom library has four source forms:

- `ImportedSnapshot` persists a self-contained compiled copy.
- `LinkedFile` follows one source theme file.
- `LinkedPackage` follows a VS Code extension package.
- `EditableFile` follows a native resolved-family JSON file created by
  “Duplicate as editable”.

Linked and editable sources reload explicitly. A failed reload or validation
stores a quiet warning and continues using the last successfully compiled
family. All four forms resolve to the same `ThemeFamily` model as built-ins, so
runtime components remain unaware of VS Code tokens. Library mutations are
activated only after the updated library is persisted successfully. The library is stored in
`{data_dir}/theme-library.json` and is loaded before the first palette is
installed.

The `halterio-theme-import` development tool exposes the same single-file adapter
for built-in curation:

Example:

```bash
cargo run -p halterio-theme --bin halterio-theme-import -- \
  --input /path/to/theme.json \
  --output /tmp/theme.halterio.json \
  --report /tmp/theme.report.json \
  --id example-dark \
  --family-id example \
  --name "Example Dark" \
  --appearance dark \
  --source-url https://github.com/example/theme \
  --revision 0123456789abcdef \
  --license MIT
```

The report records every source mapping, hardening adjustment, fallback,
unsupported font style, invalid color, validation result, and accent candidate
without truncating the advanced mapping review. Structural errors such as
duplicate ids or incomplete provenance block installation. Contrast findings
remain reviewable because compiled imports and runtime native-theme resolution
apply deterministic safeguards rather than rejecting an otherwise valid
source. Halterio does not fetch or execute VSIX packages at runtime; custom
sources are local files and folders compiled into resolved data.

## Acceptance and visual QA

`ThemeRegistry::validate` checks unique ids, provenance, text contrast,
interaction contrast, on-accent contrast, and terminal foreground contrast.
Issues are classified as structural or contrast so callers cannot accidentally
treat a repairable quality finding as corrupt data. Tests also exercise every
preset against both appearances and adverse frosted backdrops.

Before adding or updating a bundled variant, review both appearances where
available across every `VisualFixture` scene:

1. Sidebar
2. Transcript Markdown
3. Transcript code
4. Composer
5. Picker/popover
6. Appearance settings
7. Diff
8. Terminal
9. Empty state
10. Dialog

Review normal, hover, active, focused, selected, disabled, working, warning,
error, and success states. Importer reports and automated contrast checks are
gates, not substitutes for this visual pass.
