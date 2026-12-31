# xplory

xplory is an open source, self-hosted service that reads the web for programs: AI agents and backend services.

A caller gives it an address and says what it wants back: metadata, text, Markdown, links, structured data or a
screenshot. xplory gets it in the cheapest way that works, with one plain HTTP request when that is enough and
a real browser when the page needs one, and it records how each answer was obtained.

Status: first release candidate, not a stable release. The API under `/v1` may still change before `1.0`.
[Install with rootless Podman](deploy/README.md) · [Changes and migration](CHANGELOG.md) · [Release checks](RELEASING.md)

## What it does

| Endpoint | Does |
|---|---|
| `POST /v1/reads` | reads one page: metadata, text, Markdown, links, structured data, named fields, screenshot |
| `GET /v1/reads`, `GET /v1/reads/{id}` | the history of your reads and their stored content |
| `GET /v1/reads/{id}/{attachment}` | the bytes of a `screenshot` or a `file` that a read asked for |
| `POST /v1/batch` | reads up to 20 pages in one request, or with `follow` one page and the pages it links to |
| `POST /v1/search` | searches the web through a SearXNG instance |
| `POST /v1/run` | runs a JavaScript or TypeScript function in a sandbox next to the browser |
| `GET /v1/run` | the functions a script can call, as TypeScript declarations |
| `/v1/programs`, `/v1/programs/{name}` | scripts stored to run by name |
| `POST /v1/sessions` | opens a browser page of your own to drive step by step |
| `POST /v1/sessions/{id}` | does steps on the page of a session and reads what it shows, in one call |
| `POST /v1/watches` | checks an address on a schedule and sends a notice when it changes, crosses a value or shows a phrase |
| `PATCH /v1/watches/{id}`, `POST /v1/watches/{id}/checks` | pauses or resumes a watch, and checks it now |
| `GET /v1/capabilities` | what this server and your key can do, what each way to read supports and the most each option takes |
| `GET /openapi.json` | the complete contract |

Keys and browser profiles are managed on the server with `xplory key` and `xplory profile`, never over HTTP. A profile made on
another machine can be piped in: `xplory profile import shop - < state.json`.

Every request carries a key (`Authorization: Bearer xpl_…`). A key has capabilities, a per-minute limit and
an optional daily budget. The budget is a hard limit: a request holds the most it may cost before it starts and gives
back what it did not use, so requests at the same time cannot pass it together, and one whose client leaves still pays for
what it did. Every JSON answer under `/v1` ends with a `usage` object: what the request cost
and what the key has left today and in this minute. The cost is also in `X-Xplory-Cost`.

Answers have one shape each, described field by field in `/openapi.json`:

- A list is always `{ "items": [...], "next_cursor": "..." }`; send `next_cursor` back as `cursor` for the
  next page. It is absent on the last one.
- A read that cannot be completed is still an answer: HTTP 200 with `ok: false` and a `failure`. HTTP errors
  are for requests that are wrong or refused, as RFC 9457 problem documents.
- A `failure` and a problem document carry the same three things: a `code` from one list, a `detail` for a
  person and `retry`, which says what to do next: `never`, `later` (with `retry_after_seconds` when known),
  `with_browser` or `with_changes`.
- `POST /v1/batch` and `POST /v1/run` accept an `Idempotency-Key`: a repeat with the same key and body gets
  the first answer back and costs nothing.

A page is not the only thing it reads. A PDF comes back as text, and an RSS, Atom or JSON feed as a page with
one article per entry, so the same parts and selectors work on them.

## Reading a site

`follow` in a batch reads the pages the first one links to, then theirs, each asked for the same:

```json
{"reads": [{"url": "https://example.com/docs/", "select": {"markdown": true}}],
 "follow": {"max_pages": 30, "max_depth": 2, "include_paths": ["/docs/*"]},
 "limits": {"max_cost": 50, "max_seconds": 120}}
```

`"follow": true` takes the usual limits, and `"follow": {"next": "a[rel=next]"}` goes through a list page by page. Each answer says its `depth`
and the page it was `found_on`; `follow` in the answer says why it `stopped` and how many links were left unread.

`read.max_batch_bytes` caps the sum of encoded `content` values in a batch (default 16 MiB), not the entire response or process memory.
Answers fit in request order. If one does not fit, it and later content are omitted and no more reads start. A `too_large` answer with an
`id` already ran: retrieve it with `GET /v1/reads/{id}` rather than repeating its actions. In-flight reads still count toward cost.

