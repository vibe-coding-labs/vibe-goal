# vibe-goal

[![CI](https://github.com/vibe-coding-labs/vibe-goal/actions/workflows/ci.yml/badge.svg)](https://github.com/vibe-coding-labs/vibe-goal/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/vibe-coding-labs/vibe-goal)](https://github.com/vibe-coding-labs/vibe-goal/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**为 Claude Code 提供目标驱动的持续执行能力** —— 把目标拆解为可验收任务，按 turns / tokens / 分钟三轴限制预算，每条验收标准都要有真实证据，用 Stop hook 自动续跑、用 watchdog 兜底恢复。

[English](README.md) · [官网](https://vibe-coding-labs.github.io/vibe-goal/)

`vibe-goal` 是从 [vibe-anchor](https://github.com/vibe-coding-labs/vibe-anchor/) 拆分出来的 goal 引擎，独立仓库、独立二进制维护；`vibe-anchor goal ...` 会委托给它，两者共用同一套项目级状态根目录（`.vibe-anchor/goal/`），并按 Claude Code 会话在 `sessions/<session_id>/` 下各自隔离。

## 为什么拆成两个仓库

工作区拆成职责清晰的两个仓库：

- **vibe-anchor** —— tmux 会话锚定、attach/detach、registry、TUI、截图、`ensure` 定时器；不再内置 goal 引擎。
- **vibe-goal** —— goal 引擎：plan → 任务 → 阶段 → 预算 → 证据门禁 → validate 轮数 → Stop hook 续跑 → rotate/handoff → watchdog。

`vibe-anchor` 通过薄子进程桥提供 `vibe-anchor goal ...`；找不到 `vibe-goal` 二进制时打印安装提示。直接运行 hook（`vibe-goal hook`、`vibe-goal session-start`、`vibe-goal human-detach --dir ... --session ...`）或 watchdog 不需要 `vibe-anchor`。

状态保存在项目目录的 `.vibe-anchor/goal/sessions/<session_id>/` 下（`state.json`、`handoff.md`、`archive/`、`report.md`、`retro.md`、`review-<task>.md` 等）。每个 Claude Code 会话拥有独立状态树，同一项目里的多个会话互不读写、互不驱动对方的 goal；两个工具共用这些文件，不依赖数据库或常驻进程。

### 其他 AI CLI

目前 `install` 只为 Claude Code 接线（写 `~/.claude/settings.json`）。隔离模型本身与 CLI 无关：会话身份优先取 hook payload 的 `session_id`，其次取 `CLAUDE_CODE_SESSION_ID`，所有状态文件都按规范化后的会话 ID 归档。Codex CLI 的 `$CODEX_HOME/hooks.json` 使用同构的 Stop/SessionStart payload（已用 Codex CLI 0.153.4 实测：`decision:"block"` 能续跑、SessionStart 的 `additionalContext` 能进模型上下文、`codex resume` 保持同一会话 ID），所以 Codex 支持是「写 install 目标 + hook 信任」的步骤，不是重写；Gemini CLI 与 Qwen Code 需要翻译响应字段，OpenCode 需要插件 shim。逐环审计链路、对比表与按协议族的适配方案见 [vibe-anchor 的 docs/audits/2026-12-29-session-isolation.md](https://github.com/vibe-coding-labs/vibe-anchor/blob/main/docs/audits/2026-12-29-session-isolation.md)。

## 问题反馈、贡献与安全

- 发现 bug 或想要新功能：用仓库自带 issue 模板提交，模板会要版本、操作系统、AI CLI 和状态文件片段（请去掉敏感内容）。
- 想贡献代码：先读 [CONTRIBUTING.md](CONTRIBUTING.md)；`main` 受 CI 保护（Linux/macOS 上跑 fmt、clippy、测试）。
- 发现安全漏洞：按 [SECURITY.md](SECURITY.md) 私下报告，不要开公开 issue。
- 社区行为准则见 [Code of Conduct](CODE_OF_CONDUCT.md)。

## 安装

### 一键复制给 Claude 的安装提示词

```text
帮我在这台机器上安装 vibe-goal：
1. 把 https://github.com/vibe-coding-labs/vibe-goal 克隆到 ~/github/vibe-coding-labs/vibe-goal（或下载最新 release），在仓库根目录执行 ./install.sh（用 cargo 构建并把二进制链接到 ~/.local/bin/vibe-goal）。
2. 运行 `vibe-goal install`，把 /vibe-goal 斜线命令、Stop 与 SessionStart hooks 写入 ~/.claude/settings.json（幂等），并启用 vibe-goal-watchdog systemd 用户定时器（每 2 分钟）。
3. 确认 `vibe-goal --version` 与 `vibe-goal status` 可用。
```

### 预编译二进制（无需 Rust 工具链）

每个 tag 的 Release 都附带 `x86_64`/`aarch64` Linux 与 macOS 的 `tar.gz` 包和 `SHA256SUMS`。
脚本不在源码树里时 `install.sh` 自动走 `release` 模式：解析最新 tag、下载对应平台的包、
按 `SHA256SUMS` 校验后安装二进制。

```bash
curl -fsSLO https://github.com/vibe-coding-labs/vibe-goal/releases/latest/download/install.sh
VIBE_GOAL_MODE=release bash install.sh
```

用 `VIBE_GOAL_VERSION=v0.1.0` 固定版本；Release 列表见
<https://github.com/vibe-coding-labs/vibe-goal/releases>。

### 从源码安装

```bash
git clone git@github.com:vibe-coding-labs/vibe-goal.git
cd vibe-goal
./install.sh
```

`install.sh` 读取 `VIBE_GOAL_MODE=auto|source|release`（auto：仓库里有 `Cargo.toml` + `src/main.rs` 走 source，否则走 release）、`VIBE_GOAL_INSTALL_DIR`（默认 `~/.local/bin`）、`VIBE_GOAL_NO_INSTALL=1`、`VIBE_GOAL_NO_DOCTOR=1`。依赖：源码构建需要 Rust 工具链（edition 2024），运行时需要 `tmux`。

## 快速开始

```bash
vibe-goal install                 # 安装 /vibe-goal 斜线命令 + Stop/SessionStart hooks + watchdog 定时器
vibe-goal plan "build the todo API"
vibe-goal task-add --title "API" --desc "..." --criteria "tests pass;;docs updated" \
  --validate "cargo test" --methodology standard --kind feat --risk medium
vibe-goal approve
vibe-goal start --turns 100 --tokens 5m --minutes 4h
vibe-goal status
vibe-goal evidence --criterion 1 "tests pass: cargo test --release output 74 passed exit 0"
vibe-goal finish
```

在 Claude Code 里，斜线命令可直接接收目标：

```text
/vibe-goal build the todo API      → plan → 调研 → 拆任务 → start → 立刻开工
/vibe-goal plan <目标>             → 创建 goal + 3~8 个任务
/vibe-goal start [--turns N] [--tokens N] [--minutes N]
- `vibe-goal insights` 查看跨项目的 goal 历史、完成率与证据统计。
/vibe-goal status | current | evidence --criterion N "..." | finish | achieve | block "原因"
/vibe-goal phase [list|next|note|skip|reset] | review | retro | verify | audit | insights
```

经由桥接调用时，同样的子命令可用 `vibe-anchor goal <子命令>`。

## goal 生命周期

`draft` → `approved` → `pursuing` →（`paused` ↔ `pursuing`）→ `achieved` | `unmet` | `budget-limited`。

- `start` 会自动 approve draft goal，并用最新 transcript 定预算基线。
- `pause` / `resume`（可加 `--dir D`）暂停自动续跑；`extend` 追加预算。
- `abandon` 以 `unmet` 结束；`clear` 只清除当前目录当前会话的 goal 状态。
- goal 达成（`achieved`）时自动生成交付报告（`.vibe-anchor/goal/sessions/<session_id>/report.md`）与复盘（`retro.md`）；`goal report [--print]` 可随时重生成。

## 预算

三个独立维度，`0` = 不设上限：

- `--turns N` —— 续跑轮次。
- `--tokens N`（`5000000`、`5m`、`500k`）—— 累计 `input + output + cache_creation + cache_read`，按 `message.id` 去重（同一条 assistant 消息拆成多条记录也只计一次）；包含 cache_read（大头）。
- `--minutes N`（`240`、`240m`、`4h`）—— 墙钟分钟，暂停时间不计。

任一轴耗尽 → `budget-limited`；`goal extend` 追加预算并重新评估。`status` 与续跑提示显示三轴百分比，≥80% 给出警告。

**提示词里写过的预算会自动识别。** `goal plan` 会扫描目标文本：`100 轮`、`5m tokens`、`4 小时`、
`500 万 token`、`1.5 小时` 这类写法直接变成 turns/tokens/minutes（来源记 `prompt`），`goal start`
不带参数就沿用，显式 `--turns/--tokens/--minutes` 逐轴覆盖。详见
[docs/guides/2026-12-29-budget-and-stopping.md](docs/guides/2026-12-29-budget-and-stopping.md)。

**何时停。** 早停是交付，不是偷懒——把剩余预算花在没人要的工作上才是浪费。续跑提示按三个信号
依次判断：(1) 当前任务证据齐且阶段完成 → 立刻 `finish`；(2) 某轴 ≥80% 而任务没收尾 → 先收尾，
确实不够才 `extend` 并说明理由；(3) 有预算上限且连续 ≥5 轮无进展 → 换方案或 `block`。无预算且
进展正常时不输出任何提示（零额外 token）。`report` 与达成时的 `retro.md` 有「## 预算利用率」段，
写明早停收益（如「早停 60 轮（节省 60%）」）。

## 证据与 validate 门禁

- 每条验收标准都需要证据：`goal evidence --criterion N "说明"`（一条命令可带多组 `--criterion N "说明"`）或在回复里写 `<evidence criterion="N" note="..."/>` 标签（Stop hook 自动记录，0 次 CLI 调用）。
- 证据必须带真实锚点（存在的 文件:行号 / 命令 / 输出数字）、不少于 8 个字符、不能是敷衍词（`done`、`ok`、`完成`、`通过`）；重复或近重复的句子会被拒绝。
- `validate` 在项目目录执行。`achieve` 会同步再跑一次，失败即拒绝；通过轮数必须连续（`min_validate_rounds`：默认 2，strict 3，light 1）。只有第一轮通过会自动记录，之后的验收标准仍需真证据。
- `goal verify` 是只读自检（阶段 / 证据 / validate / 审查产物 / strict 门控），逐项打印 PASS/FAIL。

## 阶段与方法论

`task-add --methodology <名称>` 或 `--phases "a;;b;;c"` 给任务挂阶段序列：

- `standard`：research → plan → implement → review → verify → retro
- `tdd`：red → green → refactor → review
- `debug`：reproduce → hypothesis → fix → regression → verify
- `refactor`：baseline → step → verify
- `review`：checklist → findings → fix → verify
- `light`：implement → verify

`goal phase list|next [说明]|note <说明>|skip <原因>|reset` 推进阶段。阶段没走完 `achieve` 会被拒；`review` 需要由 `goal review` 生成的新鲜 `review-<task>.md`；`verify` 要求 validate 已通过。门控强度由 kind/risk 推导：`high`/`fix`/`security` → strict（任何阶段不可跳、validate 3 轮），`low`/`docs`/`chore` → light，其余 → standard。

## 省 token（四层控制）

1. **轻量续跑提示** —— Stop hook 默认用紧凑版（约 600 字符）；完整指南只在 SessionStart 与 `goal start` 输出一次。`GOAL_PROMPT=full` 或 `state.compact_prompt=false` 回退。
2. **上下文自动压缩** —— vibe-anchor 启动的会话会导出 `CLAUDE_CODE_AUTO_COMPACT_WINDOW`（`[limits] auto_compact_window`，默认 100000）。
3. **`start` 上下文体检 + rotate 被拒不重试** —— `goal start` 在当前 transcript 上下文超过 rotate 阈值时告警；rotate 被拒（有人连接 / hold）会明确提示不要重试，分离后再 rotate。
4. **管理命令批量收尾** —— `<evidence criterion="N" note="..."/>` 标签、一条批量 `goal evidence`、`goal phase next --all`、`goal finish`（跑满 validate 连续轮数 → 剩余阶段含 review → 证据门禁 → achieve 推进下一任务）把收尾压成 1~2 次调用。

## 上下文 rotate 与 handoff

上下文 ≥ 100k tokens（`GOAL_ROTATE_CONTEXT_TOKENS` 可覆盖）或 transcript ≥ 40 MiB 时，续跑提示与 status 会给出【上下文将满】。`goal rotate` 会把旧 transcript 归档到 `.vibe-anchor/goal/sessions/<session_id>/archive/`，写 `.vibe-anchor/goal/sessions/<session_id>/handoff.md`（目标 / 当前任务 / 验收标准 / 证据 / 下一步），清空 transcript 基线，然后用干净上下文重建托管 tmux 会话（`--va-fresh`，不带 `--continue`）。rotate 按 `--session-id`、tmux 会话绑定或调用进程的 `/proc` 会话定位目标；显式 `--session-id` 找不到时直接拒绝，不会回退到其它会话。新会话的 SessionStart/Stop 提示以【先读交接记录】开头并指向 `handoff.md`。有人连接或会话处于 `hold` 模式时拒绝 rotate。

## logs：操作与运行日志、查看与轮转

所有操作与运行记录都有完整日志可查，并受轮转与磁盘上限约束：

- **`goal.log`**（`~/.local/state/vibe-goal/goal.log`，JSON Lines）：记录子命令调用（`cmd`）、goal 过程历史（`history`）、validate 结果、Stop hook 决策（`hook`）、watchdog 动作、transcript 归档与清理（`archive`）。按 `[logging]` 的 `goal_log_mb` / `goal_log_keep` 轮转为 `goal.log.1..N`，超出份数删最旧分片。
- **`goal-watchdog.log`**（`~/.local/state/vibe-goal/goal-watchdog.log`）：watchdog 的文本日志，按 `watchdog_log_mb` / `watchdog_log_keep` 同样轮转。
- **`events.log`**（`~/.local/state/vibe-anchor/events.log`，与 vibe-anchor 共享）：会话级事件（`goal.human-detach`、`goal.rotate` 等），按 `events_log_mb` / `events_log_keep` 轮转。
- **总上限**：`goal.log` 与 `goal-watchdog.log`（含全部轮转分片）合计超过 `max_total_mb` 时，从最旧分片删起直到不超限；主文件不会被删。
- **归档保留**：每个 `sessions/<session_id>/archive/` 目录按修改时间从最旧开始清理，始终至少保留最新 1 份；受 `archive_keep`（份数）与 `archive_max_mb`（总大小）限制，在每次归档（`rotate`）与手动 `logs --prune` 时执行。

查看与清理：

```bash
vibe-goal logs                      # 当前项目最近 50 条（合并读取 goal.log 及轮转分片）
vibe-goal logs --tail 0 --all       # 全部项目、全部记录
vibe-goal logs --event watchdog --goal <id> --session <id> --cmd start --json
vibe-goal logs --outcome err,timeout --since 2h        # 按结果与时间窗口过滤（epoch / YYYY-MM-DD / 10m、2h、1d）
vibe-goal logs --grep rotate --until "2027-01-02 12:00"  # 对字符串字段做不区分大小写子串匹配；--until 只给日期截止到当天 23:59:59
vibe-goal logs --events --tail 20   # 查看共享的 events.log（会话级事件，含轮转分片）
vibe-goal logs --summary --json     # 汇总匹配结果：事件次数、cmd 成功率与耗时、错误 Top、时间范围
vibe-goal logs --watchdog           # 查看 goal-watchdog.log（含分片）
vibe-goal logs --stats [--json] [--all]   # 各日志/归档占用与上限（含 units_note、stats_extra）
vibe-goal logs --prune [--all] [--json]   # 立即清理旧归档，打印释放份数/字节
```

可读输出带上操作闭环字段：`cmd` 行显示 `sub`（旧记录回退 `cmd`）、有退出码时显示 `exit=<退出码>`，以及非空的 `goal=` / `session=`；`validate` 行把 `outcome=timeout` 显示为 `timeout（超时）`，并追加非空的 `goal=` / `session=` / `cursor=`。`vibe-goal insights` 还会读取整个 `goal.log` 输出「操作日志统计（goal.log）」段（`--json` 新增 `log_events`、`cmd_outcomes`、`cmd_success_rate`、`slowest_cmds`、`errors_top`、`recent_errors`）。

阈值与份数来自 `~/.config/vibe-anchor/config.toml` 的 `[logging]`（`VIBE_ANCHOR_CONFIG` 可改路径）；缺省与旧版本兼容：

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

`0` 表示禁用对应限制（大小阈值 `0` = 不按大小轮转；`keep`/份数 `0` = 不保留分片/不按份数清理；总上限 `0` = 不限制）；归档无论怎么配都至少保留最新 1 份。详见
[docs/guides/2027-01-02-goal-logs-and-rotation.md](docs/guides/2027-01-02-goal-logs-and-rotation.md)。

## watchdog 兜底

`goal watchdog [--loop] [--auto] [--all] [--once] [--iterations N] [--stall-secs N]`：

- 默认只处理当前项目；`--all` 扫描所有 registry 项目（systemd 定时器使用 `--once --auto --all`）。同一目录下的多个会话按 `(dir, session_id)` 去重并各自独立处理（各自在自己的 tmux pane 里 nudge / rotate），JSON 输出条目同时带 `session` 与 `session_id`。
- `dead` / `missing` → 报告（`--auto` 自动重建）；`idle` 超过停滞阈值 → 投递续跑提示；`waiting` → `needs-human`。
- `--auto` 重建死会话、对 transcript 超阈值的空闲会话自动 rotate，并把非 ok 条目写入 `~/.local/state/vibe-goal/goal-watchdog.log`。
- API retrying 状态（503 / retrying）不投递、不打断、不 rotate。投递按 digest 去重并退避；连续无进展 nudge 达到上限会自动暂停 goal（`paused_by=nudge-stalled`）。

## hooks 与集成

`vibe-goal install` 会写入：

- `~/.claude/commands/vibe-goal.md` —— `/vibe-goal` 斜线命令。
- `~/.claude/settings.json` —— Stop hook `'<bin>' hook`（timeout 130s，validate 最长 120s）与 SessionStart hook `'<bin>' session-start`。
- `~/.config/systemd/user/vibe-goal-watchdog.{service,timer}` —— 每 2 分钟执行 `watchdog --once --auto --all`。

`vibe-goal uninstall` 移除斜线命令与两个 hook（Stop / SessionStart）。

与 vibe-anchor 的配合：

- `vibe-anchor start --no-attach` 在该会话有 pursuing goal 时通过 `vibe-goal kickoff --dir <目录> --session <tmux> --session-id <claude-session-id>` 投递一条短「立即开工」指令。
- `vibe-anchor attach` 只暂停该会话 pursuing 的 goal（`paused_by=human-attached`，`vibe-goal human-attach --dir <目录> --session <tmux> --session-id <claude-session-id> --pid <pane-pid>`）；tmux `client-detached` hook 在最后一个客户端离开后调用 `vibe-goal human-detach --dir <目录> --session <tmux> --pid <pane-pid>` 恢复。未带 `--session` 的旧 `client-detached` hook 会被 `vibe-anchor doctor` 报告，并在下次 attach 或 `vibe-anchor doctor --fix` 时自动升级。
- `vibe-anchor goal <args>` 在当前目录执行 `vibe-goal <args>`。

## 文件与状态

| 路径 | 用途 |
| --- | --- |
| `.vibe-anchor/goal/sessions/<session_id>/state.json` | goal 状态（每个 Claude Code 会话一份；`.vibe-anchor/.gitignore` 忽略 `*`） |
| `.vibe-anchor/goal/sessions/<session_id>/handoff.md` | rotate 交接记录 |
| `.vibe-anchor/goal/sessions/<session_id>/archive/` | 归档的旧 transcript（按 `archive_keep` / `archive_max_mb` 清理，始终保留最新 1 份） |
| `.vibe-anchor/goal/sessions/<session_id>/report.md`、`retro.md`、`review-<task>.md` | 交付产物 |
| `~/.local/state/vibe-goal/goal.log`（+ `.1..N` 轮转分片） | 结构化操作/运行日志（JSON Lines；默认 10 MiB × 3 份） |
| `~/.local/state/vibe-goal/goal-watchdog.log`（+ `.1..N` 轮转分片） | watchdog 文本日志（默认 10 MiB × 3 份；与 `goal.log` 合计不超过 `max_total_mb`，默认 80 MiB） |
| `~/.local/state/vibe-anchor/events.log`（+ `.1..N` 轮转分片） | 共享事件日志（JSON Lines；默认 10 MiB × 3 份） |

state 读写持 `state.lock`（flock），锁内读-改-写；慢 validate 在锁外跑、锁内合并；产物用唯一临时文件 + 原子 rename。项目隔离：子目录会归到最近的项目根，向上查找不越过 `.git` 边界。

### 会话隔离布局

```text
.vibe-anchor/goal/
  sessions/
    <session_id>/
      state.json        # 该 Claude Code 会话的 goal 状态
      handoff.md        # rotate 交接
      archive/          # 归档的旧 transcript（保留规则见 logs 一节）
      report.md / retro.md / review-<task>.md
```

- 会话 ID 来源：全局 `--session-id <id>` 参数（所有子命令都接受）、`hook`/桥接命令的 `--session-id`、环境变量 `CLAUDE_CODE_SESSION_ID`，或 Claude Code hook JSON 输入里的 `session_id`（`hook` / `session-start`）。
- 同一会话的所有写入由 `sessions/<session_id>/` 下的 `state.lock`（flock）串行化；两个会话并发写入不会互相交错或覆盖对方的证据、任务与预算。
- 旧版本遗留的单份 `.vibe-anchor/goal/state.json` 在首次访问时按归属一次性迁移到对应会话的 `sessions/<session_id>/`，迁移后根目录旧 state 会被移除（残留根文件清理时不覆盖会话目录里已有的 state/report）。
- 续跑提示、handoff、report 与 help 文案全部指向会话级路径（`.vibe-anchor/goal/sessions/<session_id>/...`），不再引用共享根目录。
- `watchdog`、`kickoff`、`human-attach`、`human-detach`、`rotate` 按显式 `--session-id` / `--session` / `--pid` 定位目标会话，同一项目存在多个会话时对歧义或错配目标直接拒绝。

### 官网

`website/` 是产品官网（TypeScript + React + Vite），线上地址 <https://vibe-coding-labs.github.io/vibe-goal/>。
字体与图标全部随产物打包，运行时不发任何外部请求：

```bash
cd website
npm ci
npm test            # star 缓存 / 徽标单测
npm run build       # tsc + vite + 产物守卫（零外部主机、内容齐备）
```

## 开发

```bash
cargo fmt --all -- --check
cargo clippy --all-targets
cargo test --release --locked
cargo build --release --locked
```

仓库级守卫随 `cargo test` 一起跑：

- `tests/docs_layout.rs`：保证 `docs/` 按类别归档（根目录只有索引、日期 slug、每篇都进索引）。
- `tests/public_hygiene.rs`：工作区文件或提交身份里出现凭据形态、内网/回环 IP、个人邮箱或用户名、内部仓库措辞就失败。

行为变更要带测试；完整清单与长期文档的存放规则见 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 许可证

MIT —— 见 [LICENSE](LICENSE)。
