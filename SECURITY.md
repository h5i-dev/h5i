# Security policy

h5i is a Rust framework for building applications and firmware whose kernels
are formally verified in Lean 4. Security reports may concern the framework,
its proof claims, or the CLI.

## Supported versions

Security fixes land on `main` first and may ship in a patch release. Older
releases are not maintained automatically. Use `main` or the latest release.

## Report a vulnerability

Use [GitHub's private vulnerability reporting](https://github.com/nocompiler-dev/h5i/security/advisories/new).
If that is unavailable, open a public issue requesting a private contact path
without including exploit details.

Please include the affected version or commit, build features, platform, steps
to reproduce with fake credentials, the expected security boundary, and the
observed behavior. Do not attach real secrets or private source.

Maintainers will triage the report, prepare a fix, and disclose it once users
have an upgrade path. A regression test may follow the release if publishing it
earlier would expose a working exploit.

## Security boundaries

The proofs cover the extracted kernel and the framework's extracted components
(HTTP/1.1 parsing, SQL compilation, the reply JSON writer, bearer tokens).
The rest is trusted and listed as assumptions in
[`docs/design/design-app-trust.md`](docs/design/design-app-trust.md). A
mismatch between a proof's claim and what the code does is a security issue.

The optional GPU adapters are checked through shared semantics and
differential tests; GPU execution is not formally proved. Keep validation and
state changes on the verified application path. See
[GPU design](docs/design/design-app-executors.md).

Changes to these boundaries should test both allowed behavior and rejection of
malformed or unauthorized input. Document any change to a proof assumption or
user-visible guarantee in the same pull request.

`h5i ui` binds loopback, answers only GETs, and requires a random token
carried in the printed URL; the page trades it for a `SameSite=Strict`
cookie. A way to read the console without the token, or to make it change
anything, is a security issue.

`h5i app` runs Charon, Aeneas, Lake and Cargo on the project you point it at,
with your privileges. Running it on an untrusted project runs that project's
build scripts.
