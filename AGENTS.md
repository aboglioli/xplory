# xplory

xplory is an open source, self-hosted service that reads the web for programs. This file holds the rules every
change keeps. It is for people and for coding agents alike.

## Workspace

| Crate | Holds |
|---|---|
| `crates/xplory-address` | web address value objects and the public-address classifier; pure, no I/O |
| `crates/xplory` | the library: every bounded context, embeddable in process |
| `crates/xplory-server` | the executable: HTTP API, operator commands, composition root |

Inside `crates/xplory/src` each bounded context is a module with four parts: `contract` (ids, event payloads, the
facade, and the requests and answers others may use), `domain`, `application` and `infrastructure`.

| Context | Owns |
|---|---|
| `access` | keys, capabilities, request limits and the daily cost ledger |
| `reading` | the destination policy, fetching, extraction, the read plan, the history of reads |
| `search` | web search |
| `browsing` | browser pages, sessions and cookie profiles |
| `scripting` | the script sandbox and stored programs |
| `watching` | watches, their checks and the notices they send |

`kernel` holds errors, the clock and ids; `event_log` and `postgres` hold the storage both share; `xplory_builder.rs`
is the one place that chooses implementations and builds every context from settings. An application that embeds the library
replaces any of them with its own through `Xplory::builder`; `Xplory::start` is the builder with none replaced.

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
- **Contexts are peers.** A context never imports another context's `domain` or `infrastructure`. It reaches
  another context through a port of its own, implemented by a `Local*` adapter in its `infrastructure`; those
  files and `xplory_builder.rs` are the only places that name another context's facade or application.
- **The layers are checked.** `just arch` (`crates/xplory/tests/architecture.rs`) fails on a path that crosses them, on a mechanism named
  outside `infrastructure` and on a facade named outside a `Local*` adapter. A new dependency is refused in `domain`, `contract` and
  `application` until the test admits it.
- **A rule holds for every caller.** What the API refuses, a program that embeds the library cannot build either: the rule is in
  the constructor of the value, and the handler only translates.
- **A repository saves in one transaction:** the state row, its version check and its events together. There
  is no unit of work across repositories.

## Known exceptions

- What a caller sends belongs to one origin, the home of the read (`OriginScope`): the address asked for, or the start of
  a batch with `follow`. `accept`, `accept-language` and `user-agent` are the only headers that leave it, in every adapter.
- Caller headers in a browser page are written by request interception (`ScopedHeaders`), never by a page-wide extra-headers setting, which would send them to every third party.
- A read request has five groups (`request`, `page`, `scope`, `select`, `limits`). `Part::profile` is the one table of the parts: the name, the
  ways that answer it and its traits. `ReadStep` says what each way does (`drives_a_page`, `reads_the_body`).
  `ReadPlan::for_request` combines `ReadNeeds`, `page.render`, the preference of the heuristic and the sources available to the caller. The same
  ordered plan determines the budget and the attempts, and `GET /v1/capabilities` publishes the ways through `DescribeWays`.
- Whether a page needs a browser is the opinion of a `ReadHeuristic`: `preferred_render` before reading, from the address, and `verdict` after
  it, from what was extracted. `None` is no opinion. An `Opinion` says whose it is in a trusted static identifier, and the trace of the read shows it as `chosen_by` and `judged_by`; a blank or control-bearing identifier is omitted. `FirstOpinionReadHeuristic` asks several in order and can hold another of itself. The builder
  asks an application's own first, then `SiteRules`, then `SignalReadHeuristic`, which holds the general rules and their limits. A heuristic
  never waits: one that learns answers from what it already holds in memory.
- `PageSignals` describe the document and `SelectionEvidence` what the selection found in it. An extractor that gives no signals does not turn the
  rules off: `Selection::extract` asks the `PageInspector` for them. `HtmlDocumentExtractor` gives them, so a page is parsed once.