## What to ask for

`select` names the parts to return and `content` comes back with the same keys. Each one is `true`, or an object with its own options:

```json
{"url": "https://news.example/story",
 "scope": {"exclude": ".ad"},
 "select": {"metadata": true, "markdown": {"main_content": true, "max_chars": 20000}, "links": true}}
```

`request` says how the site is asked, `page` drives a live page, `scope` bounds the area of the page and `limits` bounds the read.
Without `select`, a read answers metadata and Markdown. A browser is used when the page or the request needs one; `page.render` forces it
(`true`) or forbids it (`false`). What could not be done as asked is listed in `notes`; what contradicts itself is refused with the name of
the option.

`text`, `markdown`, `html`, `matches`, `links` and `assets` can each narrow the shared scope independently. For example,
`"select": {"markdown": {"include": "article", "exclude": ".promo"}, "links": {"include": "nav"}, "html": true}`
returns the article, navigation links and all the scoped HTML in one read. A selector can use ancestors for context, but only the
included roots and their descendants can be returned. A local `include` that matches nothing in the shared scope gives an empty
result and a `no_match` note, never the rest of the page.

A `placeholder` note means a field, text or Markdown still looks like a loading message. The read keeps the value, but a watch
rejects it as a baseline and preserves its last good observation if a later check is still loading.

### Read on without fetching again

For a stable view, opt in on the first `POST /v1/reads`:

```json
{"url":"https://example.com/article","select":{"markdown":{"include":"article","max_chars":1000}},"limits":{"snapshot_chars":50000}}
```

The first answer returns 1,000 characters at most. `GET /v1/reads/{id}?part=markdown&offset=1000&max_chars=1000` returns just the next
slice of that same article. Follow the `cut` note's `next_offset` while it is below `retained_chars` on the first answer, then until it
is absent on subsequent slices. When `retained_chars` is less than `total_chars`, the page had more text than was kept, and the rest needs a new
read. Offsets count Unicode characters. Omitting `offset` starts at zero; omitting `max_chars` reads to the end
of the retained part. `cost` describes the original read; the GET has `usage.cost: 0`. A GET without parameters still returns the original answer.

`snapshot_chars` retains a prefix **per selected** `text`, `markdown` and `html`, after scoping but before reply offsets. It must be
between 1 and the limit in `/v1/capabilities` (`limits.read["limits.snapshot_chars"]`, normally 200,000). It may store more private text than the first reply.
The snapshot has the read's access rules and retention period. It is not a raw page or a new extraction source. Without opt-in, no extra text
is kept. A missing snapshot never causes navigation: an unavailable part gives 422; an unknown, expired or inaccessible read gives 404.

An insufficient answer returned because a later source was skipped or failed stays in history but cannot prevent a better attempt on retry.
That attempt costs what it uses each time, also when the browser fails again: bound it with `limits.max_cost`.
Complete answers still work across budgets. Use `limits.max_age_seconds: 0` to force a fresh acquisition.

## Taking values from a page

`select.fields` names the values to take, written in the shape they come back in:

```json
{"url": "https://shop.example/search?q=nova",
 "select": {"fields": {
   "heading": "h1",
   "tags": [".tag"],
   "offers": [{"selector": "li.result", "fields": {
     "name": "h2", "url": "a@href", "price": {"selector": ".price", "as": "number"}}}]}}}
```

```json
{"heading": "Nova", "tags": ["audio", "usb"],
 "offers": [{"name": "Nova X", "url": "https://shop.example/p/1", "price": 1234.56}]}
```

A text is a CSS selector, with `@attribute` for an attribute; a list takes every match; an object has `fields`, or `as`
for a `number`, `html`, `markdown`, `links` or `assets`, and `exclude` leaves out what does not belong to the value.
Use `{"fields": {"heading": "h1"}}` to group fields without changing where they are looked up. Set `max_chars` (1–20,000)
on a CSS text, attribute, HTML or Markdown rule to bound each value. When a field is missing over plain HTTP and
the page has scripts, a browser looks for it; add `"optional": true` to the object of a field that a page may not have. A text that starts
with `$` is a JSONPath (RFC 9535) into data instead: `"$..price"` looks in the JSON-LD, OpenGraph and Twitter data of a page, or in the whole
document when the address answers JSON.

