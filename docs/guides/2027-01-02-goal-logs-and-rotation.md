# vibe-goal 日志与轮转：记录什么、怎么查、怎么限制磁盘占用

2027-01-02。这份文档说明 vibe-goal 的几类日志各自记什么、用什么命令查看、磁盘占用如何轮转和清理，以及怎么用 `~/.config/vibe-anchor/config.toml` 的 `[logging]` 段调整默认值。

一句话概括：所有操作与运行记录都落成可读的 JSON Lines 或文本日志，用 `vibe-goal logs` 查看、`logs --stats` 看占用、`logs --prune` 手动清理；磁盘占用由三组轮转 + 归档保留 + 总上限兜底，默认值保持保守且兼容。

## 记录哪些事件

### 1. `goal.log`（结构化操作 / 运行日志，JSON Lines）

路径：`~/.local/state/vibe-goal/goal.log`（`VIBE_GOAL_STATE_DIR` 或 `XDG_STATE_HOME` 可改）。

每行一个 JSON 对象，公共字段有 `ts`、`time`、`pid`、`ppid`、`role`（`claude` / `human`）、`caller_session`、`argv`（敏感值脱敏为 `***`）、`event`、`detail` 以及各事件自己的 `extra` 字段：

| 事件 `event` | 写入时机 | 典型 `extra` 字段 |
| --- | --- | --- |
| `cmd` | 任意子命令被调用（`plan`、`task-add`、`start`、`evidence`、`phase`、`finish`、`rotate`、`watchdog`、`hook`、`logs` 等） | `cmd`、`sub`（显式命令名，与 `cmd` 同值）、`outcome`（`ok` / `err`）、`duration_ms`、`dir`、`goal_id`、`session_id`、`argv_sanitized`、`exit_code`（成功时的退出码，数值）、`error`（失败时） |
| `history` | goal 过程事件（计划创建、任务添加、开始、证据、阶段推进、达成、复盘等） | `note`、`ts`、`dir`、`goal_id`、`session_id`、`cursor` |
| `validate` | 执行 `validate` 命令后 | `dir`、`cmd`、`outcome`（`passed` / `failed` / `timeout`）、`duration_ms`、`summary`、`goal_id`、`session_id`、`cursor` |
| `hook` | Stop hook 每轮决策 | `decision`（`turn` / `achieved` / `unmet` / `budget-limited` / `auto-paused`）、`dir`、`cursor` |
| `watchdog` | 看门狗自动动作；默认只记 non-ok，`--verbose` 连 `ok` 也记 | `action`（`nudged` / `rotated` / `dead` / `ok` …）、`auto`、`dir`、`goal_id`、`session_id`、`session`、`cursor`、`note` |
| `archive` | transcript 归档（`rotate` / `archive_transcript_*`）或 `logs --prune` 清理旧归档 | `dir`、`goal_id`、`session_id`、`archived`、`archive_bytes`、`removed`、`removed_bytes`、`keep`、`max_bytes`、`op`（`prune`） |

### 2. `goal-watchdog.log`（看门狗文本日志）

路径：`~/.local/state/vibe-goal/goal-watchdog.log`。

每行格式 `[时间] <项目目录> <会话> <动作> <cursor> — <说明>`，由 `watchdog --auto` 写入；`vibe-goal logs --watchdog` 查看（会合并轮转分片）。

### 3. `events.log`（与 vibe-anchor 共享的会话级事件日志，JSON Lines）

路径：`~/.local/state/vibe-anchor/events.log`（`VIBE_ANCHOR_STATE_DIR` 或 `XDG_STATE_HOME` 可改）。

vibe-goal 写入的事件包括：`goal.human-detach`（tmux client-detached hook 恢复 goal）、`goal.rotate` / `goal.rotate_blocked` / `goal.rotate_failed`、`session.rebuild_kill` 等。字段有 `ts`、`time`、`pid`、`ppid`、`role`、`caller_session`、`argv`、`event`、`session`、`detail` 与额外字段。

### 4. `archive/`（会话归档目录）

路径：`.vibe-anchor/goal/sessions/<session_id>/archive/`，存放 `rotate` 归档的旧 transcript（以及项目根归档目录）。不参与行式轮转，按「份数 + 总大小」清理，见下文。

## 查看日志：`vibe-goal logs` 各参数

```text
用法：vibe-goal logs [选项]
```

默认只显示当前项目的记录、最近 50 条，并合并读取 `goal.log` 及其轮转分片（从最旧分片到主文件，按时间顺序取尾部）。

