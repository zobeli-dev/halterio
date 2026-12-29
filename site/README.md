# halterio.com

The landing page for Halterio. Static HTML, CSS and a little JavaScript, served by a
small Bun server (`server.ts`).

```sh
bun run dev          # http://localhost:3000, no caching
bun run start        # production
```

| Path | What |
| --- | --- |
| `public/` | the site: `index.html`, `styles.css` (shared by every page), `app.js`, images, fonts, `robots.txt`, `sitemap.xml` |
| `public/pricing.html`, `download.html`, `agents.html`, `faq.html` | the inner pages, served at `/pricing` and so on (`server.ts` redirects `.html` and trailing slashes to the bare path). Each has its own title, description, canonical, Open Graph card and schema.org graph, and is in `sitemap.xml`. They share the landing's `styles.css` and add `pages.css`: the page head (the dot field), who bills you for what, steps, agent cards, the account and the 404 |
| `public/llms.txt` | Halterio in plain language for AI agents and crawlers: what it is, the problem, the benefits, facts for quoting. Keep it in step with the page |
| direction | The gold butterfly from the app icon opens the page beside the headline. A dark neutral backdrop keeps the app window distinct. The main action uses the app’s flat amber. |
| `public/home.css`, `public/live.js` | The landing page and its sample inbox. Ten local sessions work, ask questions and respond to clicks. The demo replies automatically when left running. It starts paused under reduced motion. Without JavaScript the page shows `img/app-busy-wings-dark.webp`. |
| `public/flight.js`, `public/flight-particles.js` | The hero butterfly folds its wings in WebGL 2. A button pauses and resumes the motion. Drawing stops out of view. Reduced motion, data saving and browsers without WebGL 2 keep the WebP artwork. |
| `scripts/flight.html` | Draws the still artwork from the same particle positions as the animation. See Screenshots below. |
| `public/flock.js`, `public/vendor/` | Ten pairs of wings above Download beat in time with the app’s working wings and rise on hover or focus. The site fetches three.js when the closing section approaches the viewport. Reduced motion, data saving and browsers without WebGL get the CSS wings. `scripts/vendor-three.sh` builds the pinned three.js bundle. |
| the web app | the nav, the hero ("Try live demo"), the Everywhere section and the footer link to `https://app.halterio.com/` (`apps/web`), and its demo at `/?demo=1`. The app's sign-in screen links back here. `img/web-app-session.webp` is the demo at 1280 × 800 @2x (`?demo=1&demoSpeed=0`, the "Fix flaky relay reconnect test" session); `img/web-app-session-1280.webp` is the same at 1280 wide for the `srcset` (`cwebp -q 85 -m 6 -resize 1280 800`), so replace both |
| `public/img/` | The landing page uses the two wing illustrations, the desktop screenshot fallback and the web app screenshot at two sizes. The other nine screenshots are from earlier versions. |
| `public/fonts/` | Hanken Grotesk (400, 500, 600) and JetBrains Mono NL (400) as woff2, converted from `crates/ui/assets/fonts` with fontTools (`TTFont(path).flavor = "woff2"`, needs `brotli`); JetBrains Mono is subset to Latin-1, general punctuation and the arrows and symbols the pages draw (`JetBrainsMonoNL-Regular-Latin.woff2`, 17 KB from 70: `pyftsubset … --unicodes="U+0000-00FF,U+0131,U+0152-0153,U+02C6,U+02DA,U+02DC,U+2000-206F,U+20AC,U+2122,U+2190-21FF,U+2212,U+2318,U+FFFD" --layout-features='*' --flavor=woff2`; add a range if a page starts using a symbol outside it), and Doto (the Latin subset of the variable font, from Google Fonts) for the figures drawn in dots; their OFL licences in `public/fonts/licenses/` |
| `og/og.html`, `og/og-wings.html` | the Open Graph cards; render them at 1200×630 with headless Chrome into `public/og.png` and `public/og-wings.jpg` (JPEG, quality 90; open the file with `--allow-file-access-from-files` so the fonts load). `og.html` loads fonts from `http://localhost:3010`, so serve it from that origin (`/og/og.html` beside `public/`), or its fonts fall back. `public/og-beta.jpg` is the previous card, kept because released builds of the web app still point at it |
| `account.ts` | sign-in: `/auth/*` (WorkOS AuthKit through the edge's `/auth/exchange`), `/api/account`, `/api/workspace`. Tokens live only in an encrypted HttpOnly cookie |
| `delete-account.ts` | `/api/delete-account`: deleting the account at the edge, with a sign-in made just for it (`docs/design/account-deletion.md`) |
| `public/account.html`, `account.js` | the account page: sign in and pick the workspace. Signed out it is one sign-in card; signed in, who you are, sync, and where to connect a cloud provider (the app or the web app; this site never sees that credential) |
| `public/delete-account.html`, `delete-account.js` | `/delete-account`, which every app links to: what goes and what stays, what happens to each Cloud machine, the last question, and how far it is. Where the edge doesn't delete accounts (`ACCOUNT_DELETION` isn't `on`), it asks people to write to support |
| `test/` | `bun test`: signing in and deleting the account against `fake-edge.ts` (a fake edge and AuthKit), static serving, checksums, and `free.test.ts`: Halterio is free, so it fails when a price, a credit or a plan of Halterio's comes back on any page, in `llms.txt` or in the structured data |
| `server.ts` | static files with gzip, ETags, long cache for immutable assets, security headers, canonical-host redirect, `/healthz`, and the `/download/*` and `/install.sh` redirects to the release edge |
| `Dockerfile` | the Railway deployment |
| `railway.json` | Railway build and deploy settings: the Dockerfile, healthcheck `/healthz`, restart on failure |

