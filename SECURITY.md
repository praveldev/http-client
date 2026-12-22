# Security policy

## Supported versions

`pravel-http-client` is in development and has no stable release. Only the latest state of the `main` branch gets security fixes.

## Report a vulnerability

Please do not open a public issue. Use [private vulnerability reporting](https://github.com/praveldev/http-client/security/advisories/new) on GitHub, which only the maintainers can read. Include:

- what an attacker can do, and what they need for it
- the smallest program or request that shows it
- the commit, the features you use and the version of Rust

We confirm the report, tell you whether we can reproduce it, and agree with you on when to publish it. You are named in the advisory unless you prefer not to be.

## What counts

Examples: a request that leaves the base URL it was given, an answer larger than the limit that is read anyway, a certificate that should be refused, and a header or a URL with a secret in an error, a log or `Debug` output.

The key in `tests/fixtures` belongs to a self-signed test certificate for `localhost`. It protects nothing and is public on purpose.
