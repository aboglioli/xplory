# xplory

xplory is an open source, self-hosted service that reads the web for programs: AI agents and backend services.

A caller gives it an address and says what it wants back: metadata, text, Markdown, links, structured data or a
screenshot. xplory gets it in the cheapest way that works, with one plain HTTP request when that is enough and
a real browser when the page needs one, and it records how each answer was obtained.

Status: early development. Nothing here is stable yet.

## Development

```bash
just          # list recipes
just check    # format check, lints and tests
```

The Rust toolchain is pinned in `rust-toolchain.toml`.

## Licence

MIT. See `LICENSE`.
