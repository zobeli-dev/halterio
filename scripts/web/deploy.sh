#!/usr/bin/env bash
# Deploy the web app (apps/web) to app.halterio.com: Railway project `halterio`,
# service `halterio-app`, environment `production` (docs/design/web-app.md §7).
#
#   scripts/web/deploy.sh             # origin/main
#   scripts/web/deploy.sh v0.6.0      # a tag, or any commit
#   scripts/web/deploy.sh --check     # only check that app.halterio.com answers
#
# `scripts/publish-release.sh` runs it with the release tag, so every release ships the
# web app built from the same commit as the desktop app and the edge it talks to.
#
# It deploys a `git archive` of apps/web at that ref, never a working tree (other
# sessions may have changed it), and waits for Railway's build to finish. The service's
# variables (SITE_URL, SESSION_SECRET) live in Railway, not here. Build and healthcheck
# settings are in apps/web/railway.json.
#
# Needs: the railway CLI signed in to the account that owns the project (`railway whoami`).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PROJECT="${HALTERIO_APP_RAILWAY_PROJECT:-1511a0f4-2951-4398-85a7-be4c636cb1f2}"   # halterio
SERVICE="${HALTERIO_APP_RAILWAY_SERVICE:-852f8869-2d4c-4c3b-acb5-fcf40bb9a167}"   # halterio-app
ENVIRONMENT="${HALTERIO_APP_RAILWAY_ENVIRONMENT:-production}"
# Railway's own domain answers even before (or without) the custom domain's DNS.
URLS=("https://app.halterio.com" "https://halterio-app-production-fe922897.up.railway.app")

die() { echo "web deploy: $*" >&2; exit 1; }

# The first URL whose /healthz answers 200, retried for up to a minute.
check() {
  local i url
  for i in $(seq 1 12); do
    for url in "${URLS[@]}"; do
      if [[ "$(curl -fsS -o /dev/null -w '%{http_code}' --max-time 10 "$url/healthz" 2>/dev/null)" == 200 ]]; then
        echo "web deploy: $url/healthz answers 200" >&2
        return 0
      fi
    done
    sleep 5
  done
  return 1
}

if [[ "${1:-}" == "--check" ]]; then
  check || die "no answer from ${URLS[*]}"
  exit 0
fi

command -v railway >/dev/null || die "the railway CLI is not installed"
railway whoami >/dev/null 2>&1 || die "the railway CLI is not signed in (railway login)"

REF="${1:-origin/main}"
[[ "$REF" == origin/* ]] && git -C "$ROOT" fetch -q origin
COMMIT="$(git -C "$ROOT" rev-parse --verify --quiet "$REF^{commit}")" || die "unknown ref: $REF"
SHORT="$(git -C "$ROOT" rev-parse --short "$COMMIT")"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/halterio-web-deploy.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
git -C "$ROOT" archive "$COMMIT" apps/web | tar -x -C "$WORK"
[[ -f "$WORK/apps/web/Dockerfile" && -f "$WORK/apps/web/railway.json" ]] || die "$REF has no apps/web/Dockerfile or railway.json"

echo "web deploy: $REF ($SHORT) to $ENVIRONMENT/halterio-app" >&2
# --ci streams the build and returns when the deployment has finished: 0 = deployed.
(cd "$WORK/apps/web" && railway up --ci --project "$PROJECT" --environment "$ENVIRONMENT" --service "$SERVICE" \
  --message "Web app $REF ($SHORT)") || die "the Railway deployment of $REF failed (railway logs --service $SERVICE)"

check || die "deployed $REF, but /healthz does not answer"