| 参数 | 作用 |
| --- | --- |
| `--tail N` | 只显示最近 N 条（`0` = 全部；默认 50） |
| `--all` | 不按当前项目过滤（显示所有项目） |
| `--event <名称>` | 按事件类型过滤（`cmd` / `history` / `validate` / `hook` / `watchdog` / `archive`，逗号可多选） |
| `--outcome <结果>` | 按结果过滤（`ok` / `err` / `passed` / `failed` / `timeout`，逗号可多选，如 `err,timeout`） |
| `--goal <GOAL_ID>` | 按 goal ID 过滤 |
| `--session <会话>` | 按 `session_id` / tmux 会话名 / `caller_session` 过滤 |
| `--cmd <子命令>` | 只看 `cmd` 事件里指定子命令（如 `start`、`finish`） |
| `--grep <关键词>` | 对记录里所有字符串字段（含嵌套对象/数组，如 `detail`、`error`、`argv_sanitized`、`note`）做不区分大小写子串匹配 |
| `--since <时间>` | 只看该时间及之后的记录（闭区间下界）。支持 epoch 秒、`YYYY-MM-DD`（当天 00:00:00 起）、`YYYY-MM-DD HH:MM[:SS]`、相对时长 `10m` / `2h` / `1d` |
| `--until <时间>` | 只看该时间及之前的记录（闭区间上界），格式同上；只给日期时截止到当天 `23:59:59`。`--since` 晚于 `--until` 直接报「时间窗口无效」 |
| `--json` | 输出原始 JSON 行（不做可读格式化）；配合 `--watchdog` / `--events` 输出含分片列表的 JSON |
| `--events` | 查看 `events.log` 及其轮转分片（与 vibe-anchor 共享的会话级事件），支持 `--tail` / `--event` / `--session` / `--grep` / `--since` / `--until` / `--json`；不按 `dir` 过滤 |
| `--watchdog` | 查看 `goal-watchdog.log` 文本（含轮转分片 `.1..N`），同样支持 `--tail` / `--all` / `--session` |
| `--summary [--json]` | 对与 `logs` 相同的过滤结果做聚合统计（事件分布、cmd 结果与成功率、cmd 耗时、错误 Top、时间范围；见下文「汇总统计」） |
| `--stats [--json]` | 查看各日志 / 归档的磁盘占用与 `[logging]` 上限（含 `units_note` 与 `stats_extra`） |
| `--prune [--all]` | 立即清理归档（当前项目；加 `--all` 则所有项目），打印释放量 |
| `--dir <路径>` | 指定项目目录（默认当前目录） |
| `-h`, `--help` | 显示帮助（`LOGS_USAGE`） |

未知参数和位置参数会直接报错，避免拼错时静默忽略。时间过滤对缺 `ts` 的旧记录：只在没设时间窗口时保留；`--since` 与 `--until` 都含端点。

可读输出（非 `--json` 时）里与操作闭环相关的字段：

- `cmd` 行：`<时间> [cmd <角色>] <sub 或 cmd> <outcome> <耗时>ms [exit=<退出码>] [goal=<goal_id>] [session=<session_id>] [错误：<error>] [argv=[<脱敏参数>]]`。命令名优先取 `sub` 字段，旧记录没有 `sub` 时回退到 `cmd`；`exit_code` 为数值（或数字字符串）时显示为 `exit=0` 这类形式，缺失或非数字则不显示。
- `validate` 行：`<时间> [validate <角色>] <outcome> <耗时>ms cmd=[<命令>] [— <summary>] [goal=<goal_id>] [session=<session_id>] [cursor=<任务>]`。其中 `outcome` 为 `timeout` 时显示为 `timeout（超时）`；`goal=` / `session=` / `cursor=` 只在字段非空时追加，旧记录（没有这些字段）的输出格式保持不变。

`vibe-goal insights` 也会读取 `goal-watchdog.log`，并且通过合并轮转分片（`events::read_all_lines` / `log_files_old_to_new`）统计全部历史 nudge / rotate 次数；它还读取整个 `goal.log`（跨 `.1..N` 分片与主文件）做操作日志统计，见下文「`insights` 的操作日志统计段」。

## 汇总统计：`logs --summary`

`vibe-goal logs --summary` 对与 `logs` 相同的过滤结果（`--tail` / `--all` / `--event` / `--outcome` / `--goal` / `--session` / `--cmd` / `--grep` / `--since` / `--until`）做聚合，支持 `--json`；坏行与非 JSON 行在读取时跳过。

