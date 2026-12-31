# Running xplory with rootless Podman

One pod holds the server, a Chromium with a live view, PostgreSQL and SearXNG. They share the pod's loopback,
so nothing but the API (8787) and the live view (6080) is published, both on the host's loopback.

```bash
just images                                   # skip if you pulled both pinned images below

mkdir -p ~/.config/xplory/searxng ~/.config/containers/systemd
install -m 600 deploy/xplory.example.env ~/.config/xplory/xplory.env    # then replace the values
cp deploy/searxng/settings.yml ~/.config/xplory/searxng/
cp deploy/quadlets/* ~/.config/containers/systemd/

systemctl --user daemon-reload
systemctl --user start xplory-pod.service

podman exec xplory-server xplory key create --name me --capability read,search,run,render,programs,saved
```

For a [published version](../README.md#publishing-images), you can replace `just images` with the following pulls.
Use the same version in the server, migration and Chromium Quadlets.

```bash
podman pull ghcr.io/aboglioli/xplory:0.1.0
podman pull ghcr.io/aboglioli/xplory-chromium:0.1.0
```

- `xplory-migrate` applies the migrations before the server starts, each time.
- The browser reaches the web only through the server's proxy on the pod's loopback, which applies the same
  destination rules as plain requests. Chromium is started with `PROXY_SERVER`, without the usual
  loopback exception, with QUIC off and WebRTC limited to proxied traffic, so no page, tab or live-view
  window goes around it. The server logs every connection (`xplory::browser_proxy`: host, port, outcome,
  bytes, time) and counts them in `/metrics` as `xplory_browser_*`.
- Without the browser or the search container the server still runs; rendering and search answer `503`.
- PostgreSQL data is in the `xplory-postgres` volume and stored pages and profiles in `xplory-data`. Back up
  both.

## Interactive Chromium

Chromium runs with its sandbox enabled. The host must permit unprivileged user namespaces inside rootless Podman.
The virtual display is always present, but live view is off by default. To enable it, create a random password of exactly
eight ASCII letters or digits in a password manager (classic VNC only uses eight bytes). In Bash:

```bash
read -rsp 'VNC password: ' password
printf '%s' "$password" | podman secret create xplory-vnc -
unset password
```

In the installed `xplory-chromium.container`, replace the `LIVE_VIEW` environment line with these two lines under `[Container]`:

```ini
Environment=LIVE_VIEW=on BROWSER_SIZE=1440x900
Secret=xplory-vnc,type=mount,uid=10002,mode=0400
```

Run `systemctl --user daemon-reload` and `systemctl --user restart xplory-chromium.service` when no sessions are active.
Open `http://127.0.0.1:6080/vnc.html` and connect. For a remote host, first run `ssh -N -L 6080:127.0.0.1:6080 user@host`.
Do not expose this port publicly: VNC authentication does not encrypt the display. Only one viewer can control the desktop
at a time. Clipboard sharing is disabled. The operator can see **all** browser windows, not just one caller's session.
Use a dedicated deployment for mutually untrusted operators. Do not publish the raw VNC or DevTools ports.

### Reuse a login

Create an empty cookie profile with `printf '[]' | podman exec -i xplory-server xplory profile import shop -` (do not overwrite
an existing profile). Use a key with `read,render,profile` and `--profile shop`. Open `POST /v1/sessions` with `{"profile":"shop"}`,
then `POST /v1/sessions/{id}` with `{"steps":[{"do":"goto","url":"https://shop.example/login"}]}`. Sign in through the live
view in **that window**, then `DELETE /v1/sessions/{id}` to save the cookies. Later reads can specify `"page":{"profile":"shop"}`.
A regular tab is not a named profile. Local storage, extensions, browser preferences and bookmarks are not saved by this mechanism.

## Browser routing and request options

`browser.proxy_listen` binds the policy proxy. `browser.proxy_address` is the address Chromium uses to reach it.
Leave the pod's `PROXY_SERVER` pointed at that policy proxy. To add an upstream route, use `[[proxies]]` in the server
[configuration](../config/xplory.example.toml), with e.g. `name = "eu"` and `url_env = "PROXY_EU_URL"`. The server reads
the HTTP proxy URL (including any credentials) from that environment variable. Select it per site with `[[sites]].proxy`
or per read. Each named route uses another local port after `proxy_listen`. Trust the upstream: it resolves the destination
itself after the local admission check. Direct connections use the checked address.

```json
{
  "url": "https://shop.example/items",
  "request": {"proxy": "eu", "headers": {"X-Region": "eu"}, "cookies": {"language": "en"}},
  "page": {"render": true, "block": ["font", "media"]},
  "select": {"text": true, "network": {"url_contains": ["/items"]}}
}
```

The proxy checks connections; it tunnels HTTPS without decrypting it. Chromium interception adds caller headers before
encryption on managed pages. Only `accept`, `accept-language` and `user-agent` may follow requests to other origins.
Cookies use browser cookie scope. `page.block` skips resource classes, and `select.network` observes rather than rewrites
traffic. These per-read options do not configure unrelated tabs opened by hand. There is no general request/response rewrite hook.
