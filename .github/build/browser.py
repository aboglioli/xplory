import base64
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import os
import socket
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


HOST = "127.0.0.1"
API = f"http://{HOST}:8787"
SITE = f"http://{HOST}:8091"


def ready(url):
    for _ in range(60):
        try:
            with urllib.request.urlopen(url, timeout=1) as response:
                return response.read()
        except OSError:
            time.sleep(0.5)
    raise RuntimeError(f"not ready: {url}")


def live_view():
    if os.environ["LIVE_VIEW"] == "off":
        for port in (5900, 6080):
            with socket.socket() as client:
                assert client.connect_ex((HOST, port)) != 0
        return
    assert b"noVNC" in ready(f"http://{HOST}:6080/vnc.html")
    with socket.create_connection((HOST, 6080), timeout=5) as client:
        key = base64.b64encode(os.urandom(16)).decode()
        client.sendall((f"GET /websockify HTTP/1.1\r\nHost: {HOST}:6080\r\n"
                        "Connection: Upgrade\r\nUpgrade: websocket\r\n"
                        f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        response = http.client.HTTPResponse(client)
        response.begin()
        assert response.status == 101
        assert response.fp.read(14) == b"\x82\x0cRFB 003.008\n"
        mask = os.urandom(4)
        client.sendall(b"\x82\x8c" + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(b"RFB 003.008\n")))
        assert response.fp.read(4) == b"\x82\x02\x01\x02", "expected only VNC password authentication"


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Set-Cookie", "session=fixture; Path=/")
        self.end_headers()
        label = "Scoped" if self.headers.get("X-Region") == "eu" else "Ready"
        self.wfile.write(f'<h1>{label}</h1><img src="http://127.0.0.1:8092/blocked">'.encode())


def request(path, body=None):
    req = urllib.request.Request(API + path, method="DELETE" if body is None else "POST",
                                 data=json.dumps(body).encode() if body is not None else None,
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=35) as response:
        if body is not None:
            return json.load(response)


def free_slots():
    return next(int(line.split()[1]) for line in ready(API + "/metrics").decode().splitlines()
                if line.startswith("xplory_browser_slots_free "))


def cycle(index):
    started = time.monotonic()
    payload = {"url": SITE + "/", "select": {"text": True}, "limits": {"max_age_seconds": 0}}
    for _ in range(10):
        answer = request("/v1/reads", {**payload, "page": {"render": False}})
        assert answer["ok"] and not answer.get("cached")
    page = request("/v1/reads", {**payload, "page": {"render": True}})
    assert page["ok"] and "Ready" in page["content"]["text"]
    session = request("/v1/sessions", {})
    request("/v1/sessions/" + session["id"])
    script = request("/v1/run", {"source": "async (_, n) => n + 1", "input": index})
    assert script["value"] == index + 1
    return time.monotonic() - started


def soak(rounds):
    slots = free_slots()
    started = time.monotonic()
    with ThreadPoolExecutor(max_workers=min(slots, 4)) as pool:
        durations = sorted(pool.map(cycle, range(rounds)))
    assert free_slots() == slots, "browser permits did not return"
    print(json.dumps({"cycles": rounds, "elapsed_s": time.monotonic() - started,
                      "cycle_seconds": {f"p{p}": durations[(rounds - 1) * p // 100] for p in (50, 95, 99)},
                      "free_slots": slots}))


print(json.loads(ready(f"http://{HOST}:9222/json/version"))["Browser"])
live_view()
ready(API + "/livez")
with ThreadingHTTPServer((HOST, 8091), Fixture) as site:
    threading.Thread(target=site.serve_forever, daemon=True).start()
    read = request("/v1/reads", {
        "url": SITE + "/",
        "request": {"headers": {"X-Region": "eu"}},
        "page": {"render": True},
        "select": {"text": True},
        "limits": {"max_age_seconds": 0},
    })
    assert read["ok"] and "Scoped" in read["content"]["text"], read
    session = request("/v1/sessions", {})
    path = "/v1/sessions/" + session["id"]
    result = request(path, {"steps": [{"do": "goto", "url": SITE + "/"},
                                      {"do": "evaluate", "script": "() => document.cookie"}],
                            "select": {"screenshot": True, "text": True}})
    assert result["steps"][1]["value"] == "session=fixture", result["steps"]
    assert "Ready" in result["content"]["text"]
    assert result["content"]["screenshot"]["bytes"] > 1000
    request(path)
    if os.environ["LIVE_VIEW"] == "off" and "SOAK_ROUNDS" in os.environ:
        soak(int(os.environ["SOAK_ROUNDS"]))
    site.shutdown()
metrics = ready(API + "/metrics").decode().splitlines()
for outcome in ("forwarded", "refused"):
    name = f"xplory_browser_connections_{outcome}_total "
    assert any(line.startswith(name) and float(line.split()[1]) > 0 for line in metrics), name
