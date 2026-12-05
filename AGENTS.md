# Contributor and agent rules

Read [README.md](README.md) and the linked specs before changing code. Spec IDs (REQ-xxx, AC-xxx, TEST-xxx) are the source of truth; reference them in issues, PRs and test names.

## Workflow

- One GitHub issue per change. Branch from `main` as `<milestone>-<short-name>` (e.g. `01.01-workspace`) and open a PR that closes the issue.
- Write the acceptance tests for an AC before marking its feature complete.
- Before pushing: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace`, `cargo build --release`.
- Commit messages: Conventional Commits. No co-author or tool attribution trailers.
- Update the verification matrix in `specs/performance-and-tests.md` when evidence lands. Report unmeasured budgets as unverified and environment-dependent tests as skipped or not run.

## Engineering rules

- Keep the UI unprivileged. Privileged work goes through the typed helper; polkit owns authorization and expiry. No independent privilege timers, no sudo.
- Native, blocking, sorting and I/O work stays off the UI thread. Use bounded queues, short entity updates and shared immutable snapshots.
- Model unavailable, denied, stale and error data explicitly; never substitute zero.
- Fixture tests must run without elevation or special hardware. Do not claim native window or permission behavior from fixture-only tests.
- Keep hardware integrations, persistent recordings and remote networking in their scheduled milestones.
