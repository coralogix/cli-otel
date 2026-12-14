# CLI Telemetry Schema (v0.1)

`cli-otel` emits a single `INTERNAL` span per invocation.

## Span name

- `<executable>`
- `<executable> <subcommand> [<subcommand> ...] [<flag> ...]` when canonical names are known

No raw argv values are used in the span name.

## Status and error

- Exit code `0`: OTel status remains unset
- Exit code nonzero: OTel status is `ERROR`, `error.type` is set to a bounded category

`error.type` categories used by the library:
- `argument_parse`
- `error` (fallback)

## Required OpenTelemetry fields

These use `opentelemetry-semantic-conventions` constants:

- `process.executable.name` (`PROCESS_EXECUTABLE_NAME`)
- `process.pid` (`PROCESS_PID`)
- `process.exit.code` (`PROCESS_EXIT_CODE`)

## Optional OpenTelemetry fields

- `process.command_args` (`PROCESS_COMMAND_ARGS`): sanitized canonical executable/subcommand/flag names
- `process.interactive`: whether standard input is connected to a terminal
- `service.name` / `service.version` on the resource
- `app.installation.id` / `cli.installation.method` when supplied by the caller
- `os.type` / `host.arch` detected by the library
- `error.type` on failed invocations
- `cli.ci.provider` when a known CI provider environment is detected
- `cli.agent.name` when a known AI coding agent environment is detected
- `cli.agent.session.id` for a supported agent session with an allowed installation ID; a pseudonymous SHA-256 hash
- `gen_ai.agent.id` when a known AI coding agent environment is detected

## Generic CLI fields

- `cli.termination.reason` (`completed`, `cancelled`, `timeout`, `signal`)
- `cli.command`: canonical subcommand path, including the recognized safe prefix on parse exits
- `cli.flags`: canonical flag names after a successful parse (long names preferred when available); help exits include a normalized `--help` marker
- `cli.ci.provider` (for example `github_actions` or `gitlab_ci`)
- `cli.agent.name` (for example `claude-code` or `cursor-agent`)
- `cli.account.id`: an array of positive numeric customer account IDs supplied by the application
- `cli.user.id`: an array of application-supplied SHA-256 pseudonymous user identifiers; not anonymous data
- `cli.account_user.id`: explicit `account_id:user_id` pairs from the same profile, for multi-profile attribution
- `cli.auth.method` and `cli.credential.storage` when explicitly registered and recorded by the application; callers define bounded values

The library does not define vendor-specific attribute namespaces, ingress headers, or
default allowlists. Applications add those through `record_attribute` and the
configuration hooks.

## Privacy

Resource, command, and extension attributes are filtered by the configured allowlist before
export. Applications should not record raw argv values, credentials, query text
or profile names.