```bash
vibe-goal logs --summary --tail 0                       # 当前项目全部日志的事件/命令/错误汇总
vibe-goal logs --summary --event cmd --outcome err --json
vibe-goal logs --summary --since 2h --all              # 全部项目最近 2 小时
```

`--json` 字段：`total_lines`（参与汇总条数）、`by_event`（各 `event` 次数）、`by_outcome`（仅 `cmd` 事件按 `outcome` 计数）、`commands`（每子命令 `{cmd, count, avg_duration_ms, max_duration_ms}`，按 `count` 降序）、`errors_top`（非空 `error` 文本计数 Top 10，`{error, count}`）、`earliest_ts` / `latest_ts`（`ts > 0` 的最小/最大值，无则 `null`）、`earliest_time` / `latest_time`（本地时间，无则空串）。

文本输出：无匹配时打印 `vibe-goal 日志汇总（<scope>）：没有匹配的日志（0 条）`；有匹配时逐行打印 `事件分布：k=v  ...`、`cmd 结果：ok=..  err=..（成功率 X%）`、`cmd 耗时：cmd×n（avg Xms / max Yms）；...`、`错误 Top：` 编号列表。

## `insights` 的操作日志统计段

`vibe-goal insights [--json] [--top N]` 除聚合 goal state 与 watchdog 日志外，还会读取整个 `goal.log` 生成「操作日志统计（goal.log）」段。`--json` 新增 6 个字段：`log_events`（按 `event` 计数）、`cmd_outcomes`（`cmd` 事件按 `outcome` 计数）、`cmd_success_rate`（`ok` 数 / `cmd` 事件总数，范围 0.0~1.0，无 `cmd` 事件为 0.0）、`slowest_cmds`（前 `--top N` 条 `cmd` 事件按 `duration_ms` 降序，`{cmd, outcome, duration_ms}`）、`errors_top`（非空 `error` 文本 Top N，`{error, count}`）、`recent_errors`（最近最多 5 条失败 `cmd`，按 `ts` 升序，`{ts, time, cmd, outcome, duration_ms, error}`）。

文本输出：空 goal.log 时打印 `操作日志统计（goal.log）：0 条`；非空时打印 `事件分布：k=v · k=v`、`cmd 成功率：X.X%（ok=.. · err=..）`（无 `cmd` 事件为 `cmd 成功率：-（无 cmd 事件）`）、`最慢命令：cmd outcome {dur}ms；...`、`错误 Top：` 编号列表、`最近失败：` 列表（`<time> <cmd> <outcome> <dur>ms — <error>`）；各子段为空时省略。

## 轮转与磁盘上限

### 三组行式日志轮转

`goal.log`、`goal-watchdog.log`、`events.log` 都走 `events::rotate_file(path, max_bytes, keep)`：

- 写入前若当前文件大小 **≥ 阈值**（`max_bytes`），就把主文件滚动为 `.1`，已有 `.1..keep-1` 依次后移一位（`.i` → `.i+1`），超过 `keep` 份的旧分片（含历史遗留的高编号/不连续编号）被删除——即保留最新 `keep` 份历史分片 + 主文件。

> 补充：`goal.log` 的轮转发生在 `write_goal_log` 写新记录之前，`goal-watchdog.log` 与 `events.log` 也是写前滚动，所以触发阈值的那次写入落在新主文件里，旧内容完整保留在 `.1` 中。
- `max_bytes = 0` 表示不按大小轮转（文件持续追加，不滚动）。
- `keep = 0` 表示轮转时不保留旧内容：主文件直接删除，下次写入重新开始。
- 读取时 `log_files_old_to_new` 按编号从旧到新拼接分片再接主文件，因此 `logs`、`insights`、`events::read_lines` 都能看到轮转后的完整历史。

### 总占用上限 `max_total_mb`

`goal.log` 与 `goal-watchdog.log` 两个家族（主文件 + 全部分片）合计若超过 `max_total_mb`，每次写入后 `goallog::enforce_total_cap` 会从最旧分片开始删（按分片编号降序、同编号再按路径字典序），直到总占用 ≤ 上限；**主文件本身不会被删**。`max_total_mb = 0` 表示不限制。

`logs --stats` 会把两个家族的合计与总上限一起打印，并标注「未超限」或「已超限，下次写入会从最旧分片删起」。

### 归档保留规则 `archive_keep` / `archive_max_mb`

每次归档 transcript 时（以及手动 `logs --prune` 时），`prune_archive_dir` 按修改时间从最旧开始清理每个会话的 `archive/` 目录：

