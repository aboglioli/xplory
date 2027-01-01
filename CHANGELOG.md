# Changelog

## Unreleased

- **Breaking:** `xplory key create --profile` refuses a name no profile can have. Before, it was granted and never worked. A read or a session that names
  such a profile answers `422` and names the option, where it answered `403`.
- **Breaking for an application that embeds the library:** a profile is a `ProfileName` of `access::contract` instead of text, `NetworkFilter` is built with
  `matching`, `with_bodies` and `any_of`, and `Watch::pause` takes a `PauseReason`.

## 0.1.0-rc.1

First candidate for self-hosted testing. Read pages over HTTP or in Chromium, select structured fields and passages,
run sandboxed programs, search through SearXNG and watch pages for changes. The server and Chromium ship separately.
See the [installation guide](deploy/README.md) and [remaining validation](RELEASING.md). This is not a stable release.

### Moving from a development checkout

- **Breaking:** use a single underscore between the section and setting in environment variables, e.g. `XPLORY_DATABASE_URL`
  and `XPLORY_FETCH_TIMEOUT_MS`. Double separators are no longer accepted. TOML and client variables are unchanged.
- **Breaking:** replace the combined `xplory.env` with three service-specific files. Keep the existing credentials;
  do not regenerate a password for an existing database. Reinstall all Quadlets together.
- Start with a fresh database for development schemas that predate the candidate. Never reset a running installation;
  back up the database, data volume and configuration first.

### Distribution

