#!/usr/bin/env python3
"""A stand-in for Halterio's edge, for trying the phone apps' sign-in by hand.

The dev edge (scripts/web/dev-rig.sh) has no WorkOS, so it can't play a
sign-in. This plays the whole of it, with nobody to sign in as: the browser
sheet goes to /auth/mobile/start, comes straight back through
/auth/cli/callback to halterio://auth/callback, and the app exchanges the
code. PKCE is checked the way WorkOS checks it, and refresh tokens are single
use, so a client that loses a rotated pair is signed out here too.

After sign-in the account has two computers (both offline: nothing runs
behind this), a Boat account connected, and room for Cloud computers that can be
added, started and stopped but never reached.

  scripts/mobile/fake-account-edge.py [--port 27940] [--workspaces 1] [--token-seconds 300]
                                      [--provider connected|none|needs-reconnect]
                                      [--warn-at 8] [--old-limits]

  iOS simulator:    launch the debug app with  -edgeURL http://127.0.0.1:27940
  Android emulator: adb reverse tcp:27940 tcp:27940, then the extra
                    edgeURL=http://127.0.0.1:27940

--workspaces 0 shows "Create your workspace"; 2 or more show the chooser.
--token-seconds 75 makes the app refresh on nearly every read (it refreshes a
minute early), which shows at once whether it keeps each rotated pair: relaunch
it and it must still be signed in.

--provider none starts with no cloud provider, which is how a new account is:
connect one with any key (one starting with "bad" is refused), or sign in at
Boat or Railway, whose pages are played here too. --provider needs-reconnect
starts with a Cloud computer at a Boat account that no longer lets Halterio in.

Cloud answers carry `use` (docs/design/cloud-providers.md section 5) and PUT
/cloud/{org}/use changes it. --warn-at 1 warns as soon as one Cloud computer
runs. --old-limits plays an edge from before that: no `use`, at most 4 computers.
Every request is logged to stderr.
"""

import argparse
import base64
import hashlib
import json
import secrets
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlparse

USER = {"id": "user_fake", "email": "dani@halterio-demo.dev", "firstName": "Dani", "lastName": "Demo"}
LOCK = threading.Lock()
CHALLENGES = {}  # code -> PKCE challenge
REFRESH = {}  # live refresh token -> True
ORGS = []  # {"organizationId", "name"}
COMPUTERS = []  # Cloud computers, as the edge lists them
CONNECTIONS = []  # cloud provider accounts, as the edge lists them
DEFAULTS = {}  # "computers" | "sandboxes" -> connection id
FLOWS = {}  # provider sign-ins under way: flow id -> {"provider", "state", "returnTo", "error"?}
COMPUTER_LIMIT = 4  # with --old-limits
USE = {"maxRunning": None, "warnAt": 8, "computerIdleMinutes": 30, "sandboxIdleMinutes": 15, "deleteStoppedDays": 7}
USE_BOUNDS = {"maxRunning": (1, 1000), "warnAt": (1, 1000), "computerIdleMinutes": (5, 1440), "sandboxIdleMinutes": (5, 1440), "deleteStoppedDays": (1, 365)}
OLD_LIMITS = False
TOKEN_SECONDS = 300  # an access token's life
NOW_MS = lambda: int(time.time() * 1000)  # noqa: E731

