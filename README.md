# vibe-goal

[![CI](https://github.com/vibe-coding-labs/vibe-goal/actions/workflows/ci.yml/badge.svg)](https://github.com/vibe-coding-labs/vibe-goal/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/vibe-coding-labs/vibe-goal)](https://github.com/vibe-coding-labs/vibe-goal/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**Goal-driven autonomous execution for Claude Code** — decompose a goal into tasks, enforce budgets (turns / tokens / minutes), require evidence for every acceptance criterion, and keep the session running with Stop hooks and a watchdog.

[简体中文](README.zh-CN.md) · [Website](https://vibe-coding-labs.github.io/vibe-goal/)

`vibe-goal` is the goal engine extracted from [vibe-anchor](https://github.com/vibe-coding-labs/vibe-anchor/). It is maintained as its own repository and binary; `vibe-anchor goal ...` delegates to it, and both tools share the same per-project state root (`.vibe-anchor/goal/`), with one isolated state tree per Claude Code session under `sessions/<session_id>/`.

## Why a separate repository

The workspace is split into two repositories with clear responsibilities:

- **vibe-anchor** — tmux session anchoring, attach/detach, registry, TUI, screenshots, `ensure` timer. It does not embed the goal engine anymore.
- **vibe-goal** — the goal engine: plan → tasks → phases → budgets → evidence gates → validate rounds → Stop hook continuation → rotate/handoff → watchdog.

`vibe-anchor` exposes `vibe-anchor goal ...` as a thin subprocess bridge to `vibe-goal`; if the `vibe-goal` binary is missing it prints an install hint. Running the hooks (`vibe-goal hook`, `vibe-goal session-start`, `vibe-goal human-detach --dir ... --session ...`) or the watchdog directly works without `vibe-anchor`.

State lives in the project directory under `.vibe-anchor/goal/sessions/<session_id>/` (`state.json`, `handoff.md`, `archive/`, `report.md`, `retro.md`, `review-<task>.md`, ...). Each Claude Code session has its own state tree, so multiple sessions in the same project never read, write or drive each other's goal. Both tools share these files without a database or daemon.

### Other AI CLIs

Hooks are wired for Claude Code today (`install` writes `~/.claude/settings.json`). The isolation model itself is CLI-agnostic: session identity comes from the hook payload first (`session_id`), then from `CLAUDE_CODE_SESSION_ID`, and every state file is keyed by that normalized id. Codex CLI's `$CODEX_HOME/hooks.json` uses the same Stop/SessionStart payload shape (verified against Codex CLI 0.153.4: `decision: "block"` continues the turn, `SessionStart` `additionalContext` reaches the model, `codex resume` keeps the same session id), so Codex support is an install-target and hook-trust step rather than a rewrite; Gemini CLI and Qwen Code need their response fields translated, and OpenCode needs a plugin shim. The full audited chain, the comparison table and the per-family adaptation plan live in [vibe-anchor docs/audits/2026-12-29-session-isolation.md](https://github.com/vibe-coding-labs/vibe-anchor/blob/main/docs/audits/2026-12-29-session-isolation.md).

## Issues, contributions and security

- Found a bug or want a feature? Open an issue with the provided templates — they ask for the version, OS, AI CLI and the state file excerpt (redacted).
- Want to send code? Read [CONTRIBUTING.md](CONTRIBUTING.md); `main` is protected by CI (fmt, clippy, tests on Linux and macOS).
- Found a vulnerability? Report it privately through [SECURITY.md](SECURITY.md) — never in a public issue.
- Community expectations are in the [Code of Conduct](CODE_OF_CONDUCT.md).

## Install

### One-prompt install for Claude

```text
Install vibe-goal on this machine for me.
1. Clone https://github.com/vibe-coding-labs/vibe-goal into ~/github/vibe-coding-labs/vibe-goal (or download the latest release) and run ./install.sh from the repo root (it builds with cargo and links the binary into ~/.local/bin/vibe-goal).
2. Run `vibe-goal install` to add the /vibe-goal slash command plus the Stop and SessionStart hooks to ~/.claude/settings.json (idempotent), and enable the vibe-goal-watchdog systemd user timer (every 2 minutes).
3. Confirm `vibe-goal --version` and `vibe-goal status` work.
```

### Prebuilt binaries (no Rust toolchain needed)

Every tagged release ships `tar.gz` bundles for `x86_64`/`aarch64` Linux and macOS plus
a `SHA256SUMS` file. `install.sh` runs in `release` mode when it does not sit in a source
tree: it resolves the latest tag, downloads the bundle for your platform, verifies it
against `SHA256SUMS` and installs the binary.

```bash
curl -fsSLO https://github.com/vibe-coding-labs/vibe-goal/releases/latest/download/install.sh
VIBE_GOAL_MODE=release bash install.sh
```

Pin a version with `VIBE_GOAL_VERSION=v0.1.0`; releases are listed at
<https://github.com/vibe-coding-labs/vibe-goal/releases>.

### From source

```bash
git clone git@github.com:vibe-coding-labs/vibe-goal.git
cd vibe-goal
./install.sh
```

`install.sh` reads `VIBE_GOAL_MODE=auto|source|release` (auto: source when `Cargo.toml` + `src/main.rs` exist, otherwise release), `VIBE_GOAL_INSTALL_DIR` (default `~/.local/bin`), `VIBE_GOAL_NO_INSTALL=1` and `VIBE_GOAL_NO_DOCTOR=1`. Requirements: Rust toolchain (edition 2024) for source builds, `tmux` at runtime.

## Quick start

```bash
vibe-goal install                 # install /vibe-goal slash command + Stop/SessionStart hooks + watchdog timer
vibe-goal plan "build the todo API"
vibe-goal task-add --title "API" --desc "..." --criteria "tests pass;;docs updated" \
  --validate "cargo test" --methodology standard --kind feat --risk medium
vibe-goal approve
vibe-goal start --turns 100 --tokens 5m --minutes 4h
vibe-goal status
vibe-goal evidence --criterion 1 "tests pass: cargo test --release output 74 passed exit 0"
vibe-goal finish
```

Inside Claude Code, the slash command accepts the goal directly:

```text
/vibe-goal build the todo API      → plan → research → tasks → start → work immediately
/vibe-goal plan <goal>             → create goal + 3~8 tasks
/vibe-goal start [--turns N] [--tokens N] [--minutes N]
- `vibe-goal insights` shows goal history, completion rate and evidence stats across projects.
/vibe-goal status | current | evidence --criterion N "..." | finish | achieve | block "reason"
/vibe-goal phase [list|next|note|skip|reset] | review | retro | verify | audit | insights
```

When invoked through the bridge the same commands are available as `vibe-anchor goal <subcommand>`.

## Goal lifecycle

`draft` → `approved` → `pursuing` → (`paused` ↔ `pursuing`) → `achieved` | `unmet` | `budget-limited`.

- `start` auto-approves a draft goal and writes a baseline from the latest transcript.
- `pause` / `resume` (optionally with `--dir D`) pause automatic continuation; `extend` raises the budget.
- `abandon` ends a goal as `unmet`; `clear` removes the state for the current directory and current session only.
- On `achieved`, a delivery report (`.vibe-anchor/goal/sessions/<session_id>/report.md`) and a retro (`retro.md`) are generated; `goal report [--print]` regenerates it anytime.

## Budgets

Three independent dimensions, `0` = unlimited:

- `--turns N` — continuation rounds.
- `--tokens N` (`5000000`, `5m`, `500k`) — cumulative `input + output + cache_creation + cache_read`, deduplicated by `message.id` so split assistant records are counted once. The sum includes cache_read (the dominant cost).
- `--minutes N` (`240`, `240m`, `4h`) — wall-clock minutes, paused time excluded.

Any axis exhausted → `budget-limited`; `goal extend` adds budget and re-evaluates. `status` and continuation prompts show all three percentages and warn at ≥80%.

**Your prompt already states the budget.** `goal plan` scans the goal text, so `100 rounds`,
`5m tokens`, `4 hours`, `500 万 token` or `1.5 hours` become turns/tokens/minutes automatically
(origin recorded as `prompt`); a plain `goal start` inherits them and explicit
`--turns/--tokens/--minutes` override one axis at a time. See
[docs/guides/2026-12-29-budget-and-stopping.md](docs/guides/2026-12-29-budget-and-stopping.md).

**When to stop.** Finishing early is delivery, not laziness — burning the remaining budget on
nobody's work is the real waste. Continuation prompts decide by three signals, in order:
(1) current task evidenced + phases done → `finish` immediately; (2) an axis ≥80% while the task
is unfinished → wrap up first, `extend` only with a stated reason; (3) ≥5 turns without progress
under a limited budget → change approach or `block`. With no budget and healthy progress, nothing
is printed (zero extra tokens). `report` and `retro.md` show a **budget utilisation** section with
the early-stop saving (`early-stopped 60 turns (60% saved)`).

## Evidence and validation gates

- Every acceptance criterion needs evidence: `goal evidence --criterion N "note"` (can pass several `--criterion N "note"` pairs in one call) or `<evidence criterion="N" note="..."/>` tags in the reply (the Stop hook records them with zero CLI calls).
- Evidence must contain a real anchor (existing file:line / command / output number), be at least 8 characters, and not be filler (`done`, `ok`, `完成`, `通过`); repeated or near-duplicate sentences are rejected.
- `validate` runs in the project directory. `achieve` runs it again and rejects on failure; passing rounds must be consecutive (`min_validate_rounds`: 2 by default, 3 for strict, 1 for light). Only the first pass is auto-recorded; later criteria still need real evidence.
- `goal verify` is a read-only self-check (phases / evidence / validate / review artifact / strict gate) printing PASS/FAIL.

## Phases and methodologies

`task-add --methodology <name>` or `--phases "a;;b;;c"` attaches a phase sequence:

- `standard`: research → plan → implement → review → verify → retro
- `tdd`: red → green → refactor → review
- `debug`: reproduce → hypothesis → fix → regression → verify
- `refactor`: baseline → step → verify
- `review`: checklist → findings → fix → verify
- `light`: implement → verify

`goal phase list|next [note]|note <note>|skip <reason>|reset` advances phases. `achieve` is rejected until phases pass; `review` requires a fresh `review-<task>.md` from `goal review`; `verify` requires validate to have passed. Gate strength is derived from kind/risk: `high`/`fix`/`security` → strict (no phase may be skipped, 3 validate rounds), `low`/`docs`/`chore` → light, otherwise standard.

## Token cost control

1. **Lightweight continuation prompt** — the Stop hook uses a compact prompt (~600 chars); the full guide only appears once at SessionStart and `goal start`. `GOAL_PROMPT=full` or `state.compact_prompt=false` reverts.
2. **Automatic context compaction** — sessions started by vibe-anchor export `CLAUDE_CODE_AUTO_COMPACT_WINDOW` (`[limits] auto_compact_window`, default 100000).
3. **`start` context check + no rotate retry** — `goal start` warns when the transcript context exceeds the rotate threshold; a rejected `goal rotate` tells you not to retry until detaching.
4. **Batched management commands** — `<evidence criterion="N" note="..."/>` tags, one batch `goal evidence`, `goal phase next --all`, and `goal finish` (validate to the required rounds → remaining phases incl. review → evidence gate → achieve → next task) collapse close-out into 1–2 calls.

## Context rotate and handoff

When context ≥ 100k tokens (`GOAL_ROTATE_CONTEXT_TOKENS` overrides) or the transcript ≥ 40 MiB, prompts and status show 【上下文将满】. `goal rotate` archives the old transcript to `.vibe-anchor/goal/sessions/<session_id>/archive/`, writes `.vibe-anchor/goal/sessions/<session_id>/handoff.md` (goal / current task / criteria / evidence / next steps), clears the transcript baseline, then rebuilds the managed tmux session with a clean context (`--va-fresh`, no `--continue`). Rotate locates the session by `--session-id`, by tmux session binding, or by the calling `/proc` session; an explicit `--session-id` that does not exist is refused instead of falling back to another session. The new session's SessionStart/Stop prompt starts with 【先读交接记录】 and points to `handoff.md`. Rotate is refused while a client is attached or the session is in `hold` mode.

## logs: operation and runtime logs, viewing and rotation

Every operation and runtime record has a complete log you can inspect, bounded by rotation and disk caps:

- **`goal.log`** (`~/.local/state/vibe-goal/goal.log`, JSON Lines): records subcommand calls (`cmd`), goal process history (`history`), validate results, Stop hook decisions (`hook`), watchdog actions, and transcript archive / pruning (`archive`). Rotates to `goal.log.1..N` per `[logging]` `goal_log_mb` / `goal_log_keep`; shards beyond the keep count drop the oldest.
- **`goal-watchdog.log`** (`~/.local/state/vibe-goal/goal-watchdog.log`): watchdog text log, rotated by `watchdog_log_mb` / `watchdog_log_keep`.
- **`events.log`** (`~/.local/state/vibe-anchor/events.log`, shared with vibe-anchor): session-level events (`goal.human-detach`, `goal.rotate`, ...), rotated by `events_log_mb` / `events_log_keep`.
- **Total cap**: when `goal.log` + `goal-watchdog.log` (including all rotated shards) exceed `max_total_mb`, the oldest shards are deleted first until within the cap; the main file is never deleted.
- **Archive retention**: each `sessions/<session_id>/archive/` directory is pruned oldest-first by modification time and always keeps at least the newest file; bounded by `archive_keep` (count) and `archive_max_mb` (total size), applied on every archive (`rotate`) and on manual `logs --prune`.

Viewing and pruning:

```bash
vibe-goal logs                      # current project, last 50 entries (merges goal.log + rotated shards)
vibe-goal logs --tail 0 --all       # all projects, all entries
vibe-goal logs --event watchdog --goal <id> --session <id> --cmd start --json
vibe-goal logs --outcome err,timeout --since 2h        # filter by outcome and time window (epoch / YYYY-MM-DD / 10m,2h,1d)
vibe-goal logs --grep rotate --until "2027-01-02 12:00"  # case-insensitive substring over string fields; date-only --until ends at 23:59:59
vibe-goal logs --events --tail 20   # shared events.log (session-level events) including rotated shards
vibe-goal logs --summary --json     # aggregate matched entries: event counts, cmd success rate & duration, error top, time range
vibe-goal logs --watchdog           # view goal-watchdog.log (including shards)
vibe-goal logs --stats [--json] [--all]   # per-log / archive usage and limits (units_note, stats_extra)
vibe-goal logs --prune [--all] [--json]   # prune old archives now and print freed count / bytes
```

Readable output carries the operation-loop fields: `cmd` lines show the `sub` name (falling back to `cmd` on old records), `exit=<code>` when present, plus `goal=` / `session=` when non-empty; `validate` lines render `outcome=timeout` as `timeout（超时）` and append non-empty `goal=` / `session=` / `cursor=`. `vibe-goal insights` adds an operation-log section built from the whole `goal.log` (`log_events`, `cmd_outcomes`, `cmd_success_rate`, `slowest_cmds`, `errors_top`, `recent_errors` in `--json`).

Thresholds and keep counts come from the `[logging]` table in `~/.config/vibe-anchor/config.toml` (`VIBE_ANCHOR_CONFIG` overrides the path); defaults are backward compatible:

```toml
[logging]
goal_log_mb = 10
goal_log_keep = 3
events_log_mb = 10
events_log_keep = 3
watchdog_log_mb = 10
watchdog_log_keep = 3
archive_keep = 3
archive_max_mb = 256
max_total_mb = 80
```

`0` disables the corresponding limit (size threshold `0` = no size rotation; keep/count `0` = keep no shards / no count-based pruning; total cap `0` = unlimited); archives always keep at least the newest file. See
[docs/guides/2027-01-02-goal-logs-and-rotation.md](docs/guides/2027-01-02-goal-logs-and-rotation.md) (Chinese).

## Watchdog

`goal watchdog [--loop] [--auto] [--all] [--once] [--iterations N] [--stall-secs N]`:

- Defaults to the current project; `--all` scans every registered project (the systemd timer uses `--once --auto --all`). Multiple sessions in the same directory are handled independently (deduplicated by `(dir, session_id)`, each nudged/rotated in its own tmux pane); JSON output entries carry both `session` and `session_id`.
- `dead` / `missing` → report (or rebuild with `--auto`), `idle` past the stall threshold → deliver a continuation prompt, `waiting` → `needs-human`.
- `--auto` rebuilds dead sessions, auto-rotates idle sessions whose transcript exceeded the rotate threshold, and writes non-ok entries to `~/.local/state/vibe-goal/goal-watchdog.log`.
- Retrying API states (503 / retrying) are never nudged, interrupted or rotated. Delivery is deduplicated by digest with backoff; repeated no-progress nudges auto-pause the goal (`paused_by=nudge-stalled`).

## Hooks and integration

`vibe-goal install` writes:

- `~/.claude/commands/vibe-goal.md` — the `/vibe-goal` slash command.
- `~/.claude/settings.json` — Stop hook `'<bin>' hook` with timeout 130s (validate can run up to 120s) and SessionStart hook `'<bin>' session-start`.
- `~/.config/systemd/user/vibe-goal-watchdog.{service,timer}` — every 2 minutes `watchdog --once --auto --all`.

`vibe-goal uninstall` removes the slash command and both hooks (Stop / SessionStart).

With vibe-anchor:

- `vibe-anchor start --no-attach` injects a short 「立即开工」 prompt into that session when its pursuing goal exists (via `vibe-goal kickoff --dir <dir> --session <tmux> --session-id <claude-session-id>`).
- `vibe-anchor attach` pauses that session's pursuing goal (`paused_by=human-attached`, `vibe-goal human-attach --dir <dir> --session <tmux> --session-id <claude-session-id> --pid <pane-pid>`); the tmux `client-detached` hook calls `vibe-goal human-detach --dir <dir> --session <tmux> --pid <pane-pid>` to resume it after the last client leaves. Stale `client-detached` hooks that do not pass `--session` are reported by `vibe-anchor doctor` and upgraded on the next attach or `vibe-anchor doctor --fix`.
- `vibe-anchor goal <args>` executes `vibe-goal <args>` in the current directory.

## Files and state

| Path | Purpose |
| --- | --- |
| `.vibe-anchor/goal/sessions/<session_id>/state.json` | goal state, one per Claude Code session (`.vibe-anchor/.gitignore` ignores `*`) |
| `.vibe-anchor/goal/sessions/<session_id>/handoff.md` | rotate handoff record |
| `.vibe-anchor/goal/sessions/<session_id>/archive/` | archived old transcripts (pruned by `archive_keep` / `archive_max_mb`, always keeping at least the newest file) |
| `.vibe-anchor/goal/sessions/<session_id>/report.md`, `retro.md`, `review-<task>.md`, `audit.json` | deliverables |
| `~/.local/state/vibe-goal/goal.log` (+ `.1..N` rotation shards) | structured operation/runtime log (JSON Lines; default 10 MiB × 3) |
| `~/.local/state/vibe-goal/goal-watchdog.log` (+ `.1..N` rotation shards) | watchdog text log (default 10 MiB × 3; together with `goal.log` capped by `max_total_mb`, default 80 MiB) |
| `~/.local/state/vibe-anchor/events.log` (+ `.1..N` rotation shards) | shared event log (JSON Lines; default 10 MiB × 3) |

State reads/writes hold `state.lock` (flock) with read-modify-write inside the lock; slow validate runs outside the lock and merges inside; artifacts use unique temp files + atomic rename. Project isolation: subdirectories redirect to the nearest project root, upward lookup stops at the `.git` boundary.

### Session isolation layout

```text
.vibe-anchor/goal/
  sessions/
    <session_id>/
      state.json        # goal state for this Claude Code session
      handoff.md        # rotate handoff
      archive/          # archived transcripts (retention rules: see the logs section)
      report.md / retro.md / review-<task>.md
```

- The session id comes from the global `--session-id <id>` flag (accepted by every subcommand), `--session-id` on hook/bridge commands, the `CLAUDE_CODE_SESSION_ID` environment variable, or the `session_id` field of the Claude Code hook JSON input (`hook` / `session-start`).
- All writes for a session are serialized by that session's `state.lock` (flock) under `sessions/<session_id>/`; two sessions writing concurrently never interleave or overwrite each other's evidence, tasks or budgets.
- A legacy single-file `.vibe-anchor/goal/state.json` from older versions is migrated once into `sessions/<session_id>/` of the session that owns it on first access; the root file is then removed (a residual root file is cleaned without overwriting an existing session state/report).
- Prompts, handoff, report and help point at the session-scoped paths (`.vibe-anchor/goal/sessions/<session_id>/...`), never the shared root.
- `watchdog`, `kickoff`, `human-attach`, `human-detach` and `rotate` resolve the target session by explicit `--session-id` / `--session` / `--pid`, and refuse ambiguous or mismatched targets when several sessions exist in the same project.

### Website

`website/` is the product site (TypeScript + React + Vite) at <https://vibe-coding-labs.github.io/vibe-goal/>.
It builds from source with no external runtime requests (fonts and icons are bundled):

```bash
cd website
npm ci
npm test            # star cache / badge unit tests
npm run build       # tsc + vite + dist guards (no external hosts, content present)
```

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets
cargo test --release --locked
cargo build --release --locked
```

Repository-level guards run inside `cargo test`:

- `tests/docs_layout.rs` keeps `docs/` category-organised (index-only root, dated slugs, every doc linked).
- `tests/public_hygiene.rs` fails when tracked files or commit identities contain credential shapes, internal/loopback IPs, personal email/username or internal-repository wording.

Behaviour changes need a test; see [CONTRIBUTING.md](CONTRIBUTING.md) for the full checklist and where long-lived documents go.

## License

MIT — see [LICENSE](LICENSE).