`select.matches` finds the passages that answer one query or several named ones. `select.network` lists the requests a page makes and, for the
addresses named in `url_contains`, their bodies or only the JSONPath values asked for:

```json
{"url": "https://shop.example/search?q=nova",
 "select": {"network": {"url_contains": ["/api/products"], "body": {"fields": {"names": ["$.items[*].name"]}}}}}
```

For several views of the same traffic, use `filters` instead of a single filter. Each name maps to a list in `content.network`.
Up to ten filters share one recording and 16 MiB of encoded exchanges. Only filters requesting bodies receive them,
and each has an equal reservation from the 20 capture slots. A response matching several filters costs one slot. Slots saved by
overlap and any remainder are available to other matches without taking a later filter's reservation.

```json
{"url":"https://shop.example/catalog","select":{"network":{"filters":{
  "overview":true,
  "products":{"url_contains":["/api/products"],"body":{"fields":{"names":["$.items[*].name"]}}},
  "stock":{"url_contains":["/api/stock"],"body":true}
}}}}
```

## The web interface

`http://127.0.0.1:8787/` serves a page to try the API from a browser: read, crawl, search, run a script, manage
watches and look at the history. It asks for a key, keeps it in the tab until the tab closes, and calls the same
`/v1` endpoints as any other client. Turn it off with `server.web_interface = false`.

## Watches

A watch reads one address, or runs one stored program (`run` instead of `url`), every `every_minutes` (from 5 minutes to 30 days) and compares what it finds with a
`condition`: `changes`, `falls_below`, `rises_above`, `moves_by`, `appears` or `disappears`. The first check runs
when the watch is created, and a watch that could never fire is refused then. A notice goes to the destinations
named in `notify`, which the operator declares under `[[notices.ntfy]]` or `[[notices.webhook]]`. A webhook body
is signed: `Xplory-Signature: sha256=<HMAC-SHA256 of the body with the shared secret>`. A notice that cannot be
delivered is tried again, so a receiver should ignore an `id` it has already seen.
Only the latest one waits: a change found before the last notice was delivered takes its place, and `GET /v1/watches/{id}/checks` keeps them all.
A sign-in or a consent page is a failed check, not a change. Five failed checks in a row
send one notice too. Checks spend the budget and use the permissions of the key that made the watch, which needs the `saved` capability.

```bash
curl -s "$XPLORY_URL/v1/watches" -H "Authorization: Bearer $XPLORY_KEY" \
  -H 'content-type: application/json' -d '{
    "url": "https://shop.example/p/1", "name": "Headphones",
    "read": {"select": {"fields": {"price": ".price"}}},
    "condition": {"when": "falls_below", "value": 100000}, "every_minutes": 60, "notify": ["phone"]}'
```

## Agents

Agents call the HTTP API directly. `skills/xplory/SKILL.md` teaches them how: copy that folder where your agent looks
for skills and set two environment variables where the agent runs. The skill reads nothing else, and how you set them is up to you: a shell
profile, a file your session loads or a secret manager.

| Variable | Holds |
|---|---|
| `XPLORY_URL` | the address of the server, without a final `/`, such as `http://127.0.0.1:8787` |
| `XPLORY_KEY` | the key made with `xplory key create` |

The key travels in a header, so use `https` when the server is on another machine. The examples in this file use the same two variables.

## Safety

- Private, loopback and link-local addresses are refused unless the operator allows them. The whole DNS answer
  is checked and the connection is pinned to a checked address, for plain requests and for the browser alike:
  Chromium reaches the web only through a proxy that applies the same rules. That proxy logs and counts every
  connection the browser makes.
- `robots.txt` is not consulted by default. An operator turns it on with `fetch.respect_robots`; a request may
  then skip it with `"request": {"ignore_robots": true}` when its key has that capability.
- Headers and cookies a caller sends with a read go to the origin that was asked for and nowhere else: not to
  another host of the same site, not after a redirect, not to what a page loads and not to the other sites a crawl
  reaches. Only `accept`, `accept-language` and `user-agent` go along to other origins.
- A stored answer keeps the permissions of the read that made it: a key without `render` never receives what a
  browser read, an answer with `set-cookie` or `Cache-Control: private` is reused only for the key that got it, and
  one with `no-store` or `Vary: *` is not reused at all.
