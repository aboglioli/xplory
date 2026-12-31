# Releasing xplory

Only a maintainer merges, tags or publishes a release. A candidate is for testing on disposable or backed-up data. A green build
is not an endorsement of every deployment. Record the candidate, commit, Docker-compatible image digests, host and results for each rehearsal.

## Prepare the candidate

1. Review the diff since the last candidate. Freeze new features; review destination admission, scoped credentials,
   caller isolation, sandbox limits, budget settlement, retention and sensitive logging for each changed path. Check open
   security reports privately. Treat a reproducible authorization, data loss or resource-limit defect as a blocker.
2. Use Python 3.11+ and `just version 0.1.0-rc.1` with the intended SemVer **without** `v`. Review `git diff`: only the
   Cargo workspace, its three local packages in the lockfile and the three Quadlet image pins should change. `just version-check`
   checks those files without writing. Update the changelog, README status and supported versions separately. Document any
   incompatible API, configuration, schema or data changes. Keep released migration files immutable; use forward migrations.
3. Run `just check`, `just endurance`, `just audit` and `just licences`. Review all advisories, including allowed warnings.
   For the first candidate the maintenance warnings are `chrono` (RUSTSEC-2026-0543, direct and transitive) and `ttf-parser`
   (RUSTSEC-2026-0192 via `pdf-extract` and `lopdf`). Review upstream updates before stable. The MIT project licence does not
   replace dependency licences. Review the normal/build inventory including MPL-2.0 `cssparser`, `cssparser-macros`, `dtoa-short`
   and `selectors`, preserve attribution and check source availability and redistribution obligations for both images, including
   OS packages and fonts. A dependency list and a vulnerability scan are not licence clearance.
4. Run `just images` and `just rehearse` on a rootless Podman host. Rehearsal starts temporary containers with no external
   network or published ports. It uses the pinned PostgreSQL and SearXNG images, creates new credentials and a separate database,
   checks authenticated API access, the web UI, a session login fixture and a named cookie profile, then restores a database dump
   and body volume into fresh stores. It never imports the operator's environment file or connects to their database.
   CI runs the same rehearsal with clean builds, plus the live-view checks and scans. Also follow [the installation guide](deploy/README.md)
   on a clean systemd user account: Quadlet generation alone cannot verify service startup, reboot or permissions.
5. Require pull requests and successful `check`, `audit` and `images` statuses on `main`. Protect `v*` tags against updates and
   deletion and restrict creation to maintainers. Enable private vulnerability reports and dependency alerts. The workflows have
   no schedule, so triage alerts even when there are no PRs. Repository settings are managed separately from this checkout.

## Publish

Update the candidate branch with `main` before merging. The release must have the same tree as the reviewed PR head,
with a successful `check`, `audit` and `images` run on that head. If the base changes or conflicts are resolved at merge,
prepare a new PR and test the actual release tree. After merging, use a clean, up-to-date `main` and verify the tag name.
The tag itself triggers publication, even if a release is still a draft.

```bash
git fetch origin &&
  test -z "$(git status --porcelain)" &&
  test "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" &&
  GITHUB_REPOSITORY=aboglioli/xplory bash .github/build/reviewed.sh &&
  python3 .github/build/version.py --tag v0.1.0-rc.1 &&
  git tag -s v0.1.0-rc.1 -m 'v0.1.0-rc.1' &&
  git push origin refs/tags/v0.1.0-rc.1
```

- `build` requires a commit reachable from `main` and an exact match to the workspace version. It scans the archives it publishes.
  Registry tags omit `v` and replace the SemVer `+` delimiter with `_`. There is no floating tag.
- Both packages must be public. On a separate clean Linux amd64 host, pull `ghcr.io/aboglioli/xplory` and
  `ghcr.io/aboglioli/xplory-chromium` with the candidate tag and **without registry credentials**. Check both OCI revision labels,
  capture the registry digests and run `just rehearse` from the corresponding checkout **without** running `just images` first.
- Publish a GitHub **prerelease** for an RC, alpha or beta. Include image names and digests, supported platform, installation,
  configuration migration, limits, known issues and feedback requests. The release event skips a fully published revision.
  Do not use the stable release checkbox for a candidate.
- If a push failed halfway through, inspect the registry and rerun the **whole** build for the same commit. Do not overwrite,
  move or delete a public version. A conflicting revision or a broken candidate requires a new version and tag.

## Before calling a version stable

Record actual results, skips and failures. A local fixture does not establish real service delivery or production capacity.

- **Load and recovery:** run `just soak 10` first, then `just soak 1000` on a dedicated host. Each cycle sends ten uncached
  HTTP reads, a rendered read, a session open/close and a script against a local fixture. It reports cycle percentiles and checks
  browser permits. Separately exercise the snapshot benchmark and concurrent cancellation, limits, expired sessions and browser
  restarts during navigation and screenshots. Monitor memory and CPU over time, file descriptors, PostgreSQL connections, storage,
  page slots, errors and cleanup. Check that resource use returns to a steady level after load and actions are not replayed.
- **Content and API:** check malformed HTML, delayed DOM, Unicode and encoding expansion, gzip, JSON, scoped fields, snapshots,
  RSS/Atom, binary attachments and readable, oversized and invalid PDFs. Verify meaningful failures, caps, cache isolation and
  ownership through the installed interface as well as the browser UI and agent skill.
- **Interactive use:** test an operator login in a managed session via authenticated noVNC, cookie reuse across restarts and
  profile isolation. This is one shared desktop, not a per-key remote desktop. Cookie profiles do not save all browser storage.
- **Integrations:** with explicit authorization, test a real search, an upstream proxy, OTLP collector, ntfy and signed webhook
  delivery. Exercise temporary failure, retry after restart and coalescing. Inspect redacted logs and metrics. The offline test
  checks SearXNG availability, not external search results. Use test accounts and disposable notification destinations only.
- **Operations:** verify a fresh installation from published images on a clean rootless systemd user account, boot and reboot
  ordering, authenticated restore on separate storage, upgrade from the last published candidate (none exists before the first
  stable candidate), restart, key revocation, rollback from matching backups, retention and deletion. Document all known
  limitations. No outstanding critical security issue, data-loss regression or unbounded resource growth in tested workloads is acceptable.

For `0.1.0`, repeat the release process with the final workspace version, new immutable images and a non-prerelease GitHub release.
A stable 0.x release is a supported snapshot of the documented behavior, not a promise that the API is frozen through 1.0.