MACHINES = [
    {"id": "default", "vcpu": 4, "memoryGb": 8, "rate": 1, "price": "$0.036 an hour"},
    {"id": "large", "vcpu": 8, "memoryGb": 16, "rate": 1, "price": "$0.072 an hour"},
]
# What the edge offers under AUTH_MODE=dev (docs/design/cloud-providers.md §2).
# Prices, costs and links are only for looking at.
PROVIDERS = [
    {"id": "boat", "name": "Boat", "uses": ["computers", "sandboxes"], "connect": ["browser", "key"],
     "about": "Linux machines that sleep when idle.", "costNote": "From $20 a month at Boat.",
     "keyUrl": "https://boat.dev/dashboard?tab=api-keys", "keyPlaceholder": "boat_…",
     "billingUrl": "https://boat.dev/dashboard?tab=billing"},
    {"id": "sprites", "name": "Fly.io Sprites", "uses": ["computers", "sandboxes"], "connect": ["key"],
     "about": "Linux machines that sleep when idle, in the US East.",
     "keyUrl": "https://sprites.dev/account", "billingUrl": "https://sprites.dev/account"},
    {"id": "freestyle", "name": "Freestyle", "uses": ["computers", "sandboxes"], "connect": ["key"],
     "about": "Linux machines that sleep when idle.", "costNote": "Has a free tier.",
     "keyUrl": "https://dash.freestyle.sh", "billingUrl": "https://dash.freestyle.sh"},
    {"id": "railway", "name": "Railway", "uses": ["sandboxes"], "connect": ["browser", "key"],
     "about": "Machines for sandboxes.", "keyUrl": "https://railway.com/account/tokens",
     "billingUrl": "https://railway.com/account/billing"},
    {"id": "daytona", "name": "Daytona", "uses": ["sandboxes"], "connect": ["key"],
     "about": "Machines for sandboxes.", "keyUrl": "https://app.daytona.io/dashboard/keys",
     "billingUrl": "https://app.daytona.io/dashboard/billing"},
]


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def jwt(org=None) -> str:
    claims = {"sub": USER["id"], "exp": int(time.time()) + TOKEN_SECONDS, "jti": secrets.token_hex(4)}
    if org:
        claims["org_id"] = org
    header = b64url(json.dumps({"alg": "none"}).encode())
    return f"{header}.{b64url(json.dumps(claims).encode())}.fake"


def claims_of(token: str) -> dict:
    try:
        payload = token.split(".")[1]
        return json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
    except Exception:
        return {}


def tokens(org=None) -> dict:
    refresh = "rt_" + secrets.token_hex(12)
    REFRESH[refresh] = True
    return {"accessToken": jwt(org), "refreshToken": refresh}


def settle(computer: dict, state: str, after: float) -> None:
    def later():
        time.sleep(after)
        with LOCK:
            if computer in COMPUTERS:
                computer["state"] = state

    threading.Thread(target=later, daemon=True).start()


def provider_of(provider_id: str):
    return next((p for p in PROVIDERS if p["id"] == provider_id), None)


def connection_for(use: str):
    return next((c for c in CONNECTIONS if c["id"] == DEFAULTS.get(use)), None)


def connect(provider: dict, kind: str) -> None:
    """The same account again keeps its connection, as on the edge."""
    known = next((c for c in CONNECTIONS if c["provider"] == provider["id"]), None)
    if known:
        known.update(kind=kind, status="connected", connectedAt=NOW_MS())
        return
    CONNECTIONS.append({
        "id": "cx-" + secrets.token_hex(4), "provider": provider["id"], "account": USER["email"], "kind": kind,
        "status": "connected", "connectedAt": NOW_MS(), "machines": MACHINES,
    })
    for use in provider["uses"]:
        DEFAULTS.setdefault(use, CONNECTIONS[-1]["id"])


def providers_view() -> dict:
    connections = [
        {**c, "computers": sum(m.get("provider") == c["provider"] for m in COMPUTERS), "sandboxes": 0} for c in CONNECTIONS
    ]
    return {"providers": PROVIDERS, "connections": connections, "defaults": DEFAULTS}


def warning():
    """The edge's one sentence about what runs, from `warnAt` machines on."""
    running = [c for c in COMPUTERS if c["state"] in ("provisioning", "starting", "ready", "updating")]
    if USE["warnAt"] is None or len(running) < USE["warnAt"]:
        return len(running), None
    names = sorted({provider_of(c["provider"])["name"] for c in running})
    said = f"{len(running)} {'machine is' if len(running) == 1 else 'machines are'} running in your "
    if len(names) == 1:
        return len(running), said + f"{names[0]} account. {names[0]} bills you for each one."
    return len(running), said + f"{', '.join(names[:-1])} and {names[-1]} accounts. Each provider bills you for its own."


