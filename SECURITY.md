# Security

## Report a vulnerability

Use [a private report](https://github.com/aboglioli/xplory/security/advisories/new) on GitHub. Do not open a public issue, pull request or
discussion about it before a fix is available.

Say which version or commit you tested, how it was configured, the smallest request that shows the problem and what an attacker gains.
Remove real keys, cookies and private addresses from what you send.

## Supported versions

There is no stable release yet. Fixes go to `main` only.

## What matters most

xplory opens addresses that its callers choose, drives a browser and runs their scripts. These are vulnerabilities:

- reaching a private, loopback or link-local address that the operator did not allow, through a plain request, a redirect, DNS, the browser
  or a proxy;
- leaving the script sandbox, or going past its limits of time, memory, calls or output;
- using a capability a key does not have, or reading what belongs to another key;
- sending the headers or cookies of a request to an origin it did not ask for;
- finding a key, a cookie or another secret in an answer, an event, a log or a trace.

These are not, on their own:

- a page that refuses to be read, or a wrong guess about a loading, sign-in or consent page;
- what an operator allowed in the configuration, such as a private address;
- a server or a debugging port of Chromium that was published without protection, against what `deploy/README.md` says.
