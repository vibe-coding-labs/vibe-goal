# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Initial extraction from `vibe-anchor` as a standalone `vibe-goal` binary and
  repository (private preview).
- Goal engine: plan, task phases/methodologies, turns/tokens/minutes budgets,
  evidence per acceptance criterion, validate rounds, Stop hook continuation,
  SessionStart injection, rotate/handoff and watchdog recovery.
- `vibe-goal install` / `uninstall`: installs the `/vibe-goal` slash command,
  Stop and SessionStart hooks in `~/.claude/settings.json`, and the
  `vibe-goal-watchdog` systemd user timer.
- Bridge subcommands for `vibe-anchor`: `kickoff --dir D`,
  `human-attach --dir D --session S [--dry-run]`, `human-detach --dir D`.
- `install.sh` (source/release modes with `VIBE_GOAL_*` options) and CI.