- 超过 `archive_keep` 份 → 删最旧的，直到 ≤ 份数；
- 总大小超过 `archive_max_mb` → 删最旧的，直到 ≤ 大小；
- **始终至少保留最新 1 份**（哪怕单份本身已超过大小上限，也不删）。

`archive_keep = 0` 表示不按份数清理，`archive_max_mb = 0` 表示不按大小清理；两者都为 0 时只归档不清理。

## 配置：`~/.config/vibe-anchor/config.toml` 的 `[logging]`

配置文件查找顺序：环境变量 `VIBE_ANCHOR_CONFIG` 指定的路径 → `$XDG_CONFIG_HOME/vibe-anchor/config.toml` → `~/.config/vibe-anchor/config.toml`。文件不存在或缺少 `[logging]` 时全部取默认值；解析失败会报错。

```toml
[logging]
# goal.log（结构化操作/运行日志）
goal_log_mb = 10        # 单文件轮转阈值（MiB）；0 = 不按大小轮转
goal_log_keep = 3       # 保留历史分片份数（.1..N）；0 = 轮转时丢弃旧内容
# events.log（与 vibe-anchor 共享）
events_log_mb = 10
events_log_keep = 3
# goal-watchdog.log（看门狗文本日志）
watchdog_log_mb = 10
watchdog_log_keep = 3
# 会话 archive/ 目录
archive_keep = 3        # 每会话保留最新归档份数；0 = 不按份数清理；始终至少保留最新 1 份
archive_max_mb = 256    # 每会话归档总大小上限（MiB）；0 = 不按大小清理
# 总上限：goal.log + goal-watchdog.log（含全部轮转分片）合计
max_total_mb = 80       # 0 = 不限制；超限从最旧分片删起（主文件不删）
```

默认值均与旧版本兼容：之前没有 `[logging]` 配置时行为不变（10 MiB × 3 份、归档 3 份 / 256 MiB、总上限 80 MiB）。

### 查看占用：`logs --stats`

```bash
vibe-goal logs --stats                 # 当前项目：文本摘要
vibe-goal logs --stats --all           # 全部已登记项目（含 Registry 里的项目）
vibe-goal logs --stats --json          # 机器可读 JSON
```

文本输出列出 `goal.log` / `goal-watchdog.log` / `events.log` 三组各自的文件数与总字节、配置的上限（如 `轮转 10 MiB × 3 份`、`不按大小轮转（保留 3 份）`）、每个文件分片的路径与大小，`goal+watchdog 合计` 与总上限状态，以及归档目录数 / 份数 / 字节与每项目占用。末尾还有一行汇总：`汇总：goal.log 事件 k=v ...；最近写入 <时间或 ->；总上限占用 X%；归档最近写入 <时间或 ->`（`max_total_mb = 0` 时把占用率一段换成「总上限未启用」）。

`--json` 的字段包括 `logging`（9 个配置项）、`units_note`（固定为 `"limit fields in MiB; 0 means disabled"`，说明 `logging` 上限字段的单位是 MiB、0 表示禁用）、`stats_extra`（汇总字段，见下）、`goal_log` / `watchdog_log` / `events_log`（各含 `path`、`total_bytes`、`limit_bytes`、`keep`、`files[]`）、`total_bytes`、`max_total_bytes`、`archive`（`dirs`、`files`、`bytes`、`archive_keep`、`archive_max_bytes`、`projects[]`）。

`stats_extra` 含 4 项：`goal_event_counts`（`goal.log` 全部分片按 `event` 计数）、`last_write_ts` / `last_write_time`（`goal.log` 最近写入的 epoch 秒与本地时间，无写入时 `0` / 空串）、`cap_usage_pct`（`(goal_bytes + wd_bytes) / max_total_bytes * 100`，总上限为 0 时为 `0.0`）、`archive_last_mtime`（归档文件最近修改时间 epoch 秒，无归档为 `0`）。

### 清理历史归档：`logs --prune`

```bash
vibe-goal logs --prune                 # 清理当前项目的归档目录
vibe-goal logs --prune --all           # 清理全部登记项目的归档目录
vibe-goal logs --prune --json          # 输出 JSON（projects / files_removed / bytes_removed / files_kept / bytes_kept）
```

`--prune` 按当前 `[logging]` 的 `archive_keep` 与 `archive_max_mb` 立即清理所有匹配的 `archive/` 目录（项目根 `archive/` 和 `sessions/*/archive/`），从最旧开始删、始终保留每个目录最新 1 份；打印释放的份数与字节（如 `已清理归档：删除 4 份 / 40 B；保留 1 份 / 10 B（每目录 ≤1 份、≤1 MiB，至少保留最新 1 份）`），有删除时写一条 `archive`（`op=prune`）事件到 `goal.log`。没有可清理内容时打印 `已清理归档：无需清理（删除 0 份；保留 N 份 / …）`，重复执行幂等。