- Scripts run in QuickJS with no file system, no network and no timers of their own, bounded in time, memory,
  calls and output. Everything they reach goes through the same rules and the caller's key.
- Text taken from a page is data, never an instruction.

## Inside another program

Everything the server does is in the `xplory` crate, with no HTTP in between: reads, search, sessions, scripts and watches keep the same
rules. `Xplory::start(settings)` uses the implementations that come with it, and `Xplory::builder(settings)` takes yours instead:

```rust
let xplory = Xplory::builder(XplorySettings::default())
    .page_source(Arc::new(MyArchive))
    .web_searcher(Arc::new(MySearcher))
    .read_heuristic(Arc::new(MyDynamicSites))
    .start()
    .await?;
let answer = xplory.reading.read_page(caller, request).await?;
```

A `ReadHeuristic` gives an opinion about a page: whether to open a browser before reading it, and whether what was read is enough. Yours are asked
first, in the order they were added, and what they leave open is decided by the site rules and the general rules. A list of sites, a model or data
you learned all fit, and `FirstOpinionReadHeuristic` combines several into one. The name each opinion carries is a trusted static identifier
shown as `chosen_by` or `judged_by`; blank or control-bearing names are left out of the trace. `document_extractor` and `document_fetcher` replace the HTML
extractor and the plain HTTP client.

An own extractor runs in process and is trusted for how it parses a document and for any resource bounds inside its own code. What it returns is admitted once by the reading domain: only the requested document parts survive, unrelated notes, evidence and trail are dropped, and a requested part it leaves out fails as `unsupported_content` before a verdict, cache entry, snapshot or stored answer can use it. Page size, reply windows, `snapshot_chars` and stored content bounds are enforced by xplory after admission. A missing `PageSignals` is filled by the inspector; supplied signals are kept.

Your own page source, document fetcher, browser engine or searcher makes its own connections, so the public-address policy does not cover them: check
the addresses yourself. An own fetcher also decides `robots.txt`, for the browser too. A page source is held to `fetch.max_bytes` and to what the request asked for: a larger page is refused, and anything else it
gives is dropped. Only a 2xx final status is a page, in `AcquiredPage::landed` and `FetchedDocument` alike; a custom source or fetcher must refuse any other status before decoding content. `crates/xplory/tests/embedding.rs` is a complete example.

## Run it

It needs PostgreSQL. A browser (Chromium with remote debugging) and a SearXNG instance are optional: without
them rendering, sessions and search answer that they are unavailable.

```bash
cp config/xplory.example.toml config/xplory.toml   # then edit it
xplory check                                       # validate and print what is enabled
xplory migrate
xplory key create --name me --capability read,search,run,render,programs,saved
xplory serve
```

Environment settings override the TOML file. Use `XPLORY_<SECTION>_<NAME>`, for example `XPLORY_DATABASE_URL`,
`XPLORY_SERVER_LISTEN` or `XPLORY_FETCH_PER_HOST_CONCURRENCY`. Only the first underscore after `XPLORY_` separates
the section from the field. Old double separators are rejected. `XPLORY_CONFIG` selects the file; `XPLORY_URL` and
`XPLORY_KEY` are reserved for clients. Keep the variables referenced by `url_env`, `token_env` and `secret_env` outside this prefix.

Sites can have rules of their own (`[[sites]]`: pause, concurrency, whether to render, and proxy), and a read can go through a
named HTTP proxy (`[[proxies]]`, then `"request": {"proxy": "name"}`). The address rules above still apply: a
destination is checked before the proxy is asked for it, although the proxy resolves the name itself.
`render = true` for a site is a preference: when there is no browser, or the key may not use it, the site gets a plain request.

Set `server.otlp_endpoint` to send traces and metrics to an OpenTelemetry collector; `/metrics` serves the same
counters to Prometheus.

```bash
curl -s "$XPLORY_URL/v1/reads" -H "Authorization: Bearer $XPLORY_KEY" \
  -H 'content-type: application/json' -d '{"url": "https://example.com/"}'
```

`deploy/` holds a Containerfile for the server, one for a Chromium with a live view, and rootless Podman
Quadlets that run the server, the browser, PostgreSQL and SearXNG in one pod. `skills/xplory/SKILL.md` teaches
a coding agent to use a running server.

