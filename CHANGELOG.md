# Changelog

## Unreleased

### Changed

- Every answer is described field by field. `content` parts have their own types: `metadata` with sourced
  values, `links`, `data`, `assets`, `http`, `screenshot`, `network`, `captured` and `truncated`. Values that
  come from a fixed list are enumerations: `want`, `failure.code`, `failure.retry`, trace outcomes, link and
  asset kinds, key `capabilities`, search `freshness`.
- `url` is required in a read, `query` in a search and `source` when storing a program.
- One failure shape. A `failure` in an answer and a problem document both carry `code`, `detail` and `retry`
  (`never`, `later`, `with_browser`, `with_changes`), with `retry_after_seconds` when known. An invalid entry
  of a batch answers `validation`, as an invalid request does, instead of `invalid_request`.
- Lists answer `{ items, next_cursor }`: `/v1/reads`, `/v1/keys`, `/v1/programs`, `/v1/sessions` and
  `/v1/profiles`. The history is paged with `cursor` instead of `before`.
- `http.headers` is a list of `{ name, value }`.
- A screenshot is `{ media_type, bytes, url }` and its image is served at `GET /v1/reads/{id}/screenshot`;
  `page.inline_screenshot` also returns it as `base64`.
- `truncated` lists `{ part, total_chars, offset, returned_chars }` instead of part names, and
  `select.offset` reads on from there.
- A read served from the cache keeps the `via` of the read it came from and adds `cached_from` and
  `cached_at`.
- Session steps are `goto`, `act` with a list of `actions`, `evaluate` and `find`, and answer
  `{ url, status, value }`. `content`, `text` and `screenshot` are replaced by the session read.
- The script API description moved from `/v1/api` to `/v1/run/api`.

- Names that say what they are. Ways: `head` is now `partial` (it reads the start of the page; it was never an
  HTTP `HEAD`) and `http` is now `fetch`. Parts, in `want` and in `content`: `response` is `http`, `structured`
  is `data`, `extracted` is `fields`, `excerpts` is `matches` and `resources` is `assets`. The cost settings
  `costs.head` and `costs.http` are `costs.partial` and `costs.fetch`. The old names are refused.

### Fixed

- `GET /v1/sessions` shows the address each page is on.
- A short page, such as `https://example.com/`, no longer goes to the browser unless a script still has to fill it.
- An invalid JSON body names the field that is wrong in `errors[0].field`.
- The Chromium image no longer asks Google about the forms of the pages it loads, nor for updates.
- The Chromium container starts again after a restart in place.
- A browser that restarts is connected again by the next read, and a page it had open fails instead of hanging.
- A page action that navigates, such as submitting a form, no longer breaks the next step: reading the page
  waits for the new document instead of failing on the one that was left.

### Added

- `POST /v1/crawl` reads a site from one page, following links by depth, path patterns and site, and says why it
  stopped. It accepts an `Idempotency-Key`.
- `/v1/watches`: an address checked on a schedule against a condition, with its past checks, pause and resume, a
  check on demand and notices through ntfy or a signed webhook.
- PDF documents are read as text, and RSS, Atom, RDF and JSON feeds as pages.
- Page actions `wait_for_response` and `upload`; selectors that reach inside a frame of the same site
  (`iframe#pay >> button`); and `page.include_frames`, which reads those frames with the page.
- The `file` part: the bytes a site sent, served at `GET /v1/reads/{id}/file` as a download.
- `follow.next` in a crawl: a CSS selector of the link to the next page.
- Rules per site (`[[sites]]`: pause, concurrency, way, proxy) and named proxies (`[[proxies]]`,
  `request.proxy`), for plain reads and the browser alike.
- Metadata from Spotify, SoundCloud, Reddit, Flickr, TED and Speaker Deck through oEmbed.
- Traces and metrics over OTLP/HTTP (`server.otlp_endpoint`), joining the trace of a caller's `traceparent`.
- A web interface at `/`, off with `server.web_interface = false`.
- The tools `crawl`, `watch`, `list_watches` and `remove_watch` at `POST /mcp`.
- `usage` on every JSON answer under `/v1`: the cost of the request, what the key may still spend today and
  the requests left in the rate window.
