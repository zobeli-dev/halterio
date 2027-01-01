# Releasing

Releases are built in two places. GitHub Actions builds Linux and Windows on a tag push
(`.github/workflows/release.yml`). The macOS dmg is built locally, on the Mac that holds
the signing keys. `scripts/publish-release.sh` then brings the builds together and
publishes them.

macOS builds are signed with a Developer ID and notarized from 0.5.1 on
([macOS signing](#macos-signing)). Windows builds are unsigned: the Azure Artifact
Signing setup was removed before it could sign anything ([Windows signing](#windows-signing)).
Every release's manifest is signed with an offline Ed25519 key, and nothing installs or
updates without that signature ([Release signing](#release-signing)).

## Where releases go

- **GitHub Release** `v<version>`: every artifact plus `manifest.json`. Nothing installs or
  updates from it.
- **R2 bucket `halterio-releases`**, served without sign-in at
  `https://api.halterio.com/releases/*`. The updater (`crates/update`, also behind the
  Windows installer's update feed, WSL engine installs and `ApplyUpdate`), `install.sh` and
  Cloud computers read `manifest.json` (version + sha256 per artifact) and its signature
  `manifest.json.sig` from there; `manifest-<version>.json` (+ `.sig`) stays for WSL.
  `latest.txt` is still written for older apps and the website's download links; nothing
  current installs from it.

## Steps

1. On a branch, set `[workspace.package] version` in `Cargo.toml`, run `cargo check` so
   `Cargo.lock` follows, and add a `## <version>` section to `CHANGELOG.md`. The
   section becomes the release notes. Merge it.
   Open every top-level bullet with a bold lead that is a sentence of its own
   (`- **Cloud in two clicks.** Pick Cloud…`): the app's what's-new dialog shows the lead
   and the first sentence after it, and `cargo test -p halterio-ui whats_new` fails otherwise.
   Before tagging, check the performance budget on the merge commit's macOS release
   build (unlocked Mac, display awake, about 20 minutes plus the soak):
   ```bash
   cargo build --release --locked -p halterio
   cargo build --profile release-tests -p halterio-ui --features resource-profile --example frame-bench
   FRAME_BENCH=target/release-tests/examples/frame-bench PERF_SOAK_MINUTES=480 PERF_BUDGET_STRICT=1 \
     node scripts/perf-budget.mjs target/release /tmp/halterio-budget-<version>
   ```
   A breach blocks the release unless the release notes say what the budget was spent on
   ([performance-budget.md](../performance-budget.md)).
2. Tag the merge commit and push the tag:
   ```bash
   git checkout main && git pull
   git tag v0.2.0 && git push origin v0.2.0
   ```
3. Wait for the `release` run on the tag to succeed (Linux x86_64/aarch64, the Linux
   engine for WSL on Ubuntu 22.04, Windows):
   `gh run watch $(gh run list --workflow release.yml --branch v0.2.0 --limit 1 --json databaseId --jq '.[0].databaseId')`.
4. With the tag checked out and a clean tree, publish:
   ```bash
   git checkout v0.2.0
   scripts/publish-release.sh --dry-run   # downloads CI builds, builds macOS, writes the manifest
   scripts/publish-release.sh             # GitHub Release + R2 upload
   ```
   The script signs the manifests with the release key from the login Keychain (macOS
   asks to allow `security` the first time; the dry run signs too, so it checks that),
   uploads every artifact first, then each signature and its manifest, and `latest.txt`
   last, so no client sees a version before its checksums. Then it deploys the web app
   from the tag (below) and rebuilds the Cloud base image (below).
5. If `edge/src/install.sh` changed, redeploy the edge (`cd edge && npx wrangler deploy`).
   The edge serves that file. Release uploads use an R2 token that only this Mac holds;
   the CI deploy token has no R2 write (`.github/workflows/deploy.yml`).
6. Raise the oldest release the installers take: set `RELEASE_MIN_VERSION` in
   `edge/src/release-keys.ts`, and its copy `release_min` in `edge/src/install.sh`, to the
   version just published, merge that and redeploy the edge. Without it, someone who can write
   to the release bucket could keep handing new installs an older signed release. A test fails
   when the number is more than one release behind.

A manual `release` run (`gh workflow run release.yml -f macos=true`) also builds the
macOS dmg in CI, for when a local build isn't possible.

## Release signing

Every release's `manifest.json` (and `manifest-<version>.json`) is signed with an Ed25519
key that never leaves the release Mac: not CI, not Cloudflare. The app pins its public
half (`crates/update/src/signing.rs`), and so do `install.sh` and the Cloud install
scripts (`edge/src/release-keys.ts`) and the website's checksum list (`site/checksums.ts`);
tests keep the copies equal. Whoever can write to the R2 bucket or deploy the edge can
still stop updates, but can't make any of them install something the key didn't sign.

- **The key.** A PKCS#8 PEM in the release Mac's login Keychain, generic password,
  service `halterio-release-signing`, account `release`. Public key (raw, base64):
  `Rf1yCuY7pbjpwdhfz5xSWAvlCAh6Rn1u0G9wk+MB0bw=`. Keep an offline backup of the private
  key (an encrypted disk or a password manager).
- **The backup key.** A second key, `YC/k+nmGrenOJz1bhClfUspr48hU7FuFN2EIXaqtCGI=`, is pinned beside it
  everywhere (the app, `edge/src/release-keys.ts`, `install.sh`, the site). Its private
  half is kept offline only, never on the release Mac. If the release key is lost, sign
  with the backup: every install that pins both still updates, and the next release pins
  a new pair.
- **Signing.** `scripts/sign-release-manifest.sh <manifest>…` (run by
  `publish-release.sh`) signs with OpenSSL 3 (`/opt/homebrew/bin/openssl pkeyutl -sign
  -rawin`), writes `<manifest>.sig` (one base64 signature per line), checks it against
  the pinned key, and refuses a key that isn't pinned. To try it without the real key:
  `RELEASE_SIGNING_KEY_FILE=<throwaway.pem> ALLOW_UNPINNED_KEY=1`.
- **What clients check.** The app (updates, WSL engines, `ApplyUpdate`) refuses a
  manifest without a valid signature, a file without a signed sha256, a version that
  isn't newer than its own, and an `http://` feed in release builds; on macOS the new
  `Halterio.app` must also pass `codesign --verify --deep --strict` against Halterio's
  Developer ID (Team ID `57CBXS5P39`) before it runs or replaces anything. Every
  release build checks; only debug builds, or a local release build compiled with
  `HALTERIO_UNSIGNED_BUILD=1`, skip it (decided at build time, never from the running
  copy's own signature). `install.sh` and Cloud computers check the
  signature and the tarball's sha256 with `openssl` (3.0 or newer).
- **Rotating the key.** Add the new public key next to the old one in the places above
  and ship a release signed by the old key. From then on sign with both: run
  `sign-release-manifest.sh` once per key (`RELEASE_SIGNING_KEY_FILE` for the second) and
  join the two `.sig` files line by line before the upload (`publish-release.sh` signs
  with one key). Drop the old key from the lists a release or two later.
- **The switch (the first release after 0.9.2).** Apps before this change never read the signature, so they keep
  updating from `manifest.json` as before, into a build that requires it. Builds from
  this change on refuse an unsigned manifest, so every release after it must be published
  with `publish-release.sh` (which signs). Publish the first signed release before
  deploying the edge with this change: the new edge's Cloud computer and session
  installers, and its `install.sh`, refuse to install until `manifest.json.sig` exists.
  The edge also serves `.sig` files as short-lived text; until it's deployed, the old edge
  caches them as immutable files for a day, which only matters from the second signed
  release on.
- **Back up both keys.** The primary key (`halterio-release-signing`) and the backup key
  (`halterio-release-signing-backup`) are both pinned. Keep both offline (for example in a
  password manager) and delete the backup from the release Mac's Keychain; losing both
  strands every install from the first signed release on.
- **The web app after the switch.** A production web server from this change refuses a
  `SESSION_SECRET` shorter than 32 bytes. Check the value in Railway before deploying it
  (`scripts/web/deploy.sh`), or the server won’t start.

- **The first release after 0.13.0 (PKCE, ended sign-ins).** Deploy the vault first, then
  publish the release (which deploys the web app), then deploy the edge. The new edge takes
  no sign-in without a PKCE verifier, and apps up to 0.13.0 send none: someone who is signed
  in stays signed in, but signing in anew needs the update. The new apps and web app work
  with the old edge too. Don't roll back the edge alone afterwards: the vault refuses GitHub
  grants that lost their `repoSig` on the way, for every Cloud computer that has sent one.
- **Two allowances for 0.13.0 end on 2027-02-28 by themselves.** Until that day the vault
  takes a repository without a signature from a computer that has never signed one
  (`UNSIGNED_REPOS_UNTIL` in `edge/vault/wrangler.jsonc`), and the edge lets a Cloud computer
  name up to 20 new repositories a day itself (`OPEN_COMPUTER_REPOS_UNTIL` in
  `edge/wrangler.jsonc`). After it, a Cloud computer or an app still on 0.13.0 gets no GitHub
  access until it updates. If the first release after 0.13.0 comes out less than a month
  before that day, move both dates (production and staging) and deploy the vault, then the
  edge. Later, remove both settings.
- **Two limits live in `edge/wrangler.jsonc`** (`ratelimits`): sign-in attempts and new
  workspaces, per address and minute. Their `namespace_id`s must be unique in the
  Cloudflare account.
- **Take away `?token=`** on the edge's WebSocket upgrades once no release up to 0.13.0 is in
  use: later ones send the token in a header.

## macOS signing

`scripts/package-macos.sh` (which `publish-release.sh` runs) signs every binary in
`Halterio.app` with the hardened runtime and a secure timestamp when `CODESIGN_IDENTITY`
is set, and the dmg, then notarizes and staples the app (before it goes into the updater
tarball) and the dmg when the three `NOTARY_*` variables are set too:

```bash
export CODESIGN_IDENTITY="Developer ID Application: <name> (57CBXS5P39)"   # security find-identity -v -p codesigning
export NOTARY_KEY_PATH=~/.appstoreconnect/private_keys/AuthKey_<key id>.p8
export NOTARY_KEY_ID=<key id> NOTARY_ISSUER_ID=<issuer id>
scripts/publish-release.sh
```

The certificate is in the login Keychain; the first `codesign` asks for Keychain access
(Always Allow). The API key is a team key made on 2026-11-12 (App Store Connect → Users and
Access → Integrations → App Store Connect API, where the issuer id is shown); Apple shows
its `.p8` only once, so it lives in `~/.appstoreconnect/private_keys/` on the release Mac.
Notarizing takes about 2 minutes for each of the app and the dmg. Without these variables the app is ad-hoc signed, as before 0.5.1.

- **Check it.** `codesign --verify --deep --strict Halterio.app`, `spctl -a -vv Halterio.app`
  and `spctl -a -vv -t open --context context:primary-signature <dmg>` (each `accepted`,
  `source=Notarized Developer ID`).
- **Runtime.** The hardened runtime's library validation only allows Apple's and our
  own libraries; every `dlopen` in the app loads a system framework, and ONNX Runtime is
  linked statically. A new dynamically loaded library has to be signed with the same team.
- **Permissions.** The first signed release has a new code identity, so macOS asks again
  for Screen Recording, Accessibility and the microphone after the update from 0.5.0.

## Windows signing

**Not in use.** The Azure Artifact Signing account, its service principal and the
`AZURE_*` secrets were deleted on 2026-11-12: Artifact Signing validates individuals only
in the US and Canada, and organizations only when they are registered companies. The
workflow code below stays and does nothing while `WINDOWS_SIGNING` is unset. Signing
again means recreating those resources or moving `scripts/windows-sign.ps1` to another
provider's signing service.

The `release` workflow's Windows job signs `halterio.exe` (before it goes into the zip, the
standalone updater exe and the installer), the Inno Setup installer and its uninstaller,
when the repository variable `WINDOWS_SIGNING` is `true`. Without it the build is unsigned,
as local builds always are.

- **Azure.** Subscription "Azure subscription 1" (pay as you go), resource group
  `rg-halterio-signing`, Artifact Signing account `halterio-signing` (Basic, East US,
  `https://eus.codesigning.azure.net/`), certificate profile `public-trust` (Public
  Trust). The profile needs a completed identity validation, done once in the Azure portal
  (account → Identity validations) by someone with the Artifact Signing Identity Verifier
  role.
- **Credentials.** The service principal `halterio-release-signing` has only the Artifact
  Signing Certificate Profile Signer role on that account. Its app id, tenant and client
  secret are the repository secrets `AZURE_CLIENT_ID`, `AZURE_TENANT_ID` and
  `AZURE_CLIENT_SECRET`. The secret was made on 2026-11-11 for two years; renew it before
  it expires with
  `az ad sp credential reset --id <AZURE_CLIENT_ID> --years 2` and set the new one with
  `gh secret set AZURE_CLIENT_SECRET`.
- **Scripts.** `scripts/windows-signing-client.ps1` fetches the pinned
  `Microsoft.ArtifactSigning.Client` (SignTool's dlib, checked by SHA-256) and writes the
  account metadata. `scripts/windows-sign.ps1 <file>…` signs with the newest Windows SDK
  SignTool and Microsoft's timestamp server, then fails unless Windows reports the
  signature `Valid`. The credentials go to the package step only, after a separate build
  step, so dependency build scripts never see them.
- **Check it.** `gh workflow run windows-sign-check.yml` signs a throwaway exe the same
  way in a couple of minutes, without building Halterio.
- **SmartScreen.** A signed download can still show a SmartScreen warning at first; it
  goes away as the certificate builds reputation. The certificate itself renews every few
  days inside Azure; nothing to do there.

## Web app

`publish-release.sh` deploys the web app at app.halterio.com from the release tag, after
the R2 upload, so it always matches the desktop app and edge of that release
([web-app.md](../design/web-app.md) §7). It runs `scripts/web/deploy.sh <tag>`, which
deploys a `git archive` of `apps/web` to the Railway service `halterio-app` (project
`halterio`) and waits for the build and `/healthz` (about 2 minutes). It needs the
`railway` CLI signed in; the script checks that before it publishes anything.
`SKIP_WEB_APP=1` leaves the step out. On its own:

```bash
scripts/web/deploy.sh v0.6.0     # a tag or any commit; no argument = origin/main
scripts/web/deploy.sh --check    # is app.halterio.com answering?
```

## Website

`publish-release.sh` doesn't deploy halterio.com. Deploy it by hand
([site/README.md](../../site/README.md#deploy)) after the release is out: it names the version
people download, and what that version does. In particular the text on Cloud (pricing, FAQ,
`llms.txt`) sends people to Settings → Cloud → Cloud provider, which 0.12.0 and older don't have,
and says Boat works. The first release with cloud providers follows the order in
[cloud-providers.md §9](../design/cloud-providers.md#9-rollout):

1. Boat's OAuth app is registered and its id and secret are on the vault.
2. The live check (§8) has passed for Boat on staging.
3. The vault and then the edge are deployed, with `BOAT_BASE_SHARE` set and
   `CLOUD_PROVIDERS` set to `"boat"`.
4. The desktop release is published, which deploys the web app too; `CLOUD_RETURN=1` is set on
   the `halterio-app` service.
5. The website, and then the phones.

When `privacy.html` changed since the last deploy, set its “In effect from” date and its `lastmod` in
`sitemap.xml` to the day it goes out. It goes out before the phone apps that do what it newly says.

A later provider needs its own live check before its name goes into `CLOUD_PROVIDERS`, and only
then on the website and in the changelog.

## Cloud base image

Every Cloud computer and sandbox at Boat starts from one saved snapshot, `halterio-base` (HC12,
[halterio-cloud.md](../design/halterio-cloud.md) section 5): the release's Linux binary and
`halterio.service`, enabled but never started, every harness at a pinned version, git, gh
and build tools, and no sign-ins. The other providers have no image: their machines run the
installer.

The snapshot is on Halterio's own Boat account and the machines are on other people's, so they
start from its **share code**. Make it once:

```bash
boat snapshot share halterio-base     # prints bsh_…, once
```

and give it to the edge: `cd edge && npx wrangler secret put BOAT_BASE_SHARE` (`--env staging` for
staging). Saving the snapshot again under the same name keeps the code, so a release needs no new
code and no edge deploy. Anyone with the code can
start a machine from the image, on their own account; it holds nothing private, and must stay so.
When the code is unset, or Boat refuses it, a machine starts from Boat's plain image and installs
the release, about a minute slower.

`publish-release.sh` rebuilds it as its last step, from the release it just uploaded. On
its own (a failed step, or new harness pins between releases):

```bash
scripts/build-base-image.sh 0.5.0                             # replaces halterio-base
scripts/build-base-image.sh 0.5.0 --name halterio-base-test   # a test image beside it
```

It needs the `boat` CLI signed in to the Boat account that owns the shared snapshot (the
Zobeli org), and takes about 6 minutes: it creates a builder with none of the account's
secrets (`--no-env`), runs `scripts/base-image/provision.sh` and `scrub.sh` there, stops it, saves it
under the name (which replaces the old snapshot, so one is kept), and deletes the
builder. `SKIP_BASE_IMAGE=1 scripts/publish-release.sh` leaves it out.

- **The release.** Installed by the edge's own Cloud computer installer in image mode
  (`computerImageCommand` in `edge/src/cloud/computer-script.ts`), so a machine has the
  same layout and a byte-identical unit to what the edge writes. At first boot systemd
  starts the engine, which makes its own device id; the edge's install then finds the
  unit unchanged and turns on Direct Link, which makes its keys.
- **Harness pins** are at the top of `scripts/base-image/provision.sh`; bump them there.
  Antigravity is the archive the release itself pins: a throwaway engine with its own data
  dir installs it, lists every harness, and is deleted with its identity.
- **Checks.** The build fails if a pin doesn't match the installed version, a harness
  isn't installed, `~/.halterio` holds more than the release and adapters, the unit
  runs, or any credential file, `gh` login or git identity is there. It clears installer
  caches, shell histories and the journal. `/etc/halterio-base.json` on every machine
  says what it was built from.
- **Boat's own token** for the builder is taken off as the last thing before it is stopped
  (`scripts/base-image/scrub.sh`). Boat puts one on every machine, also with `--no-env`: in
  `~/.ascii/host-token` and in plain text in `~/.bashrc`, which Grok's installer copies. The build
  then looks at the builder, and at its stopped disk, for the token and for every file of
  `HOME_CREDENTIALS` (`crates/harness/src/sandbox.rs`), and saves nothing if one is there. A machine
  made from the image gets a token of its own.
- **Never** build it from a signed-in machine (such as a Claude worker's source), its
  snapshots or share codes: every person's Cloud computer would share that login.
- **Order.** Save the snapshot, then share it, then set `BOAT_BASE_SHARE` on the edge.
  Deleting the snapshot or its share breaks no computer that exists; new ones install the
  release instead.
- **Cloud needs all of it.** A Cloud chat works only when the edge, the vault and the
  computer's engine are all on the release: deploy the vault and then the edge
  (`cd edge/vault && npx wrangler deploy`, `cd edge && npx wrangler deploy`), and a running
  computer moves on at its next start or on Update. An engine older than the edge still
  runs chats without a project; with one it answers that the computer has to be restarted.
### The dev image

`halterio-dev` is the same image with Halterio built from `main` in place of a release,
for trying unreleased code on real Cloud computers:

```bash
scripts/build-dev-image.sh                   # origin/main → halterio-dev
scripts/build-dev-image.sh --ref my-branch   # another ref
```

It packs the ref, builds and packages it on a Boat
machine (a dev-speed release build, no LTO), then runs `build-base-image.sh --tarball`
with the result. It takes about 20 minutes and never touches `halterio-base`.

A machine made from it keeps its build. The package goes to `/opt/halterio`, outside
`~/.halterio/app`, and the edge's installer uses a `halterio` it didn't install as it is:
neither a start nor Update moves the machine to `releases/latest.txt`. To move on, rebuild
the image and make a new machine. `/etc/halterio-base.json` has the ref and commit in
`build`. An edge uses it when its `BOAT_BASE_SHARE` is this image's share code
(`boat snapshot share halterio-dev`); production stays on `halterio-base`.