## Errors

| `code` | Status | Means |
|---|---|---|
| `validation` | 422 | the request is not valid; `errors` names each option refused |
| `unauthorized` | 401 | no key, or the key is not valid |
| `forbidden` | 403 | the key lacks the capability |
| `not_found` | 404 | no such read, program, session or watch |
| `conflict` | 409 | the thing changed or is in use |
| `limited` | 429 | over the rate or the daily budget; see `Retry-After` |
| `unavailable` | 503 | a part this needs is not configured or did not answer |

Each entry of `errors` has the `field` as it was sent, a `message` for a person and a `reason` for a program: `missing`, `unknown`, `invalid`,
`repeated` (a key written twice in the same object) or `conflict`, which also names the other option in `conflicts_with`.

Inside an answer with `ok: false`, a read fails with one of `blocked_address`, `robots_disallowed`,
`timeout`, `too_large`, `http_error`, `unreachable`, `unsupported_content`, `render_unavailable`,
`profile_busy`, `invalid_selection`, `budget_exceeded` or `action_failed`, and a run with one of
`syntax_error`, `script_threw`, `timeout`, `out_of_memory`, `too_many_calls`, `output_too_large`,
`never_finished` or `runtime_failed`.

Each step of `trace` that did not answer has a `reason` too: a failure code of the list above, or what was still missing (`missing_text`,
`missing_title`, `missing_selection`, `missing_parts`), which is why a browser was tried. `judged_by` names
what decided whether the page was enough, and `chosen_by` what chose the way before reading: `signals`, `site_rules` or a heuristic of your own.

## Development

```bash
just          # list recipes
just check    # format check, lints and tests
just endurance # 4,000 local snapshot GETs from four concurrent readers
just licences  # declared licences of server dependencies, including build dependencies
```

The Rust toolchain is pinned in `rust-toolchain.toml`. Tests start PostgreSQL and Chromium in containers on
rootless Podman. `AGENTS.md` holds the rules every change keeps.

`just endurance` reports percentiles and, on Linux, resident and peak memory of the test process (client, fixture and server together).
It is a regression workload, not a production memory bound. `/metrics` includes retention counts, removal errors, idle session outcomes
and, when browsing is configured, free page slots. [CI](.github/workflows/ci.yml) runs on pull requests and their updates.
It runs `just check`, audits dependencies, checks Quadlet generation, builds both images, exercises them together without
external network access, and scans for fixable high and critical vulnerabilities. It has no package write permission.
The packaged Chromium test covers both [operator live view](deploy/README.md#interactive-chromium) and unattended use.
`just images` builds local images matching Cargo. `just rehearse` uses those images to exercise the authenticated stack,
including database migration, an interactive session fixture, a stored profile, backup and restore.

### Publishing images

Use `just version 0.1.0-rc.1` to prepare a version and `just version-check` to check it. Follow the [release checklist](RELEASING.md).
A maintainer can push a `v`-prefixed semantic version tag **or** publish a GitHub release with that tag. The commit must be
on `main`, its tree must match a merged PR with successful CI, and the tag must match the Cargo workspace version. The [build workflow](.github/workflows/build.yml)
checks GHCR first. If both images already name the same revision it skips the build. Otherwise it runs the same packaging checks
as CI and publishes only missing images from the scanned archives. It refuses a version already pointing at a different commit.
Draft releases alone do not trigger publication. Pushing their tag does. The workflow never creates a release or deploys.

| Git tag | Image tag for both `ghcr.io/aboglioli/xplory` and `ghcr.io/aboglioli/xplory-chromium` |
|---|---|
| `v0.1.0-rc.1` | `0.1.0-rc.1` |
| `v0.1.0` | `0.1.0` |
| `v0.2.0-alpha.1` | `0.2.0-alpha.1` |
| `v0.2.0-beta.2` | `0.2.0-beta.2` |
| `v0.2.0-rc.1+build.7` | `0.2.0-rc.1_build.7` |

Any SemVer prerelease identifier works. Registry tags cannot contain `+`, so `_` separates build metadata. The result must
fit in 128 characters. There is no `latest` tag. On first publication, check the visibility of both GitHub packages before
announcing public pulls.

## Security

Report a vulnerability in private, as `SECURITY.md` explains, and not in a public issue.

## Licence

MIT. See `LICENSE`.
