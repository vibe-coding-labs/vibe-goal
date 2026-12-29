# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-30

### Added
- Open-source collaboration surface: `CONTRIBUTING.md`, `SECURITY.md`,
  `CODE_OF_CONDUCT.md`, a pull-request template and issue templates
  (`bug_report.yml`, `feature_request.yml`, `config.yml`). Both READMEs gained an
  "Issues, contributions and security" section and link to these documents; a
  unit test now also asserts README.md and README.zh-CN.md keep the same number of
  top-level sections.
- `tests/public_hygiene.rs` guard: fails when tracked files or commit identities
  contain credential shapes, internal/loopback IP literals, a personal
  email/username or internal-repository wording.
- Prompt-stated budgets: `goal plan` recognises rounds / tokens / duration written in the goal text
  (`100 轮`, `5m tokens`, `4 小时`, `500 万 token`, `1.5 hours`, embedded `--turns/--tokens/--minutes`)
  and records them with `origin=prompt`; `start` without flags inherits them, explicit flags override
  one axis at a time. `status` shows where the budget came from.
- "When to stop" balancing: `stop_advice` ranks task completion > budget utilisation (≥80%) >
  stalled turns, emitting one `【预算平衡】` line in both continuation prompts (nothing when there is
  no budget and progress is healthy); `report` and `retro.md` gained a **budget utilisation** section
  with the early-stop saving. Method written into the `/vibe-goal` slash command, `help` and
  `docs/guides/2026-12-29-budget-and-stopping.md`.
- Multi-CLI isolation analysis: the session-isolation chain is documented end to end and compared against Codex CLI (same Stop/SessionStart payload shape, verified on 0.153.4), Gemini CLI, Qwen Code, OpenCode and Cursor CLI/Aider. The plan is protocol-family based (Codex/Qwen reusable, Gemini translated, OpenCode plugin shim, no-hook CLIs stay tmux-level) rather than one adapter per tool. See [vibe-anchor docs/audits/2026-12-29-session-isolation.md](https://github.com/vibe-coding-labs/vibe-anchor/blob/main/docs/audits/2026-12-29-session-isolation.md).
- Release pipeline: `.github/workflows/release.yml` builds on `v*` tags for
  `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` (cross),
  `aarch64-apple-darwin` and `x86_64-apple-darwin`, publishes
  `vibe-goal-<version>-<target>.tar.gz` bundles with `SHA256SUMS`, build
  provenance attestations and `install.sh` attached, so `VIBE_GOAL_MODE=release`
  works straight from the repository.

### Initial extraction

- Initial extraction from `vibe-anchor` as a standalone `vibe-goal` binary and
  repository.
- Goal engine: plan, task phases/methodologies, turns/tokens/minutes budgets,
  evidence per acceptance criterion, validate rounds, Stop hook continuation,
  SessionStart injection, rotate/handoff and watchdog recovery.
- `vibe-goal install` / `uninstall`: installs the `/vibe-goal` slash command,
  Stop and SessionStart hooks in `~/.claude/settings.json`, and the
  `vibe-goal-watchdog` systemd user timer.
- Bridge subcommands for `vibe-anchor`: `kickoff --dir D --session S
  [--session-id ID]`, `human-attach --dir D --session S [--session-id ID]
  [--pid P] [--dry-run]`, `human-detach --dir D --session S [--session-id ID]
  [--pid P]`.
- Per-session goal state under `.vibe-anchor/goal/sessions/<session_id>/`
  (`state.json`, `handoff.md`, `archive/`, `report.md`, `retro.md`,
  `review-<task>.md`); global `--session-id` on every subcommand, session
  identity from `CLAUDE_CODE_SESSION_ID` or the hook JSON `session_id`.
- End-to-end test proving two sessions in the same project stay isolated under
  concurrent evidence, state updates and Stop hooks.

### Fixed

- CI: the watchdog end-to-end test now locates the built `vibe-goal` CLI by walking up
  from the test executable to the target profile directory, so `cargo test --release`
  passes whether cargo places the test harness in `target/<profile>/deps/` or
  `target/<profile>/build/<pkg>/<hash>/out/` (as newer toolchains do).
- `watchdog` compares project directories physically as well as literally: on macOS
  `/var` is a symlink to `/private/var`, so `goal watchdog` (whose `current_dir()` is the
  resolved path) matched none of the registry records holding the user-typed path and
  drove nothing. The scope check, pane `@va_dir` checks and the registry-mismatch guard
  now resolve symlinks/`..` before deciding a record belongs to another project.
- Same-project Claude Code sessions no longer share one goal state: hooks
  (`hook`, `session-start`), CLI commands, `clear`, `rotate`, `kickoff`,
  `human-attach`, `human-detach` and `watchdog` now read/write/drive only the
  target session, and refuse ambiguous or mismatched cross-session targets.
  `watchdog` handles multiple sessions in the same directory independently
  (deduplicated by `(dir, session_id)`).
- Legacy single-file `.vibe-anchor/goal/state.json` is migrated once into the
  owning session's directory instead of being shared by every session.
- Removed dead hook rebind helper and unreachable legacy guard; hooks now
  resolve a session only through its own state directory, plus
  `claim_cleared_session_for_hook` (empty session id + same tmux, rejects
  ambiguous candidates and never steals a live session).
- A residual legacy root `state.json` is cleaned when the owning session
  directory already exists (without overwriting its state/report); docs for
  prompts/help/handoff/report now point at `sessions/<session_id>/...`.
- `install.sh` (source/release modes with `VIBE_GOAL_*` options) and CI.