- A heuristic advises and `ReadPlan` decides. No opinion overrides an explicit `page.render`, opens a browser the caller may not use, sends a
  document that is not a page to one, or doubts what a browser read. A changed verdict reaches a cached answer only when it expires.
- `PreparedRead::new` is the only way to turn a request into a page request, a plan and a cost. It holds the rules between the options and what the
  caller may do, so `ReadPage` only parses the selection and walks the plan. A rule about a new option goes there, or in the value it is about.
- A limit is written once, beside the rule that enforces it: the value it is about or, for the size of a batch or of an answer, the use case. `DescribeLimits` publishes it and `request_rules.rs` states it in the API description;
  a test fails when a fixed limit is not stated or differs.
- A profile is a `ProfileName` (`access::contract`) from the key to the page. Text becomes one where it enters. A stored key that names one no
  profile can have still works, without it.
- A way to get a page is a `PageSource`: `FetchPageSource` for the plain request, `LocalBrowserPageSource` for the browser. `ReadPage`
  walks the plan and never knows which one answers; the first source that takes a step gets it, and an application's own come first. A source
  is trusted: it keeps the destination policy and `robots.txt` itself, because `PageSources` cannot check a connection it does not see.
  `PageSources` refuses a page larger than the limit and a page without something the request asked for, and drops what the
  request did not ask for, whoever got it. A request without `timeout` leaves the time to the source.
- An `AcquiredPage` starts with `landed`, which refuses any status outside 2xx, and its document always has the address that answered. `FetchedDocument::is_success` uses the same definition. Nobody may reuse
  it until the source says who can (`reusable_by`).
- An extractor's output is admitted once by `ExtractionRequest::admit` before verdict, gate, metadata combination, snapshots or storage: only requested document parts survive, a requested part the extractor leaves out fails as `unsupported_content`, and unrequested notes, evidence and trail are dropped. Live parts (`http`, `file`, `screenshot`, `network`, `accessibility`) stay on the source and selection paths. A missing `PageSignals` is inspected; supplied signals are kept.
- Opening a page fails with a `RenderFailure`, which keeps the kind of the failure up to `reading`. Never read the kind from the text of an error.
- `PageAllowance` is the one limit on the size of a page: `limits.max_bytes` can lower `fetch.max_bytes`, never raise it, and every source receives
  the result. It holds the file as it was sent, or the document when a source gives only that. The text decoded from a sent file may be up to four
  times `fetch.max_bytes`, because a page in another encoding, a feed or a PDF legitimately grows when it becomes UTF-8 text.
- Direct reads, batches, link traversal, script reads and page watches use the same `ReadPage`; other contexts reach it through `ReadingFacade`.
  A watch asks for fresh content and decides what to compare, never how to acquire it. An open session already has a page: it uses the same `Selection` to extract and assess it
  without navigating again.
- The keys of `select` are the keys of `content`. A part is `true` or an object with its options (`Asked`, `AskedWith`); `false`, `null` and an
  object that sets nothing are refused, so there is one way to write each request. A new option goes inside the part it changes.
- Retention removes expired reads and their stored content without recording events: it is housekeeping, not
  a change a consumer could act on. Rows go first, in batches. Bodies go in a sweep that keeps every body a read still
  names and every body stored or reused lately, so a crash or a failed removal leaves nothing that the next sweep misses.
- Whoever spends holds the cost first: a use case asks `access::contract::Budget` for the most it may cost and settles what
  it spent. A dropped `CostHold` settles too, so a client that leaves does not read for free. The API only reports costs.
- A stored answer is found by a hash that carries whether the caller could render and, when the site sent something for
  one caller only (`Reuse::SameCaller`), its key. `ReadPlan::reuse_of` refuses a short answer when a later step could improve it,
  even if that step failed or ran out of time or budget. Do not put the budget in the cache key. Raise `ANSWER_FORM` when the stored form or meaning of
  an answer changes, so older answers are read again; they stay available by id.
