# Security Policy

## Supported versions

| Version | Supported |
| ------- | --------- |
| 0.1.x   | ✅        |

## Reporting a vulnerability

Please **do not** report security vulnerabilities through public GitHub
issues. Use one of these private channels instead:

1. GitHub private vulnerability reporting:
   open the repository's **Security → Report a vulnerability** tab at
   <https://github.com/vibe-coding-labs/vibe-goal/security/advisories/new>;
2. If that is unavailable, contact the maintainers through the
   <https://github.com/vibe-coding-labs> organization profile.

Please include:

- a description of the vulnerability and its impact;
- steps to reproduce (proof-of-concept if available);
- affected version (`vibe-goal --version`) and platform.

## What to expect

- We acknowledge reports within 3 business days.
- We will keep you updated on progress and coordinate a disclosure timeline.
- Once a fix is released we will credit you unless you prefer to stay
  anonymous.

## Release integrity

Release binaries published on GitHub are built by the
`.github/workflows/release.yml` workflow and accompanied by `SHA256SUMS` and
GitHub build provenance attestations. `install.sh` verifies the SHA-256 digest
before placing a binary in `~/.local/bin`.

## Scope

In scope: the `vibe-goal` binary, `install.sh`, the release workflow, and
issues such as command injection through goal text, task titles or validate
commands, unsafe file permissions of generated hook scripts, credential leaks
in state files or the watchdog log, and unintended network egress.

Out of scope: vulnerabilities in third-party AI CLIs (Claude Code, Codex CLI,
Gemini CLI, Qwen Code, OpenCode), `tmux`, or `cargo` dependencies without a
demonstrated impact on vibe-goal, and attacks that require local root access.
`vibe-goal` runs `validate` commands from goal state on your machine by design;
only start goals whose validate commands you trust.