- `POST /v1/sessions/{id}/read` reads the page a session has open with the `want` and `select` of a read and
  answers the same `content` shape.
- `Idempotency-Key` on `POST /v1/batch` and `POST /v1/run`: a repeat with the same key and body gets the first
  answer back, marked `Idempotent-Replayed: true`, and costs nothing.
- `POST /mcp`: `read`, `batch`, `search` and `run` as Model Context Protocol tools, stateless, for protocol
  revision `2026-07-28` and for the handshake of earlier clients.

- `POST /v1/batch` reads up to 20 pages in one request, a few at a time, and answers each in order with its
  own `ok`. `defaults` holds what every read asks unless it says otherwise, a read may carry a `key` that comes
  back on its answer, an invalid read answers `validation` without affecting the others, and
  `limits.max_cost` stops new reads once the batch has spent it.
- Page actions `type`, `check`, `uncheck`, `wait_for_url`, `go_back` and `reload`; `text=` and `role=`
  selectors in every action; and `$eval`, `$$eval`, `textContent`, `getAttribute`, `count`, `isVisible` and
  `title` on a script's page.
- `page.block` keeps a rendered page from loading images, fonts, media or stylesheets, and `page.capture`
  returns the responses a page received from matching addresses, with their bodies, as `captured`.
- `select.extract`: named fields taken from a page with CSS selectors (text, attributes, lists and nested
  items), returned as the `fields` part over plain HTTP and the browser alike.
- The `http` part of a page read in the browser carries the headers and redirect count of the document
  that loaded, as it does over plain HTTP.
- Every connection the browser makes is logged and counted by the proxy it must go through (host, port,
  outcome, bytes, time; `xplory_browser_*` in `/metrics`), and the Chromium image starts behind that proxy
  with QUIC off and WebRTC limited to proxied traffic.
- Caller headers in the browser reach only the site asked for: all of them to its origin, none of the
  credentials to other hosts of the same site, nothing to any other site.
- A read request grouped by what each option affects: `request` (headers, cookies, timeout, robots), `page`
  (wait, actions, viewport, profile), `select` (include, exclude, main content, query) and `limits`. Anything
  in `page` sends the read to the browser directly, and a forced way that cannot do what was asked answers
  `422` naming the group instead of ignoring it. `limits.max_bytes` also bounds a rendered page.
- `GET /v1/capabilities` lists every way to read with its cost, the parts it answers and the groups it honours.
- Reading pages through a cost-ordered plan: head, plain HTTP, browser or a stored program, with a cache, a
  history of every read and stored content.
- Extraction of metadata with its source, text, Markdown, links, structured data, resources and passages that
  match a query.
- A destination policy for every outbound request: public addresses only unless allowed, the whole DNS answer
  checked, connections pinned, redirects followed one hop at a time; robots rules obeyed when the operator turns them on.
- Metadata from sites that describe their own addresses (YouTube and Vimeo through oEmbed), asked before the
  page and kept when the page refuses to load.
- Answers name the implementation behind them: `via` and trace steps (`site:oembed`, `browser:cdp`), metadata
  sources (`site_resolver:oembed`), the search `provider` and the script `runtime`.
- Web search through a SearXNG instance.
- Rendering and browser sessions on a remote Chromium over the DevTools protocol, each page in its own context
  behind a proxy that applies the destination policy, with named cookie profiles.
- Scripts in a bounded QuickJS sandbox, written in JavaScript or TypeScript, calling reads, search and browser
  pages; stored programs versioned by their source.
- Keys with capabilities, per-minute and concurrency limits and a daily cost budget.
- The HTTP API under `/v1` with Problem Details, rate-limit headers, an OpenAPI 3.1 description, health and
  metrics endpoints.
- Operator commands: `serve`, `migrate`, `key`, `profile` and `check`.
- Container files, Podman Quadlets and an agent skill.