- What is stored has its own types, apart from the answers of the API. `stored_answer.rs` names every field, so a field added to an answer does
  not compile until someone decides how it is stored. A stored watch keeps the request its owner sent beside the number of its form. A form this
  version does not know is refused, never guessed. A test holds one stored example of each: when it fails, raise the form and keep
  opening the older one.
- `limits.snapshot_chars` opts into a bounded prefix of each selected textual representation after extraction. A snapshot lives
  inside the stored answer, not in another cache. `GetRead` checks ownership before slicing it. It never navigates or charges again.
  It keeps the length of the whole part beside the prefix (`RetainedText`), so every slice says when the text went on.
- `timeout_ms` is one deadline for the whole read. A way that has no time left is skipped, and a thinner answer already
  found is kept.
- The daily cost ledger and the request limiter are counters, not aggregates, and record no events. The
  limiter lives in the memory of one process.
- `reading` publishes `DestinationAdmission` and `browsing` consumes it, while `reading` renders through
  `browsing`'s facade: the two depend on each other's `contract`, never on anything deeper.
- `robots.txt` is consulted only when `fetch.respect_robots` is on; it is off by default.
- In a browser, `robots.txt` is checked for the address a read or a `goto` names, not for what the page loads
  or navigates to afterwards; the destination policy still applies to every connection.
- A read stops at the first failure no other way could change (`ReadFailure::is_final`): a blocked address, a
  document that is not a page, a status such as 404. Only 403, 406, 429 and 503 are tried again in a browser,
  and an error status in the browser is a failure, never content.
- A site that describes its own addresses (`SiteMetadataResolver`) is asked before the page when metadata is
  wanted. `DescriptionRole` determines whether it can answer, provide a partial fallback, or only enrich a mandatory browser read.
  When it only enriches, what the page says wins and the description fills what is missing; otherwise the description wins.
- A port that may have several implementations exposes `name()`, and answers carry it as `kind:name`
  (`site:oembed`, `browser:cdp`, `site_resolver:oembed`, search `provider`, run `runtime`). The name comes
  from the adapter; the domain never spells one.
- A run of a script is not recorded in the history; the reads it makes are.
- A session read (`ReadOpenPage`) is not recorded, costs nothing beyond the session and returns its
  screenshot inline; a read stores its screenshot and answers the address that serves it.
- Answers kept for an `Idempotency-Key` live in the memory of one process, for a day, and only for `/batch`
  and `/run`; a restart forgets them, and the oldest leave when they fill 64 MiB. An answer too large to keep
  is remembered without its body: repeating it is a conflict, never a second run.
- Agents use the HTTP API through `skills/xplory/SKILL.md`; there is no Model Context Protocol endpoint.
- `XPLORY_URL` and `XPLORY_KEY` belong to clients. The server ignores them when it reads its own `XPLORY_*` settings.
- The `usage` object is added to JSON answers by the admission layer, and to the answer schemas of the
  description after it is generated; no DTO declares it. So is the `default` problem answer of every operation.
- Every answer an API test receives is checked against the served description, and so is every body the server takes: a field that
  is not described fails the test that saw it (`crates/xplory-server/src/api/tests/contract.rs`).
- A watch keeps its due notice in its own row and delivers it after the save, so a notice is sent at least once.
  Sending settles only the check it told about: a newer notice that became due meanwhile stays due.
  There is one due notice at a time: a newer change replaces one that was never sent, and a failure never does.
  Two servers on one database may both read a watched page; the version check keeps one of the two results.
- `select.fields` has one form per shape: text, list of one, object. Do not add a second way to write the same thing.
- A place that starts with `$` is a JSONPath and its root is the thing it is read in: the `data` part of a page, a JSON document,
  a value, or the JSON written in an element. A path may use `..` twice, and data too deep to search twice is `cut`.
