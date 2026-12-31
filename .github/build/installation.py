import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import sys
import threading
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen


BASE = "http://127.0.0.1:8787"
PAGE = "http://127.0.0.1:8091/"
TOKEN = sys.stdin.readline().strip()


def wait_for(url):
    for _ in range(60):
        try:
            with urlopen(url, timeout=2) as response:
                return response.read()
        except OSError:
            time.sleep(0.5)
    raise RuntimeError(f"not ready: {url}")


def api(path, body=None, method=None):
    headers = {"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json"}
    data = json.dumps(body).encode() if body is not None else None
    with urlopen(Request(BASE + "/v1/" + path, data, headers, method=method), timeout=40) as response:
        if method != "DELETE":
            return json.load(response)


class Shop(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        if self.path == "/login":
            self.send_header("Set-Cookie", "logged_in=yes; HttpOnly; Path=/")
        self.end_headers()
        self.wfile.write(b"<h1>Member</h1>" if self.headers.get("Cookie") == "logged_in=yes" else b"<h1>Guest</h1>")


wait_for(BASE + "/readyz")
assert b"xplory" in wait_for(BASE + "/").lower()
assert wait_for("http://127.0.0.1:8888/")
try:
    urlopen(BASE + "/v1/capabilities", timeout=5)
    raise AssertionError("anonymous access was accepted")
except HTTPError as error:
    assert error.code == 401
capabilities = api("capabilities")
assert capabilities["version"] == sys.argv[1] and capabilities["search"]
with ThreadingHTTPServer(("127.0.0.1", 8091), Shop) as site:
    threading.Thread(target=site.serve_forever, daemon=True).start()
    if len(sys.argv) == 2:
        path = "sessions/" + api("sessions", {"profile": "shop"})["id"]
        api(path, {"steps": [{"do": "goto", "url": PAGE + "login"}], "select": {"text": True}})
        api(path, method="DELETE")
    else:
        stored = api("reads/" + sys.argv[2])
        assert stored["content"]["text"] == "Member"
    answer = api("reads", {"url": PAGE, "page": {"profile": "shop"}, "select": {"text": True},
                            "limits": {"max_age_seconds": 0}})
    assert answer["ok"] and answer["content"]["text"] == "Member"
    print(answer["id"])
    site.shutdown()
