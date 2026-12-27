# Changelog

## Unreleased

The first version. Nothing has been released yet.

### Reading

- `POST /v1/read` reads one page the cheapest way that can answer: the site's own description (oEmbed), the start of
  the page, one plain request, a browser or a stored program.
- `want` names the parts: metadata with its sources, text, Markdown, HTML, links, data, assets, HTTP facts, matching
  passages, named fields, screenshot, network, accessibility tree and the file as the site sent it.
- `select.fields` takes named values in the shape they are written in: texts, attributes, numbers, HTML, Markdown, lists
  and objects, and `optional` for what a page may not have. A place is a CSS selector, or a JSONPath into the data of the page or a JSON document. `content.notes` tells what a selection did not find.
- Options in four groups: `request`, `page`, `select` and `limits`. A way that cannot do what was asked is refused.
- `POST /v1/batch` reads up to 20 pages with shared defaults. `POST /v1/crawl` follows links, or a "next" link, within
  the pages, depth, paths, cost and time given.
- PDF documents as text, and RSS, Atom, RDF and JSON feeds as pages.
- A cache, a history of every read and stored content. A stored answer is reused only where the site and the permissions of
  the key allow it.

### Browser and scripts

- Rendering, sessions driven and read in one call, and named cookie profiles on a remote Chromium over the DevTools protocol, with page actions,
  uploads, frames of the same site, blocked resources and captured responses.
- JavaScript and TypeScript functions in a bounded QuickJS sandbox, and stored programs.

### Search and watches

- Web search through SearXNG.
- Watches that check an address on a schedule and send notices through ntfy or a signed webhook.

### Safety and operation

- A destination policy for every request, plain or from the browser: public addresses only unless allowed.
- Headers and cookies of a caller stay on the origin that was asked for, through redirects, pages and crawls.
- Keys with capabilities, rate and concurrency limits and a hard daily budget; `usage` on every JSON answer.
- `Idempotency-Key` on batches, crawls and runs.
- Rules per site and named proxies.
- An OpenAPI 3.1 description, Problem Details, Prometheus metrics, and traces and metrics over OTLP.
- A web interface, operator commands, container files, Podman Quadlets and an agent skill.