- An answer leaves out what is not known; `null` only appears inside `fields`, in what a script or page returned, and nowhere else.
- An error names the exact option that was sent (`page.wait_for`, `reads[0].url`, `steps[1].url`), never its group. Its `reason` is one of
  `InvalidReason`, and a conflict names the other option in `conflicts_with`. A key written twice in one object is refused (`api/unique_keys.rs`).
- A trace step says why it did not answer in `reason`: a `Shortfall` or a `FailureCode`. The words are part of the contract; `detail` is not.
- For `SignalReadHeuristic`, an empty main area or empty list or table in the main area sends a page with scripts to the browser (`PageSignals::has_empty_main`, `has_empty_list`): a long menu is not content. So does an empty
  area named in `scope` (`has_unfilled_region`). A short text that says it is loading counts as empty; a page without scripts never does. A complete article is not sent to a browser only because a separate area asks for scripting.
- A partial site description is never reused. The site is not asked when that would leave too little to read the required page.
- `gated` is a note and never a failure of the read (`page_gate.rs`): it is a guess from a redirect or a short page with a password field. A
  watch takes it as a failed check.
- `placeholder` is the same kind of guess about a field, text or Markdown still showing a loading message. The value stays, and a watch
  takes it as a failed check. Dots at the end or the first word alone are not enough, a headline can have either;
  both together in a short text are. Trying a browser needs less proof than doubting a value (`loading_text.rs`).
- Selectors of a live page are checked by their shape (`selector_syntax.rs`), not against a list of known names: the browser may know a
  pseudo-class this code does not. Add no name there.
- What a request schema cannot say by its types is in `api/request_rules.rs`, and a test fails when a rule loses its place in the description.
- Keys and profiles have no endpoint. They are managed with the `xplory` command, so a leaked key cannot make another one.
- A session has one call: the whole request is checked, then its steps run, then the page is read, all under one lease of the session, so
  two calls never mix.
- `WatchedRead` is what a watch may ask of a page, checked when it is built and again when a row is restored. `WatchedSourceReader` only says what
  the source answered; `WatchedSource::observation_in` decides whether that can be compared. A row that cannot be restored is logged and left out
  of lists and checks, and never takes the place of another, so one watch never stops the others.
- `WatchedSource::without_secrets` is what leaves a watch, in its answers and in its events. Each option group hides its own secrets by naming every
  field, so a new option does not compile until someone decides.
- A watch compares exactly one thing: one part of `read.select`, or what the program in `run` returns. It never answers the values of headers,
  cookies and typed texts, nor the input of the program.
- No option of a request is ignored in silence: one that cannot apply is a `422`, and a selection that found nothing is a
  note in `notes`, beside `content`. `scope` prunes the page. Ancestors remain available for matching, never as results outside the included roots.
- The links a crawl follows (`trail`) are taken from the whole page, whatever `scope` and `select` keep, and never leave the crawl.
- Following links is an option of a batch, not a resource: `CrawlSite` is a part of `ReadPages`, and the history holds the pages, not the crawl.
- A frame of another site cannot be read or driven: the browser isolates it in another process. The error says so.
- A document that is not a page (PDF, JSON, text) never goes to the browser (`PageSignals::is_plain_text`).
- `file` is answered by `fetch` alone: what a browser renders is not what the site sent. It is served only as an
  attachment, never shown, because it is untrusted content on the origin of the web interface.
- A named proxy gets one policy proxy of its own, on the port after `browser.proxy_listen`, so a page rendered through it still
  passes the destination policy. The proxy resolves the name again, so the pinned address does not hold beyond it.
- The web interface is plain files in `crates/xplory-server/src/web`, embedded in the executable, with no build
  step and no dependency. It is a client of `/v1` like any other. Everything from a page is written as text, never
  as markup, and its content policy allows nothing from another origin.
- The body of a file or a screenshot is served as it was stored: the admission layer adds `usage` only to answers it generated (`StoredBytes`).

