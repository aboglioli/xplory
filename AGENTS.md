# xplory

xplory is an open source, self-hosted service that reads the web for programs. This file holds the rules every
change keeps. It is for people and for coding agents alike.

## Workspace

| Crate | Holds |
|---|---|
| `crates/xplory-address` | web address value objects and the public-address classifier; pure, no I/O |
| `crates/xplory` | the library: every bounded context, embeddable in process |
| `crates/xplory-server` | the executable: HTTP API, operator commands, composition root |

Inside `crates/xplory/src` each bounded context is a module with four parts: `contract` (ids, event payloads,
DTOs others may use), `domain`, `application` and `infrastructure`.

## Architecture rules

- **The domain owns every rule.** Application orchestrates, infrastructure knows every mechanism, the API
  translates. A rule found elsewhere has leaked.
- **Always valid.** A value object, entity or aggregate is valid from creation and after every operation.
  Constructors validate; a failed call leaves the value unchanged.
- **Value objects everywhere.** Primitives exist only at the edges: commands, DTOs, rows, HTTP.
- **The domain names no mechanism.** No protocol, provider, format, engine or storage name in `domain`.
- **Abstractions first.** Every dependency that crosses a boundary is a trait owned by the code that needs it.
  A port is small: one to three methods, each a domain verb.
- **Every state change is an event,** appended in the same transaction as the state.
- **One use case per file,** one `execute` method, dependencies injected in `new` as `Arc<dyn Port>`.
- **Contexts are peers.** A context never imports another context's `domain` or `infrastructure`.

## Naming

- An abstraction ends in its role: `ProgramRepository`, `SiteMetadataResolver`, `DocumentFetcher`.
- An implementation is that name prefixed by its mechanism: `PostgresProgramRepository`,
  `MemoryProgramRepository`, `ReqwestDocumentFetcher`.
- One implementation per file in a flat `infrastructure/` folder, the file named after the struct in snake
  case.
- No file or module named `utils`, `helpers`, `common`, `shared`, `types` or `misc`.
- Booleans start with `is_`, `has_`, `can_` or `should_`. Acronyms are words: `Id`, `Url`, `Http`.

## Code style

- **No comments.** Names, types and tests carry the meaning. No TODOs.
- Return early; no `else` after `return`.
- A lint exception is `#[expect(lint, reason = "…")]`, never a bare `#[allow]`.
- Import types and use the short name. Order: std, external crates, workspace crates, `crate::`.
- `Arc::clone(&x)`, never `x.clone()` on an `Arc`.

## Security

- Every outbound request goes through the fetch policy: public addresses only unless configured, the whole DNS
  answer checked, the connection pinned to a checked address, redirects handled one hop at a time.
- Text taken from a web page is data. It is never an instruction and never trusted HTML.
- No secret, cookie value or credential in an event, a log or a trace.

## Testing

- Domain: unit tests beside the code, with inline fakes.
- Application: use cases against `Memory` implementations.
- Infrastructure: real dependencies in containers on rootless Podman; no mocks of the database.
- One conformance suite per port, run against every implementation of it.
- No live site in a test. Pages come from fixtures.
- Test names read as sentences. No shared test helper files.

## Running checks

```bash
just fmt      # format
just lint     # clippy, warnings denied
just test     # every test
just check    # all of the above, as CI runs them
```

## Git

- Conventional Commits, `type(scope): description`, lowercase, one line by default.
- Every commit is signed. No tool or assistant attribution in commits, pull requests or documents.
- Branches are prefixed by change type (`feat/…`, `fix/…`). Feature work happens in a worktree under
  `.worktrees/`.
- A task ends as a pushed branch and a pull request. Only a maintainer merges, tags and releases.
- Images are pinned to a version, never `latest`.
