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
- `http://127.0.0.1:6080/vnc.html` shows the browser, to watch a script or clear a login by hand. It has no
  password: keep it on loopback or put it behind something that authenticates.
- Set `LIVE_VIEW=off` in `xplory-chromium.container` to run without it.
- Without the browser or the search container the server still runs; rendering and search answer `503`.
- PostgreSQL data is in the `xplory-postgres` volume and stored pages and profiles in `xplory-data`. Back up
  both.