## How the API grows

The surface is 24 operations on 14 paths, and a test counts them. Before adding a path, find the place that already holds the idea:

| To add | Put it in |
|---|---|
| something else to take from a page | a key in `select`, and the same key in `content` |
| an option of one part | the object of that part |
| another way to follow links | an option of `follow` |
| bytes too large for JSON | a name in `/reads/{id}/{attachment}`, equal to its key in `select` |
| something to change in a watch | a field of `PATCH /watches/{id}` |
| something to do on a page | a `do` in `page.actions` and `steps` |
| a limit | `limits` of the request, and its maximum in `GET /capabilities` |
| administration of the server | a command of `xplory` |

A new path is for a new kind of thing with a life of its own. Work that outlives a request would be the first: a `jobs` resource that takes the
body of a batch or a run.

### Adding a part of a page

1. Add the key to `SelectOptions` and to `ReadContentDto`, and its variant to `Part` and `PartDto`.
2. Give it a row in `Part::profile`. The plan, the capabilities, `scope`, snapshots and sessions follow from that row.
3. Take it from the page in a file of its own, `html_<part>.rs`, and call it from `HtmlDocumentExtractor`; a live part comes from `BrowserPage`.
4. Say how it is stored in `stored_answer.rs`.

The compiler names every place that is missing, except the row being right: the tests of `requested_parts.rs` check what they can.

### Changing when a browser is opened

`crates/xplory/tests/fixtures/pages` holds pages written by hand, in `needs_a_browser` and `complete`. `page_corpus.rs` reads all of them and
lists the ones decided wrong in `KNOWN_MISSES`. Add the page that went wrong first, then change the heuristic. The list may only shrink, or the
pull request says what was traded for what.

## Naming

- An abstraction ends in its role: `ProgramRepository`, `SiteMetadataResolver`, `DocumentFetcher`.
- An implementation is that name prefixed by its mechanism: `PostgresProgramRepository`,
  `MemoryProgramRepository`, `ReqwestDocumentFetcher`.
- One implementation per file in a flat `infrastructure/` folder, the file named after the struct in snake
  case.
- No file or module named `utils`, `helpers`, `common`, `shared`, `types` or `misc`.
- Booleans start with `is_`, `has_`, `can_` or `should_`. Acronyms are words: `Id`, `Url`, `Http`.

## Code style

- **No comments.** Names, types and tests carry the meaning. No TODOs. `just arch` refuses them in production code; `///` is only for what the API description or the command help says.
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
- One conformance suite per port, run against every implementation of it. A new `BrowserEngine`, `WebSearcher` or `PageSource` starts by passing
  the suite of its port (`conformance.rs`, `page_source_tests.rs`).
- No live site in a test. Pages come from fixtures.
- Test names read as sentences. No shared test helper files.

## Running checks

```bash
just fmt      # format
just lint     # clippy, warnings denied
just arch     # the layers
just test     # every test, the layers included
just check    # all of the above, as CI runs them
just audit    # known vulnerabilities in the dependencies; needs cargo-audit, and CI runs it on its own
```

## Git

- Commits and pull request titles use Conventional Commits: `type(scope): description`, lowercase, one line.
  Use an imperative verb, omit the scope for cross-cutting changes and put `!` before `:` for breaking changes.
  Write the PR title as the squash commit subject, without a PR number. Example: `fix(reading): keep selections inside their scope`.
- In the PR body explain the problem, what changes for callers and how it was verified. Call out breaking changes,
  migration steps and any checks still pending.
- Every commit is signed. No tool or assistant attribution in commits, pull requests or documents.
- Branches are prefixed by change type (`feat/…`, `fix/…`). Feature work happens in a worktree under
  `.worktrees/`.
- A task ends as a pushed branch and a pull request. Only a maintainer merges, tags and releases.
- Images are pinned to a version, never `latest`.
