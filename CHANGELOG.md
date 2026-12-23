# Changelog

## Unreleased

### Changed

- Names that say what they are. Ways: `head` is now `partial` (it reads the start of the page; it was never an
  HTTP `HEAD`) and `http` is now `fetch`. Parts, in `want` and in `content`: `response` is `http`, `structured`
  is `data`, `extracted` is `fields`, `excerpts` is `matches` and `resources` is `assets`. The cost settings
  `costs.head` and `costs.http` are `costs.partial` and `costs.fetch`. The old names are refused.

### Fixed

- A page action that navigates, such as submitting a form, no longer breaks the next step: reading the page
  waits for the new document instead of failing on the one that was left.

### Added

- `POST /v1/batch` reads up to 20 pages in one request, a few at a time, and answers each in order with its
  own `ok`. `defaults` holds what every read asks unless it says otherwise, a read may carry a `key` that comes
  back on its answer, an invalid read answers `invalid_request` without affecting the others, and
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
