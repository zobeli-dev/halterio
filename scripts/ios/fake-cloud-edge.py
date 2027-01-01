#!/usr/bin/env python3
"""A stand-in for the edge's Cloud computer routes, for scripts/ios/live-cloud-smoke.sh.

Answers what an engine signed in with HALTERIO_EDGE_TOKEN / HALTERIO_ORG_ID asks
about Cloud computers, and 404 for everything else (the engine reads a 404 as
"not deployed"):

  GET  /cloud/<org>/providers              one connected Boat account
  GET  /account/devices                    the test phone and the new computer's public identity
  POST /account/devices                    list the test phone for this run
  GET  /cloud/<org>/computers              the list, as the edge sends it, with how agents use Cloud
  PUT  /cloud/<org>/use                    change how agents use Cloud (kept while this runs)
  POST /cloud/<org>/computers/<id>/start   ready again (no machine is started)
  POST /cloud/<org>/computers/<id>/stop    stopped
  POST /cloud/<org>/computers/<id>/pair    a one-time offer from the "Cloud
                                           computer", as the edge has a real one
                                           make (only with FAKE_EDGE_BIN set)

Usage: fake-cloud-edge.py <port> <org> <computer-device-id> [name]

Environment provided by scripts/mobile/cloud-test-host.sh
  FAKE_EDGE_BIN      the local test CLI with the fixture's HOME, data folder and IPC port
  FAKE_EDGE_ADDRESS  where its Direct Link answers (host:port)
  FAKE_EDGE_NEW      a computer whose identity is first pinned by this phone

Nothing here talks to Boat or any real service: the "Cloud computer" is
another local engine, paired with the desktop engine over loopback.
"""

import json
import os
import subprocess
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

PORT, ORG, DEVICE = int(sys.argv[1]), sys.argv[2], sys.argv[3]
NAME = sys.argv[4] if len(sys.argv) > 4 else "Cloud computer"
DIRECTORY = {}
COMPUTER = {
    "id": "cc-00000000-0000-4000-8000-000000000001",
    "name": NAME,
    "state": "ready",
    "machine": "default",
    "createdAt": 1793000000000,
    "address": os.environ.get("FAKE_EDGE_ADDRESS", "ws://127.0.0.1:1"),
    "deviceId": None if os.environ.get("FAKE_EDGE_NEW") else DEVICE,
    "version": "0.12.0",
    "provider": "boat",
    "screen": True,
    "stoppedDiskDays": 14,
}
MACHINES = [
    {"id": "default", "vcpu": 4, "memoryGb": 8, "rate": 1},
    {"id": "large", "vcpu": 8, "memoryGb": 16, "rate": 1},
]
PROVIDERS = {
    "providers": [{
        "id": "boat", "name": "Boat", "uses": ["computers", "sandboxes"], "connect": ["browser", "key"],
        "about": "Linux machines that sleep when idle.",
        "keyUrl": "https://boat.dev/dashboard?tab=api-keys", "billingUrl": "https://boat.dev/dashboard?tab=billing",
    }],
    "connections": [{
        "id": "cx-1", "provider": "boat", "account": "ada@example.com", "kind": "browser", "status": "connected",
        "connectedAt": 1793000000000, "computers": 1, "sandboxes": 0, "machines": MACHINES,
    }],
    "defaults": {"computers": "cx-1", "sandboxes": "cx-1"},
}

USE = {"maxRunning": None, "warnAt": 8, "computerIdleMinutes": 30, "sandboxIdleMinutes": 15, "deleteStoppedDays": 7}


def use():
    """The setting with what runs now and the warning, as the lists carry it."""
    running = 1 if COMPUTER["state"] == "ready" else 0
    said = {**USE, "running": running}
    if USE["warnAt"] is not None and running >= USE["warnAt"]:
        said["warning"] = f"{running} machine is running in your Boat account. Boat bills you for it."
    return said


