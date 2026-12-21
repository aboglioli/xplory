# Changelog

## Unreleased

### Added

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
