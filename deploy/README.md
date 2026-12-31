# Running xplory with rootless Podman

One pod holds the server, a Chromium with a live view, PostgreSQL and SearXNG. They share the pod's loopback,
so nothing but the API (8787) and optional live view (6080) is published, both on the host's loopback.
Use a Linux host with rootless Podman, Quadlet, systemd user services, Python 3.11+ and `just`. Check out the version
being installed. The first candidate targets Linux amd64. See [upgrades](#upgrades-and-backups) before changing an existing install.

```bash
just images                                   # skip if you pulled both pinned images below

mkdir -p ~/.config/xplory/searxng ~/.config/containers/systemd
python3 deploy/init.py                         # first install only; creates private credentials
cp deploy/searxng/settings.yml ~/.config/xplory/searxng/
cp deploy/quadlets/* ~/.config/containers/systemd/

systemctl --user daemon-reload
systemctl --user start xplory-pod.service

systemctl --user status xplory-server.service
curl --fail http://127.0.0.1:8787/readyz
podman exec xplory-server xplory key create --name me --capability read,search,run,render,programs,saved
```

For a [published version](../README.md#publishing-images), you can replace `just images` with the following pulls.
Use the same version in the server, migration and Chromium Quadlets.

```bash
version=$(python3 .github/build/version.py)
podman pull "ghcr.io/aboglioli/xplory:$version"
podman pull "ghcr.io/aboglioli/xplory-chromium:$version"
```

Store the printed key securely; it is shown once. Open `http://127.0.0.1:8787/` or send a bearer token to
`GET /v1/capabilities`. Use only the capabilities you need. For startup problems check `journalctl --user -u xplory-server
-u xplory-migrate -u xplory-postgres` locally and redact sensitive data before sharing logs.

- `xplory-migrate` applies the migrations before the server starts. A server restart alone does not rerun a completed oneshot.
- The browser reaches the web only through the server's proxy on the pod's loopback, which applies the same
  destination rules as plain requests. Chromium is started with `PROXY_SERVER`, without the usual
  loopback exception, with QUIC off and WebRTC limited to proxied traffic, so no page, tab or live-view
  window goes around it. The server logs every connection (`xplory::browser_proxy`: host, port, outcome,
  bytes, time) and counts them in `/metrics` as `xplory_browser_*`.
- Without the browser or the search container the server still runs; rendering and search answer `503`.
- PostgreSQL data is in the `xplory-postgres` volume and stored pages and profiles in `xplory-data`. Back up
  both.

## Upgrades and backups

`deploy/init.py` generates three files in `~/.config/xplory` with mode 0600. It refuses to overwrite existing credentials.
When migrating from the previous shared environment file, copy its existing values into the following files, one variable
per file, and rename any remaining server settings to use single underscores. Keep other server-only secrets in a separate
file referenced by an additional `EnvironmentFile=` on the server only. Remove the shared file after validating the upgrade.

| File | Variable | Containers |
|---|---|---|
| `postgres.env` | `POSTGRES_PASSWORD` | PostgreSQL |
| `database.env` | `XPLORY_DATABASE_URL` | migration and server |
| `searxng.env` | `SEARXNG_SECRET` | SearXNG |

Back up to a private encrypted destination. Stop writes before copying either store. Keep the old version and image digests,
installed Quadlets, environment and configuration files, and any separately managed secrets alongside the backup.

```bash
umask 077
systemctl --user stop xplory-server.service
podman exec xplory-postgres pg_dump -U xplory -Fc xplory > database.dump
podman volume export xplory-data > data.tar
systemctl --user start xplory-server.service
```

Test restores on a separate host with the same version, before an upgrade. Restore into an empty database and unused data
volume, not over live state. With only PostgreSQL running, use `podman exec -i xplory-postgres pg_restore -U xplory -d xplory
--exit-on-error < database.dump` and `podman volume import xplory-data data.tar` on the new volume. Restore the matching
configuration and secrets. Never upgrade PostgreSQL across major versions by reusing the old volume directly.

For upgrades, stop the pod, replace the server, migration and Chromium pins together, keep local overrides and credentials,
run `systemctl --user daemon-reload` and start the pod again. Check migration logs, readiness, key access, saved reads and
profiles. If a migration fails, stop the new deployment and recover both stores with the matching prior images; do not
edit migration checksums. `just rehearse` tests a disposable backup and restore without using your installation.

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
