# Contributing to cli-otel

Contributions are welcome. Open an issue describing the change before starting larger work.

## Before opening a pull request

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo test --no-default-features
cargo deny check licenses
```

## Rules

- Never export argument values, error messages, credentials or other user content.
  New attributes must be bounded and pass the allowlist.
- Keep the public API and the telemetry schema (`SCHEMA.md`) stable within a minor version;
  document changes in `CHANGELOG.md`.
- External contributors must sign the Contributor License Agreement when prompted on the PR.

Report security issues privately as described in [SECURITY.md](SECURITY.md), not in public issues.

## Releasing

First release (0.2.0), once only:

1. After approval, tag the reviewed commit locally: `git tag v0.2.0`.
2. Check out the tag and publish manually with a short-lived crates.io token:
   `git switch --detach v0.2.0 && cargo publish --locked`.
3. On crates.io, configure Trusted Publishing for `coralogix/cli-otel`, workflow
   `publish.yml`, environment `crates-io`. Create the protected `crates-io` environment
   in the GitHub repository settings.
4. Push the tag: `git push origin v0.2.0`. The publish job skips this tag.
5. Revoke the token used in step 2.

Later releases: bump `version` in `Cargo.toml`, run `cargo update -p cli-otel` and commit
the regenerated `Cargo.lock`, update `CHANGELOG.md`, merge, then push a matching `vX.Y.Z`
tag. The publish workflow checks the tag against `Cargo.toml` and
publishes through Trusted Publishing.