class Edge(BaseHTTPRequestHandler):
    def _send(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/account/devices" and os.environ.get("FAKE_EDGE_NEW"):
            return self._send(200, {"userId": "rig-user", "devices": list(DIRECTORY.values())})
        if path == f"/cloud/{ORG}/providers":
            return self._send(200, PROVIDERS)
        if path == f"/cloud/{ORG}/computers":
            return self._send(200, {
                "computers": [COMPUTER], "limit": 1000, "machines": MACHINES, "latestVersion": "0.12.0", "use": use(),
            })
        self._send(404, {"error": "not_found"})

    def do_PUT(self):
        if self.path != f"/cloud/{ORG}/use":
            return self._send(404, {"error": "not_found"})
        length = int(self.headers.get("content-length") or 0)
        try:
            sent = json.loads(self.rfile.read(length) or b"{}")
        except ValueError:
            sent = None
        if not isinstance(sent, dict):
            return self._send(400, {"error": "bad_request"})
        USE.update({key: sent[key] for key in USE if key in sent})
        print(f"USE {json.dumps(USE)}", flush=True)
        self._send(200, USE)

    def do_POST(self):
        if self.path == "/account/devices" and os.environ.get("FAKE_EDGE_NEW"):
            # Only the public phone entry is needed for this loopback test.
            length = int(self.headers.get("content-length") or 0)
            phone = json.loads(self.rfile.read(length))
            if phone.get("kind") != "phone" or not phone.get("deviceId", "").startswith("phone-"):
                return self._send(400, {"error": "bad_request"})
            DIRECTORY[phone["deviceId"]] = {
                key: phone[key] for key in ("deviceId", "kind", "publicKey", "signingKey", "name", "platform")
            }
            return self._send(200, {"ok": True})
        prefix = f"/cloud/{ORG}/computers/{COMPUTER['id']}/"
        if self.path.startswith(prefix):
            action = self.path[len(prefix):]
            if action in ("start", "stop"):
                COMPUTER["state"] = "ready" if action == "start" else "stopped"
                print(f"COMPUTER {action}", flush=True)
                return self._send(200, COMPUTER)
            if action == "pair" and os.environ.get("FAKE_EDGE_BIN"):
                return self._pair()
        self._send(404, {"error": "not_found"})

    def _pair(self):
        """What the edge does on a real machine: start `remote pair --approve`
        there and hand back the offer it prints."""
        if COMPUTER["state"] != "ready":
            return self._send(409, {"error": "not_ready", "message": "Start this Cloud computer first."})
        length = int(self.headers.get("content-length") or 0)
        try:
            name = json.loads(self.rfile.read(length) or b"{}").get("name") or "Halterio"
        except ValueError:
            name = "Halterio"
        pairing = subprocess.Popen(
            [os.environ["FAKE_EDGE_BIN"], "remote", "pair", "--approve", "--json",
             "--name", name, "--scopes", "observe,drive,review,workspace,terminal,admin"],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
        )
        for line in pairing.stdout:
            try:
                event = json.loads(line)
            except ValueError:
                continue
            if event.get("event") == "offer":
                # The app checks the new pairing against the directory.
                # Keep only the public fields of this computer's offer.
                offer = parse_qs(urlsplit(event["uri"]).query)
                if offer.get("d") != [DEVICE] or not offer.get("k"):
                    return self._send(502, {"error": "wrong_computer"})
                DIRECTORY[DEVICE] = {"deviceId": DEVICE, "kind": "cloud", "publicKey": offer["k"][0]}
                COMPUTER["deviceId"] = DEVICE
                print(f"COMPUTER pair {name}", flush=True)
                return self._send(200, {"link": event["uri"], "address": COMPUTER["address"], "name": name})
        self._send(502, {"error": "pair_failed", "message": "The Cloud computer didn't make an offer."})

    def log_message(self, *args):
        pass


ThreadingHTTPServer(("127.0.0.1", PORT), Edge).serve_forever()