## Deploy

The site runs on Railway as the `halterio-landing` service of the `halterio` project
(region EU West), next to the web app's `halterio-app`, with these variables:

| Variable | Value |
| --- | --- |
| `CANONICAL_HOST` | `halterio.com` (`www.` redirects to it; any other host is served with `X-Robots-Tag: noindex`) |
| `NODE_ENV` | `production` |
| `EDGE` | the release edge, default `https://api.halterio.com`. `/download/{macos,windows,windows-zip,linux-x86_64,linux-arm64}` redirect (302) to `{EDGE}/releases/halterio-{version}-…`, with `{version}` from `{EDGE}/releases/latest.txt` (cached five minutes), and `/install.sh` to `{EDGE}/install.sh` |
| `SESSION_SECRET` | 32+ random bytes; encrypts the session cookie. Unset ⇒ sign-in is off and the account page says so |
| `ACCOUNT_EDGE` | the edge for sign-in (default: `EDGE`) |
| `WORKOS_CLIENT_ID` | that edge's AuthKit client (default: production's) |
| `SITE_URL` | this site's origin (default `https://halterio.com`); `{SITE_URL}/auth/callback` must be a redirect URI of the WorkOS client |

Deploy after the release whose version and features the pages describe, not before. The Cloud text
says Boat can be connected in the app: it goes out only once the edge offers Boat and the release
with the Cloud provider section is published
([releasing.md](../docs/guides/releasing.md#website)).

Deploy a clean copy of `main`, not a working tree (other sessions switch branches in the
shared checkout):

```sh
dir="$(mktemp -d)" && git archive origin/main site | tar -x -C "$dir"
cd "$dir/site" && railway up --ci --project 1511a0f4-2951-4398-85a7-be4c636cb1f2 --environment production --service halterio-landing   # project halterio
```

## Sign-in locally

Against the fake edge (no accounts):

```sh
PORT=4100 bun test/fake-edge.ts &
SESSION_SECRET=dev-secret-0123456789 ACCOUNT_EDGE=http://localhost:4100 WORKOS_API_BASE=http://localhost:4100 bun run dev
```

Against the staging edge (WorkOS staging). Needs `http://localhost:3000/auth/callback` as a redirect URI of the WorkOS staging client:

```sh
SESSION_SECRET=dev-secret-0123456789 ACCOUNT_EDGE=https://api-staging.halterio.com \
  WORKOS_CLIENT_ID=client_01M5VYE9FWA2S6P0382VX2AC3K bun run dev
```

## Screenshots

The landing site fixture captures desktop, tablet and phone layouts with the demo paused.
It also renders the source wings and the 1200×630 sharing card, captures the open and
folded wings and checks pause, resume and reduced motion. Run it from `site/` with
Chrome, Node and Playwright installed. For a separate Playwright install, point
`NODE_PATH` at its `node_modules` directory. The captures use local files only.

```sh
node ../crates/ui/examples/landing-site-fixture.cjs /tmp/halterio-landing-site
```

After changing `scripts/flight.html` or `public/flight-particles.js`, run the fixture,
export the illustration with `cwebp`, then rerun the fixture so the screenshots and card
use the new assets.

```sh
cwebp -q 85 -m 6 -sharp_yuv /tmp/halterio-landing-site/flight.png -o public/img/flight.webp
cwebp -resize 920 620 -q 88 -m 6 -sharp_yuv /tmp/halterio-landing-site/flight.png -o public/img/flight-920.webp
node ../crates/ui/examples/landing-site-fixture.cjs /tmp/halterio-landing-site
cp /tmp/halterio-landing-site/og-wings.jpg public/og-wings.jpg
```

The two product screenshots are `app-busy-wings-dark.webp` (the landing page’s
`noscript` fallback) and `web-app-session.webp` (the web app section, with a
1280-wide version beside it). The rest — `agent-usage`, `computer-use-calculator`, `design-canvas`,
`design-comment`, `design-page`, `design-tweaks`, `pull-request`, `shell-design` and
`simulators-iphone` — are leftovers from earlier versions of the pages.

```sh
cargo build -p halterio-ui --features "design-fixture,simulators-fixture,computer-use-fixture,pull-request-fixture,project-palette-fixture" \
  --example design-fixture --example simulators-fixture --example computer-use-fixture --example pull-request-fixture --example sidebar-fixture
target/debug/examples/design-fixture /tmp/design-captures
HALTERIO_SIMULATORS=list target/debug/examples/simulators-fixture --capture /tmp/sim-captures
target/debug/examples/pull-request-fixture /tmp/pr-captures zobeli-dev/halterio 11
```

The product window's busy shot (`img/app-busy-wings-dark.webp`) comes from its own fixture: five
projects, sessions in every attention group, a lead with helpers and the Design pane.

```sh
cargo build -p halterio-ui --features "design-fixture,project-palette-fixture" --example landing-shot-fixture
target/debug/examples/landing-shot-fixture /tmp/landing-shot      # HALTERIO_PALETTE_LIGHT=1 for light
magick /tmp/landing-shot/landing-shot-dark.png -resize 2208x1380 shot.png && cwebp -q 84 shot.png -o public/img/<new-name>.webp
```

Crop with ImageMagick and convert with `cwebp -q 80`. Keep `width`/`height` on every
`<img>` in sync with the file.