> 注意：`--prune` 只清理 `archive/` 归档目录，不删除 `goal.log` / `goal-watchdog.log` / `events.log` 的轮转分片；行式日志的滚动和总上限由写入时自动执行。调整 `[logging]` 阈值后不需要手动清分片，下次写入会按新阈值滚动并裁掉超出 `keep` 的旧分片。

## 怎么验证

`cargo test` 覆盖这些轮转、上限与查看行为的单测与子进程端到端测试（`src/events.rs`、`src/goallog.rs`、`src/goal.rs` 末尾 `mod tests`）：

- `events::tests::rotate_file_keeps_configured_backups_and_drops_oldest`、`rotate_threshold_is_inclusive_and_keep_boundary_is_exact`、`rotate_file_keep_zero_deletes_main`、`rotate_with_small_config_threshold_and_keep`、`shift_backups_removes_all_stale_shards_when_keep_zero`、`non_contiguous_shards_are_listed_and_cleaned_up`：阈值边界、份数上限、`keep=0` 与不连续分片清理；
- `goallog::tests::write_goal_log_small_threshold_rotates_and_drops_oldest`、`write_goal_log_honors_disabled_rotation_and_keep_zero`、`enforce_total_cap_boundaries_and_oldest_first`：小阈值轮转、禁用轮转与总上限边界；
- `goal::tests::archive_transcript_with_prunes_by_keep_and_size_unit`：归档按份数与按大小清理、始终保留最新 1 份、archive 事件字段；
- `goal::tests::insights_reads_rotated_watchdog_log_e2e`：`insights` 合并读取轮转后的 watchdog 日志；
- `goal::tests::logs_stats_e2e_text_json_defaults_and_custom`、`logs_prune_e2e_keep_size_all_and_event`：`logs --stats`（默认 / 自定义配置 / `--json` / `--all`）与 `logs --prune`（份数 / 大小 / 幂等 / `--all`）；
- `goal::tests::logs_rotation_e2e_goal_log_small_threshold`、`logs_rotation_e2e_goal_watchdog_small_threshold`、`logs_rotation_e2e_events_small_threshold`、`logs_rotation_e2e_total_cap_cross_family`：子进程小阈值轮转（`goal.log` / `goal-watchdog.log` / `events.log`）与跨家族总上限删除。

- `goal::tests::logs_e2e_default_merges_shards_formats_events_and_tail`、`logs_e2e_filters_json_all_and_watchdog`：`logs` 的合并读取、过滤、`--json` 与 `--watchdog`；
- `goal::tests::logs_e2e_outcome_time_grep_and_events`：`--outcome` / `--since` / `--until` / `--grep` / `--events`（含 `events.log` 轮转分片、`--tail` / `--event` / `--session` / `--json`）；
- `goal::tests::build_logs_summary_unit`、`logs_summary_and_stats_extra_e2e`：`logs --summary`（文本与 JSON、过滤组合、空日志、坏行容错）与 `logs --stats --json` 的 `units_note` / `stats_extra`（`goal_event_counts`、`last_write_ts`、`cap_usage_pct`、`archive_last_mtime`）及文本汇总行；
- `goal::tests::build_log_observability_unit`、`attach_log_observability_to_insights_unit`、`insights_goal_log_observability_e2e`：`insights` 的「操作日志统计（goal.log）」段（6 个 JSON 字段、空日志、跨 `.1` 分片与主文件）；
- `goal::tests::log_entry_line_cmd_sub_exit_and_validate_timeout_unit`、`logs_e2e_validate_ctx_and_cmd_sub_fields`、`validate_event_carries_goal_session_cursor_unit`：cmd 的 `sub`/`exit_code` 展示、validate 的 `goal_id`/`session_id`/`cursor` 写入与 `timeout（超时）` 展示、`logs --help` 自身也记录带 `sub`/`exit_code` 的 cmd 事件；
- `goal::tests::help_text_mentions_logs_and_logging_config`、`logs_usage_lists_new_flags`：`help_text()` / `SLASH_COMMAND` / `LOGS_USAGE` 列出 `--outcome` / `--grep` / `--since` / `--until` / `--events` / `--summary` 等新参数。

改完代码后按仓库约定跑：

```bash
cargo fmt --all -- --check
cargo clippy --all-targets
cargo test
```