def use_view() -> dict:
    """`use` of a Cloud answer; nothing from an edge from before it."""
    if OLD_LIMITS:
        return {}
    running, said = warning()
    return {"use": {**USE, "running": running, **({"warning": said} if said else {})}}


def warned(answer: dict) -> dict:
    """A create's or a start's answer, with the warning when it leaves that many running."""
    said = None if OLD_LIMITS else warning()[1]
    return {**answer, **({"warning": said} if said else {})}


def refusal(connection):
    """Why a create or a start can't happen, as the edge answers it (402)."""
    if connection is None:
        return {"error": "provider_not_connected", "message": "Connect a cloud provider first. Cloud runs in your own account there."}
    if connection["status"] != "connected":
        name = provider_of(connection["provider"])["name"]
        return {"error": "provider_needs_reconnect", "message": f"{name} no longer lets Halterio in. Connect it again."}
    return None


def page(title: str, body: str) -> str:
    return (
        "<!doctype html><meta name=viewport content='width=device-width'>"
        "<body style='background:#0a0a0a;color:#ededed;font:15px system-ui;text-align:center;padding:3rem'>"
        f"<h1 style='font-size:1.05rem'>{title}</h1>{body}"
    )


class Edge(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        sys.stderr.write("edge: " + fmt % args + "\n")

    def send(self, status, body, content_type="application/json", headers=None):
        data = body if isinstance(body, bytes) else (body if isinstance(body, str) else json.dumps(body)).encode()
        self.send_response(status)
        self.send_header("content-type", content_type)
        self.send_header("content-length", str(len(data)))
        for key, value in (headers or {}).items():
            self.send_header(key, value)
        self.end_headers()
        self.wfile.write(data)

    def body(self) -> dict:
        length = int(self.headers.get("content-length") or 0)
        try:
            return json.loads(self.rfile.read(length) or b"{}")
        except Exception:
            return {}

    def bearer(self) -> dict:
        header = self.headers.get("authorization") or ""
        return claims_of(header[7:]) if header.lower().startswith("bearer ") else {}

    def do_GET(self):  # noqa: N802
        url = urlparse(self.path)
        query = {key: values[0] for key, values in parse_qs(url.query).items()}
        parts = [part for part in url.path.split("/") if part]
        if url.path == "/health":
            return self.send(200, {"ok": True, "auth": "workos"})
        if url.path == "/auth/mobile/start":
            state, challenge = query.get("state", ""), query.get("challenge", "")
            if len(state) < 16 or len(challenge) != 43:
                return self.send(400, {"error": "bad state or challenge"})
            code = "code_" + secrets.token_hex(8)
            with LOCK:
                CHALLENGES[code] = challenge
            # WorkOS would show its sign-in page here; this approves at once.
            back = "/auth/cli/callback?" + urlencode({"code": code, "state": "m." + state})
            return self.send(302, b"", headers={"location": back})
        if url.path == "/auth/cli/callback":
            state = query.get("state", "")
            link = "halterio://auth/callback?" + urlencode({"state": state[2:], "code": query.get("code", "")})
            body = (
                "<p>Going back to Halterio…</p>"
                f"<p><a id=back href=\"{link.replace('&', '&amp;')}\"><button>Open Halterio</button></a></p>"
                "<script>location.replace(document.getElementById('back').href)</script>"
            )
            return self.send(200, page("Signed in", body), "text/html; charset=utf-8")
        if parts[:1] == ["fake-provider"] and len(parts) == 2 and provider_of(parts[1]):
            # The provider's own consent page.
            back = f"/cloud/oauth/{parts[1]}/callback?state={query.get('state', '')}"
            body = f"<p>Halterio wants to make machines in your account.</p><p><a href='{back}&code=ok'>Allow</a> · <a href='{back}&error=access_denied'>Deny</a></p>"
            return self.send(200, page(provider_of(parts[1])["name"] + " (played by the fake edge)", body), "text/html; charset=utf-8")
        if parts[:2] == ["cloud", "oauth"] and parts[3:] == ["callback"]:
            return self.provider_callback(query, confirmed=False)
        if url.path == "/auth/orgs":
            if not self.bearer():
                return self.send(401, {"error": "invalid or missing bearer token"})
            with LOCK:
                return self.send(200, {"orgs": [{"id": "om_" + org["organizationId"], **org} for org in ORGS]})
        claims = self.bearer()
        if not claims:
            return self.send(401, {"error": "unauthenticated"})
        org = claims.get("org_id")
        if len(parts) >= 2 and parts[0] in ("registry", "cloud") and parts[1] != org:
            return self.send(403, {"error": "forbidden", "message": "Wrong organization."})
        if parts[:1] == ["registry"] and parts[2:] == ["rows"]:
            hour = 3600 * 1000
            rows = [
                {"kind": "devices", "id": "fake-studio", "seq": 1, "deleted": False, "clocks": {},
                 "fields": {"name": "Studio", "platform": "macos", "lastSeenAt": NOW_MS() - 2 * hour, "version": "0.6.0", "capabilities": []}},
                {"kind": "devices", "id": "fake-box", "seq": 2, "deleted": False, "clocks": {},
                 "fields": {"name": "build-box", "platform": "linux", "lastSeenAt": NOW_MS() - 26 * hour, "version": "0.6.0", "capabilities": []}},
            ]
            full = "since" not in query
            return self.send(200, {"seq": 2, "full": full, "gcFloor": 0, "rows": rows if full else [], "presence": {}})
        if parts[:1] == ["device"] and parts[2:] == ["status"]:
            return self.send(200, {"hostConnected": False, "hostSockets": 0})
        if parts[:1] == ["cloud"] and len(parts) == 2:
            with LOCK:
                connected = any(c["status"] == "connected" for c in CONNECTIONS)
                state = "connected" if connected else "needsReconnect" if CONNECTIONS else "none"
                return self.send(200, {"state": "ready", "available": bool(CONNECTIONS or COMPUTERS), "provider": state, **use_view()})
        if parts[:1] == ["cloud"] and parts[2:] == ["providers"]:
            with LOCK:
                return self.send(200, providers_view())
        if parts[:1] == ["cloud"] and parts[2:4] == ["providers", "flows"] and len(parts) == 5:
            with LOCK:
                flow = FLOWS.get(parts[4])
            if flow is None:
                return self.send(404, {"error": "not_found", "message": "This sign-in is over. Start again."})
            state = "connected" if flow.get("done") else "failed" if flow.get("error") else "pending"
            return self.send(200, {"state": state, **({"error": flow["error"]} if flow.get("error") else {})})
        if parts[:1] == ["cloud"] and parts[2:] in (["computers"], ["sandboxes"]):
            with LOCK:
                if not CONNECTIONS and not COMPUTERS:
                    return self.send(503, {"error": "unavailable", "message": "Connect a cloud provider first.", "reason": "provider_not_connected"})
                connection = connection_for(parts[2])
                machines = connection["machines"] if connection else []
                if parts[2] == "sandboxes":
                    limit, session = (16, 8) if OLD_LIMITS else (USE["maxRunning"] or 1000,) * 2
                    return self.send(200, {"sandboxes": [], "limit": limit, "running": 0, "sessionLimit": session, "machines": machines, "gpu": False, **use_view()})
                limit = COMPUTER_LIMIT if OLD_LIMITS else 1000
                return self.send(200, {"computers": COMPUTERS, "limit": limit, "machines": machines, "latestVersion": "0.12.0", **use_view()})
        if parts[:1] == ["cloud"] and parts[2:] == ["billing"]:
            # Phones from before Halterio was free still ask.
            return self.send(200, {"available": False})
        return self.send(404, {"error": "not_found", "message": "Not found."})

    def provider_callback(self, query: dict, confirmed: bool):
        """The way back from the provider: a page naming the Halterio account,
        and only its button connects."""
        with LOCK:
            flow = next((f for f in FLOWS.values() if f["state"] == query.get("state") and not f.get("done")), None)
            if flow is None:
                return self.send(400, page("This link is no longer valid", "<p>Start again in Halterio.</p>"), "text/html; charset=utf-8")
            name = provider_of(flow["provider"])["name"]
            if query.get("error"):
                flow["error"] = f"{name} didn’t let Halterio in."
                return self.send(200, page("Not connected", "<p>Go back to Halterio.</p>"), "text/html; charset=utf-8")
            if not confirmed:
                body = (
                    f"<p>{USER['email']} will make machines in this {name} account.</p>"
                    "<form method=post><button>Connect</button></form>"
                )
                return self.send(200, page(f"Connect {name} to Halterio?", body), "text/html; charset=utf-8")
            connect(provider_of(flow["provider"]), "browser")
            flow["done"] = True
        if flow["returnTo"]:
            return self.send(303, b"", headers={"location": flow["returnTo"]})
        return self.send(200, page(f"{name} is connected", "<p>Go back to Halterio.</p>"), "text/html; charset=utf-8")

    def cloud_provider(self):
        """The provider a signed-in `/cloud/{org}/providers/{provider}` names;
        None once this has answered with why not."""
        parts = [part for part in urlparse(self.path).path.split("/") if part]
        claims = self.bearer()
        if not claims:
            self.send(401, {"error": "unauthenticated"})
        elif len(parts) != 4 or parts[0] != "cloud" or parts[2] != "providers" or not provider_of(parts[3]):
            self.send(404, {"error": "not_found", "message": "Not found."})
        elif parts[1] != claims.get("org_id"):
            self.send(403, {"error": "forbidden", "message": "Wrong organization."})
        else:
            return provider_of(parts[3])
        return None

    def put_use(self, org: str, body: dict):
        claims = self.bearer()
        if not claims:
            return self.send(401, {"error": "unauthenticated"})
        if org != claims.get("org_id"):
            return self.send(403, {"error": "forbidden", "message": "Wrong organization."})
        for key, value in body.items():
            least, most = USE_BOUNDS.get(key, (0, 0))
            if key not in USE or (value is not None and not (type(value) is int and least <= value <= most)):
                return self.send(400, {"error": "bad_request", "message": f"{key} must be a whole number from {least} to {most}, or null."})
        with LOCK:
            USE.update(body)
            return self.send(200, use_view()["use"])

    def do_PUT(self):  # noqa: N802
        body = self.body()
        parts = [part for part in urlparse(self.path).path.split("/") if part]
        if parts[:1] == ["cloud"] and parts[2:] == ["use"] and not OLD_LIMITS:
            return self.put_use(parts[1], body)
        provider = self.cloud_provider()
        if provider is None:
            return
        key = str(body.get("key", "")).strip()
        if not key or key.startswith("bad"):
            return self.send(400, {"error": "key_rejected", "message": f"{provider['name']} didn’t accept this key."})
        with LOCK:
            connect(provider, "key")
            return self.send(200, providers_view())

    def do_DELETE(self):  # noqa: N802
        provider = self.cloud_provider()
        if provider is None:
            return
        forget = parse_qs(urlparse(self.path).query).get("forget") == ["1"]
        with LOCK:
            left = [c for c in COMPUTERS if c.get("provider") == provider["id"]]
            if left and not forget:
                message = f"Delete the Cloud computers and sandboxes in your {provider['name']} account first."
                return self.send(409, {"error": "machines_left", "message": message, "computers": len(left), "sandboxes": 0})
            COMPUTERS[:] = [c for c in COMPUTERS if c not in left]
            CONNECTIONS[:] = [c for c in CONNECTIONS if c["provider"] != provider["id"]]
            DEFAULTS.clear()
            for connection in CONNECTIONS:
                for use in provider_of(connection["provider"])["uses"]:
                    DEFAULTS.setdefault(use, connection["id"])
            return self.send(200, providers_view())

    def do_POST(self):  # noqa: N802
        url = urlparse(self.path)
        parts = [part for part in url.path.split("/") if part]
        body = self.body()
        if parts[:2] == ["cloud", "oauth"] and parts[3:] == ["callback"]:
            return self.provider_callback({key: values[0] for key, values in parse_qs(url.query).items()}, confirmed=True)
        if url.path == "/auth/exchange":
            code, verifier = body.get("code", ""), body.get("codeVerifier", "")
            with LOCK:
                challenge = CHALLENGES.pop(code, None)
            if challenge is None:
                return self.send(401, {"error": "The code is invalid, expired or already used."})
            if b64url(hashlib.sha256(verifier.encode()).digest()) != challenge:
                return self.send(401, {"error": "The code verifier does not match the challenge."})
            with LOCK:
                return self.send(200, {"user": USER, **tokens()})
        if url.path == "/auth/refresh":
            refresh, org = body.get("refreshToken", ""), body.get("organizationId")
            with LOCK:
                if not REFRESH.pop(refresh, None):
                    return self.send(401, {"error": "Refresh token already used or revoked."})
                if org and not any(o["organizationId"] == org for o in ORGS):
                    return self.send(401, {"error": "Not a member of that organization."})
                return self.send(200, tokens(org))
        if url.path == "/auth/orgs":
            if not self.bearer():
                return self.send(401, {"error": "invalid or missing bearer token"})
            name = str(body.get("name", "")).strip()
            if not 1 <= len(name) <= 80:
                return self.send(400, {"error": "name must be 1-80 characters"})
            with LOCK:
                org = {"organizationId": "org_" + secrets.token_hex(4), "name": name}
                ORGS.append(org)
                return self.send(200, {"organizationId": org["organizationId"]})
        claims = self.bearer()
        if not claims:
            return self.send(401, {"error": "unauthenticated"})
        if parts[:1] == ["cloud"] and parts[1:2] != [claims.get("org_id")]:
            return self.send(403, {"error": "forbidden", "message": "Wrong organization."})
        if parts[:1] == ["cloud"] and parts[2:] == ["providers", "default"]:
            with LOCK:
                connection = next((c for c in CONNECTIONS if c["id"] == body.get("connectionId")), None)
                if connection is None or body.get("use") not in provider_of(connection["provider"])["uses"]:
                    return self.send(400, {"error": "bad_request", "message": "This provider can't run that."})
                DEFAULTS[body["use"]] = connection["id"]
                return self.send(200, providers_view())
        if parts[:1] == ["cloud"] and parts[2:3] == ["providers"] and parts[4:] == ["connect"]:
            provider = provider_of(parts[3])
            if provider is None or "browser" not in provider["connect"]:
                return self.send(400, {"error": "bad_request", "message": "This provider takes an API key."})
            flow_id, state = secrets.token_hex(8), secrets.token_hex(16)
            with LOCK:
                FLOWS[flow_id] = {"provider": provider["id"], "state": state, "returnTo": body.get("returnTo")}
            host = self.headers.get("host") or f"127.0.0.1:{self.server.server_port}"
            return self.send(200, {
                "flowId": flow_id, "url": f"http://{host}/fake-provider/{provider['id']}?state={state}",
                "intervalSecs": 2, "expiresAt": NOW_MS() + 600_000,
            })
        if parts[:1] == ["cloud"] and parts[2:] == ["computers"]:
            with LOCK:
                connection = next((c for c in CONNECTIONS if c["provider"] == body["provider"]), None) if body.get("provider") else connection_for("computers")
                refused = refusal(connection)
                if refused:
                    return self.send(402, refused)
                if OLD_LIMITS and len(COMPUTERS) >= COMPUTER_LIMIT:
                    return self.send(409, {"error": "computer_limit", "message": f"You can have {COMPUTER_LIMIT} Cloud computers. Delete one to add another."})
                computer = {
                    "provider": connection["provider"], "screen": connection["provider"] == "boat",
                    "id": "cc-" + secrets.token_hex(4), "state": "provisioning", "machine": body.get("machine") or "default",
                    "name": "Cloud computer" if not COMPUTERS else f"Cloud computer {len(COMPUTERS) + 1}", "createdAt": NOW_MS(),
                }
                COMPUTERS.append(computer)
            settle(computer, "stopped", 6)
            return self.send(200, warned(computer))
        if parts[:1] == ["cloud"] and parts[2:3] == ["computers"] and len(parts) == 5:
            with LOCK:
                computer = next((c for c in COMPUTERS if c["id"] == parts[3]), None)
            if computer is None:
                return self.send(404, {"error": "unknown_computer", "message": "No such Cloud computer."})
            if parts[4] == "start":
                with LOCK:
                    refused = refusal(next((c for c in CONNECTIONS if c["provider"] == computer["provider"]), None))
                if refused:
                    return self.send(402, refused)
                computer["state"] = "starting"
                settle(computer, "ready", 4)
                return self.send(200, warned(computer))
            if parts[4] == "stop":
                computer["state"] = "stopping"
                settle(computer, "stopped", 3)
                return self.send(200, computer)
            if parts[4] == "pair":
                # Nothing runs behind this edge to pair with.
                return self.send(502, {"error": "pair_failed", "message": "The Cloud computer didn't answer."})
        return self.send(404, {"error": "not_found", "message": "Not found."})


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--port", type=int, default=27940)
    parser.add_argument("--workspaces", type=int, default=1, help="how many workspaces the account starts with")
    parser.add_argument("--token-seconds", type=int, default=300, help="an access token's life")
    parser.add_argument("--provider", choices=["connected", "none", "needs-reconnect"], default="connected",
                        help="the cloud provider account it starts with")
    parser.add_argument("--warn-at", type=int, default=8, help="warn from this many running machines")
    parser.add_argument("--old-limits", action="store_true", help="play an edge from before `use`, with its fixed limits")
    args = parser.parse_args()
    global TOKEN_SECONDS, OLD_LIMITS
    TOKEN_SECONDS = args.token_seconds
    USE["warnAt"] = args.warn_at
    OLD_LIMITS = args.old_limits
    if args.provider != "none":
        connect(provider_of("boat"), "browser")
    if args.provider == "needs-reconnect":
        CONNECTIONS[0]["status"] = "needsReconnect"
        CONNECTIONS[0]["problem"] = "Boat no longer lets Halterio in. Connect it again."
        COMPUTERS.append({
            "id": "cc-" + secrets.token_hex(4), "state": "stopped", "machine": "default", "name": "Cloud computer",
            "createdAt": NOW_MS(), "stoppedAt": NOW_MS(), "provider": "boat", "screen": True, "stoppedDiskDays": 14,
        })
    for index in range(args.workspaces):
        ORGS.append({"organizationId": f"org_fake{index + 1}", "name": "Halterio Demo" if index == 0 else f"Side project {index}"})
    server = ThreadingHTTPServer(("127.0.0.1", args.port), Edge)
    sys.stderr.write(f"edge: http://127.0.0.1:{args.port} ({args.workspaces} workspace(s))\n")
    server.serve_forever()


if __name__ == "__main__":
    main()