- `ci` checks pull requests, including the dependency audit and both packaged images. `build` publishes verified images to GHCR only for semantic version tags and published GitHub releases, including prereleases.
- The release tree check requires the exact reviewed tree, the latest successful pull request CI run for the reviewed head and the `check`, `audit` and `images` jobs. Fixture tests cover squash merges, failed runs, API errors and SHA-256 repositories.
- Chromium now requires sandbox support. Live view is off by default. To enable it, [configure a VNC secret](deploy/README.md#interactive-chromium) before setting `LIVE_VIEW=on`.

### Reading

- An own document extractor is held to the selection: unselected outputs are dropped, a requested part it leaves out fails as
  `unsupported_content`, and no unselected text reaches the answer, cache or snapshot. Stored answers have a new form; older stored
  answers stay available by id and are not reused by the cache.
- Only a 2xx final status is a page, for plain requests, custom sources and rendered browser pages alike; `AcquiredPage::landed` refuses
  every other status before content is decoded or stored.
- A page with a complete article is no longer sent to a browser only because comments or another area ask for scripting. An empty
  list or table in the main area beside scripts still needs one; an empty list inside an article, an aside or on a script-free page
  does not.
- What decides whether a page needs a browser is a `ReadHeuristic`. An embedding application adds its own with
  `XploryBuilder::read_heuristic`, and several combine with `FirstOpinionReadHeuristic`. Each step of `trace` names
  the one that decided, in `judged_by` and `chosen_by`.
- `XploryBuilder::document_extractor` and `XploryBuilder::document_fetcher` replace the HTML extractor and the HTTP client.
- Rust: an own `PageSource` builds its `AcquiredPage` with `AcquiredPage::landed` and its `with_…` methods, `BrowsingFacade::render_page` fails with a
  `RenderFailure`, and `BrowseFailure` moved to `browsing::contract`.
- Stored answers and watches carry the number of their form. Rows and bodies stored before still open; one from a newer version is refused.
- An insufficient answer cannot be reused if a later source in the plan was skipped or failed. It remains available by id.
- `limits.snapshot_chars` opts into bounded, immutable prefixes of selected text, Markdown and HTML. Use `part`, `offset` and
  `max_chars` on `GET /v1/reads/{id}` to read another slice for free. A slice says how long the whole part was, so a kept prefix is never
  taken for all of it. Existing HTTP requests need no change. Rust struct literals
  for `LimitOptions`, `GetReadQuery` and `ReadNoteDto` gain `snapshot_chars`, `snapshot` and `retained_chars` respectively.
- A site rule with `render = true` is a preference: without a browser, the site is read with a plain request.
- An own page source that leaves out what the request asked for, or gives more bytes than the limit, did not answer: the next way is tried.
  It cannot give more than `fetch.max_bytes` either, whatever `limits.max_bytes` asks, and what it gives beyond the request is dropped.
  `PageRequest::allowance` tells it the limit. `fetch.max_bytes = 0` is refused at startup.
  `Xplory::can_render` tells whether pages can be opened in a browser, and an own browser engine works behind the policy proxy in any build.
- The description served at `/openapi.json` declares every parameter where it is sent, and publishes no default that a request cannot send.
- `/metrics` reports available browser slots, expired reads, removed bodies, retention errors and idle session cleanup outcomes.

- `POST /v1/reads` reads one page the cheapest way that can answer: the site's own description (oEmbed), the start of
  the page, one plain request or a browser. `page.render` forces or forbids the browser.
- `select` names the parts to return, and `content` has the same keys: metadata with its sources, text, Markdown, HTML, links, data, assets,
  HTTP facts, named fields, matching passages, screenshot, network, accessibility tree and the file as the site sent it. Each part has its own
  options.
- `select.fields` takes named values in the shape they are written in: texts, attributes, numbers, HTML, Markdown, lists
  and objects, with `exclude` for what does not belong to a value and `optional` for what a page may not have. A place is a CSS selector, or a
  JSONPath into the data of the page or a JSON document.
- `select.matches` answers one query or several named ones. `select.network` keeps the bodies of the addresses named, whole or as JSONPath values.
- `scope` bounds the area of the page. `notes` tells what was cut, not found or could not be done. Options that contradict each other or have no
  effect are refused by name.
- `POST /v1/batch` reads up to 20 pages with shared defaults. With `follow` it reads one page and the pages it links to, or a list page by
  page, within the pages, depth, paths, cost and time given.
- A page with scripts whose main area, or the area named in `scope`, is empty or only says that it is loading is read with a browser, however
  long its menus are.
- The library is embedded with `Xplory::builder`, which takes an application's own page sources, site descriptions, searcher, browser engine,
  script engine, storage, notifiers, clock and ids.
- On a scripted route the title and the rest of the metadata come from the rendered page; the site's description only fills what is missing.
- In a script, `page.read({ scope, select })` takes from an open page anything a read can take.
- Direct reads, batches, link traversal, scripts and watches use one source plan. A site description cannot replace a required browser
  read, including a scripted route in a URL fragment, or spend the budget needed for that page.
- Session selections report the same loading and sign-in signals as reads of the same content without reopening the page.
- A sign-in or consent page gets a `gated` note. Fields, text and Markdown still showing a loading message get a `placeholder` note.
  A watch takes both as a failed check. “Loading price...”, “Loading 45%” and “Loading results, please wait” are loading messages; headlines such as
  “Loading dock hours” are ordinary content.
- Chromium checks action selectors before target navigation or the first step of a session request.
- Missing optional fields no longer count as evidence against a sign-in page. Required fields showing loading placeholders can trigger rendering.
- Each document output can narrow its scope independently. Removed subtrees and ancestors outside the shared scope cannot become results.
  Fields support grouping, links, assets and per-value text limits.
- Named network filters share a recording and 16 MiB of encoded exchanges. Body filters reserve equal shares of 20 captures and share
  spare slots from rounding and overlapping matches.
- Batches and crawls cap returned content at 16 MiB by default. Completed reads that do not fit retain their id and cost; a crawl with more links stops at `max_bytes`.
- Refusals and trace steps carry a stable `reason`, and a conflict names the other option in `conflicts_with`. A key written twice in one JSON
  object is refused.
- `GET /v1/capabilities` publishes the most each option takes and the profiles the key may use.
- PDF documents as text, and RSS, Atom, RDF and JSON feeds as pages.
- Answers stored by an earlier build are not reused by the cache: the first read of each page after the upgrade gets it again. They stay available by id.
- A cache, a history of every read and stored content. A stored answer is reused only where the site and the permissions of
  the key allow it.

### Browser and scripts

- Rendering, sessions driven and read in one call, and named cookie profiles on a remote Chromium over the DevTools protocol, with page actions,
  uploads, frames of the same site, blocked resources and the responses a page receives.
- JavaScript and TypeScript functions in a bounded QuickJS sandbox, and stored programs.

### Search and watches

- Web search through SearXNG.
- Watches that check an address or run a stored program on a schedule and send notices through ntfy or a signed webhook.
  A sign-in or a consent page is a failed check, and no event of a watch holds a header, a cookie, a typed text or the input of a program.
- Stored watches that cannot be restored are passed over once per round, however many there are.

### Safety and operation

- A destination policy for every request, plain or from the browser: public addresses only unless allowed.
- Headers and cookies of a caller stay on the origin that was asked for, through redirects, pages and crawls.
- Keys with capabilities, rate and concurrency limits and a hard daily budget; `usage` on every JSON answer.
- `Idempotency-Key` on batches and runs.
- Keys and profiles are managed only with the `xplory` command; `xplory profile import NAME -` reads the standard input.
- Rules per site and named proxies.
- An OpenAPI 3.1 description, Problem Details, Prometheus metrics, and traces and metrics over OTLP.
- A web interface, operator commands, container files, Podman Quadlets and an agent skill.
