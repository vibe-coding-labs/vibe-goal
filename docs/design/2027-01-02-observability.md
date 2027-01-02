# vibe-goal 日志与可观测设计与实现

2027-01-02。这份文档说明 vibe-goal 的日志与可观测体系的整体设计：记录哪些日志、每条记录的结构、怎么查询与聚合、怎么限制磁盘占用，以及哪些测试守住这些行为。面向使用者的操作说明见 [2027-01-02 vibe-goal 日志与轮转](../guides/2027-01-02-goal-logs-and-rotation.md)。

一句话概括：所有操作与运行记录都落成可读的 JSON Lines 或文本日志，查询、汇总、机器级洞察与清理共用同一套读取与过滤逻辑；磁盘占用由三组行式轮转、归档保留与总上限三层兜底。

## 目标与不变量

- **操作可追溯**：每一次子命令调用（`cmd`）、goal 过程事件（`history`）、validate 执行（`validate`）、Stop hook 决策（`hook`）、看门狗动作（`watchdog`）与归档/清理（`archive`）都写入 `goal.log`，带时间、角色、目录与上下文标识。
- **查询统一**：`vibe-goal logs` 的过滤（事件、结果、goal、会话、子命令、关键词、时间窗口）、`--summary` 汇总、`--stats` 占用统计、`--events` 与 `--watchdog` 都复用同一套参数解析与合并轮转分片的读取方式。
- **机器可读**：所有查询命令在 `--json` 下输出稳定的结构化字段，供脚本与 `insights` 聚合使用。
- **磁盘有界**：单文件阈值轮转、总上限删最旧分片、归档按份数与大小清理，且任何情况下主文件与最新一份归档都不被删。
- **向后兼容**：旧版记录缺少新字段（如 `sub`、`exit_code`、`session_id`、`cursor`）时，可读输出与统计不报错、格式合理回退。

## 日志分层

| 日志 | 路径 | 格式 | 写入方 | 轮转配置 |
| --- | --- | --- | --- | --- |
| `goal.log` | `~/.local/state/vibe-goal/goal.log` | JSON Lines | `log_cmd_and_run`、`write_goal_log`、`run_validate_with_timeout`、Stop hook、watchdog、归档/清理 | `goal_log_mb` × `goal_log_keep` |
| `goal-watchdog.log` | `~/.local/state/vibe-goal/goal-watchdog.log` | 文本行 | `append_watchdog_log`（`watchdog --auto`） | `watchdog_log_mb` × `watchdog_log_keep` |
| `events.log` | `~/.local/state/vibe-anchor/events.log` | JSON Lines | vibe-goal 与 vibe-anchor 共享（`goal.rotate`、`goal.human-detach` 等） | `events_log_mb` × `events_log_keep` |
| `archive/` | `.vibe-anchor/goal/sessions/<session_id>/archive/` | 旧 transcript 文件 | `rotate` 归档 | `archive_keep` / `archive_max_mb` |

`goal.log` 与 `goal-watchdog.log` 两个家族（主文件 + 全部分片）另受 `max_total_mb` 总上限约束。状态目录可用 `VIBE_GOAL_STATE_DIR`、`VIBE_ANCHOR_STATE_DIR`、`XDG_STATE_HOME` 覆盖；配置来自 `~/.config/vibe-anchor/config.toml` 的 `[logging]` 段（`VIBE_ANCHOR_CONFIG` 可改路径）。

## goal.log 事件模型

每行一个 JSON 对象。公共字段：`ts`（epoch 秒）、`time`（本地时间 `YYYY-MM-DD HH:MM:SS`）、`pid`、`ppid`、`role`（`claude` / `human`）、`caller_session`、`argv`（敏感值脱敏为 `***`）、`event`、`detail`；其余为各事件自己的 `extra` 字段。

| `event` | 写入点 | 关键 `extra` 字段 |
| --- | --- | --- |
| `cmd` | `log_cmd_and_run` 在任意子命令返回前后（`logs` / `insights` 本身也记录） | `cmd`、`sub`（显式命令名，与 `cmd` 同值）、`outcome`（`ok` / `err`）、`duration_ms`、`dir`、`goal_id`、`session_id`、`argv_sanitized`、`exit_code`（成功时的数值退出码）、`error`（失败时） |
| `history` | 计划创建、任务添加/推进、证据、阶段、达成、复盘等 | `note`、`ts`、`dir`、`goal_id`、`session_id`、`cursor` |
| `validate` | `run_validate_with_timeout` 执行完 validate 命令 | `dir`、`cmd`、`outcome`（`passed` / `failed` / `timeout`）、`duration_ms`、`summary`、`goal_id`、`session_id`、`cursor` |
| `hook` | Stop hook 每轮决策 | `decision`（`turn` / `achieved` / `unmet` / `budget-limited` / `auto-paused`）、`dir`、`cursor` |
| `watchdog` | 看门狗自动动作；默认只记非 `ok`，`--verbose` 连 `ok` 也记 | `action`（`nudged` / `rotated` / `dead` / `ok` …）、`auto`、`dir`、`goal_id`、`session_id`、`session`、`cursor`、`note` |
| `archive` | transcript 归档或 `logs --prune` | `dir`、`goal_id`、`session_id`、`archived`、`archive_bytes`、`removed`、`removed_bytes`、`keep`、`max_bytes`、`op`（`prune`） |

### 操作记录闭环（2027-01-02 补齐）

- **`cmd` 带 `sub`**：`log_cmd_and_run` 的 `extra` 显式写 `sub`（与 `cmd` 同值），同时保留原先的 `goal_id` 等字段；`argv_sanitized` 供排查参数，`exit_code` 在成功路径记录退出码。
- **`validate` 带上下文**：`run_validate_with_timeout` 通过 `current_session_id()`、`ctx_dir()` 与 `load_state_for` 解析当前 goal state，把 `goal_id`、`session_id`、`cursor` 写进 `extra`；取不到上下文时字段留空字符串而不报错（回退 `session_id` 到调用会话）。
- **可读格式化**：`log_entry_line` 把一条记录渲染成单行——
  - `cmd`：`<时间> [cmd <角色>] <sub 或 cmd> <outcome> <耗时>ms [exit=<退出码>] [goal=<id>] [session=<id>] [错误：<error>] [argv=[...]]`。命令名优先取 `sub`，旧记录没有则回退 `cmd`；`exit_code` 仅数值或数字字符串时显示为 `exit=N`。
  - `validate`：`<时间> [validate <角色>] <outcome> <耗时>ms cmd=[<命令>] [— <summary>] [goal=<id>] [session=<id>] [cursor=<任务>]`。`outcome=timeout` 渲染为 `timeout（超时）`；`goal=` / `session=` / `cursor=` 只在字段非空时追加。

## 查询：`vibe-goal logs`

### 参数

| 参数 | 作用 |
| --- | --- |
| `--tail N` | 只显示最近 N 条（`0` = 全部；默认 50） |
| `--all` | 不按当前项目过滤（显示所有项目） |
| `--event <名称>` | 按事件类型过滤（`cmd` / `history` / `validate` / `hook` / `watchdog` / `archive`，逗号可多选） |
| `--outcome <结果>` | 按结果过滤（`ok` / `err` / `passed` / `failed` / `timeout`，逗号可多选） |
| `--goal <GOAL_ID>` | 按 goal ID 过滤 |
| `--session <会话>` | 按 `session_id` / tmux 会话名 / `caller_session` 过滤 |
| `--cmd <子命令>` | 只看 `cmd` 事件里指定子命令（如 `start`、`finish`） |
| `--grep <关键词>` | 对记录里所有字符串字段（含嵌套）做不区分大小写子串匹配 |
| `--since <时间>` | 只看该时间及之后的记录 |
| `--until <时间>` | 只看该时间及之前的记录 |
| `--json` | 输出原始 JSON 行；配合 `--watchdog` / `--events` 输出含分片列表的 JSON |
| `--events` | 读 `events.log` 及其轮转分片；支持 `--tail` / `--event` / `--session` / `--grep` / `--since` / `--until` / `--json`，不按 `dir` 过滤 |
| `--watchdog` | 查看 `goal-watchdog.log` 文本（含分片 `.1..N`），支持 `--tail` / `--all` / `--session` |
| `--summary [--json]` | 对与 `logs` 相同的过滤结果做聚合统计（见下节） |
| `--stats [--json]` | 查看各日志 / 归档磁盘占用与 `[logging]` 上限 |
| `--prune [--all]` | 立即清理归档（当前项目；`--all` 所有项目），打印释放量 |
| `--dir <路径>` | 指定项目目录（默认当前目录） |
| `-h`, `--help` | 打印 `LOGS_USAGE` |

时间参数 `--since` / `--until` 由 `parse_time_arg` 解析，支持：epoch 秒、`YYYY-MM-DD`、`YYYY-MM-DD HH:MM[:SS]`（也接受 `T` 分隔）、相对时长 `10m` / `2h` / `1d`（以当前时间为基准往前推）。`--until` 只给日期时截止到当天 `23:59:59`（`end_of_day=true`）；`--since` 只给日期时从 `00:00:00` 起。若同时给出且 `since > until`，直接报「时间窗口无效」。缺少 `ts` 的旧记录只在没有设时间窗口时保留。

读取顺序：`log_files_old_to_new` 把轮转分片从旧到新、再接主文件拼成一个序列，`events::read_all_lines` 逐行读出；`--tail N` 取匹配结果末尾 N 条。未知参数与位置参数直接报错，避免拼写错误被静默忽略。

### 可读输出

默认（非 `--json`）先打印一行范围说明（scope、显示条数、匹配总数、源文件路径），再逐条 `log_entry_line`。`--events` 走另一套会话事件单行格式化；`--watchdog` 直接显示文本行。

## 聚合：`logs --summary`

`build_logs_summary(matched)` 是纯函数，输入已过滤的 `(Value, line)` 列表，输出 JSON：

| 字段 | 含义 |
| --- | --- |
| `total_lines` | 参与汇总的记录条数 |
| `by_event` | 各 `event` 次数（BTreeMap，键有序） |
| `by_outcome` | 仅 `cmd` 事件按 `outcome` 计数（`ok` / `err` 等） |
| `commands` | 每个 `cmd` 子命令的 `count`、`avg_duration_ms`（浮点均值）、`max_duration_ms`；按 `count` 降序、同数按 `cmd` 字典序 |
| `errors_top` | 非空 `error` 文本的出现次数 Top 10，按次数降序、同数按文本字典序；元素为 `{error, count}` |
| `earliest_ts` / `latest_ts` | 记录中 `ts > 0` 的最小/最大值；无有效 `ts` 时为 `null` |
| `earliest_time` / `latest_time` | 对应本地时间字符串；无则为空串 |

文本输出：空结果打印 `vibe-goal 日志汇总（<scope>）：没有匹配的日志（0 条）`；非空打印 `事件分布：k=v  ...`，有 `cmd` 结果时打印 `cmd 结果：ok=..  err=..（成功率 X%）`（成功率 = `ok / cmd 总数`）与 `cmd 耗时：cmd×n（avg Xms / max Yms）；...`，有错误时打印 `错误 Top：` 编号列表。坏行与非 JSON 行在读取时跳过，不中断汇总。

## 占用与上限：`logs --stats`

`cmd_logs_stats` 统计三组行式日志与归档目录的占用和 `[logging]` 配置。文本输出列出各组文件数与总字节、配置阈值（如 `轮转 10 MiB × 3 份`）、每个分片路径与大小、`goal+watchdog 合计` 相对 `max_total_mb` 的状态（未超限 / 已超限，下次写入从最旧分片删起），以及归档目录数 / 份数 / 字节与每项目占用。

`--json` 顶层字段：

| 字段 | 含义 |
| --- | --- |
| `logging` | 9 个 `[logging]` 配置项原值（MiB 与份数） |
| `units_note` | 固定为 `"limit fields in MiB; 0 means disabled"`，说明 `logging` 里上限字段的单位 |
| `stats_extra` | 新增汇总：`goal_event_counts`（goal.log 全部分片按 event 计数）、`last_write_ts` / `last_write_time`（goal.log 最近写入）、`cap_usage_pct`（`(goal_bytes + wd_bytes) / max_total_bytes * 100`，总上限为 0 时 0.0）、`archive_last_mtime`（归档文件最近修改 epoch 秒，无归档为 0） |
| `goal_log` / `watchdog_log` / `events_log` | 各含 `path`、`total_bytes`、`limit_bytes`、`keep`、`files[]`（每项 `path`、`bytes`） |
| `total_bytes` / `max_total_bytes` | goal + watchdog 合计与总上限字节 |
| `archive` | `dirs`、`files`、`bytes`、`archive_keep`、`archive_max_bytes`、`projects[]`（每项含路径、份数、字节） |

文本末尾同样新增一行汇总：`汇总：goal.log 事件 k=v ...；最近写入 <time 或 ->；总上限占用 X%；归档最近写入 <time 或 ->`；`max_total_mb = 0` 时把占用率一段换成「总上限未启用」。

## 机器级洞察：`insights` 的「操作日志统计」段

`insights` 除了聚合 goal state 与 watchdog 日志，还读取整个 `goal.log`（跨 `.1..N` 分片与主文件，经 `events::read_all_lines(&goal_log_path())`），由纯函数 `build_log_observability(goal_lines, top)` 生成 `LogObservability`，再经 `attach_log_observability(&mut ins, obs)` 合并进 `Insights`（`build_insights` 的原签名与纯函数性质保持不变，默认字段为空）。

`insights --json` 新增字段：

| 字段 | 含义 |
| --- | --- |
| `log_events` | 按 `event` 计数；跳过非 JSON / 非对象 / 缺 `event` 的行 |
| `cmd_outcomes` | `cmd` 事件按 `outcome` 计数 |
| `cmd_success_rate` | `ok` 数 / `cmd` 事件总数，范围 0.0~1.0；无 `cmd` 事件为 0.0 |
| `slowest_cmds` | 前 `--top N` 条 `cmd` 事件按 `duration_ms` 降序，元素 `{cmd, outcome, duration_ms}`；缺 `cmd`/`outcome`/`duration` 的空壳行不计入 |
| `errors_top` | 非空 `error` 文本计数 Top N，元素 `{error, count}` |
| `recent_errors` | 最近最多 5 条失败 `cmd`（`outcome != ok` 或带 `error`），按 `ts` 升序，元素 `{ts, time, cmd, outcome, duration_ms, error}` |

文本输出新增「操作日志统计（goal.log）」段：空日志打印 `操作日志统计（goal.log）：0 条`；非空依次打印 `事件分布：k=v · k=v`、`cmd 成功率：X.X%（ok=.. · err=..）`（无 `cmd` 事件为 `cmd 成功率：-（无 cmd 事件）`）、`最慢命令：cmd outcome {dur}ms；...`、`错误 Top：` 编号列表、`最近失败：` 列表（`<time> <cmd> <outcome> <dur>ms — <error>`）。各子段为空时省略。

`insights` 的 watchdog 统计同样经合并轮转分片读取（`events::read_all_lines` / `log_files_old_to_new`），覆盖全部历史 nudge / rotate。

## 轮转与上限实现

- **行式轮转**：`events::rotate_file(path, max_bytes, keep)` 在写入前检查主文件大小，≥ 阈值时把主文件滚成 `.1`、已有 `.1..keep-1` 后移，超出 `keep` 份的分片（含不连续/高编号遗留）删除；`keep = 0` 时直接删主文件；`max_bytes = 0` 时不按大小轮转。
- **总上限**：`goallog::enforce_total_cap` 在每次写入后检查 `goal.log` + `goal-watchdog.log` 全家族合计，超限时从最旧分片删起直到 ≤ `max_total_mb`，主文件不删；`max_total_mb = 0` 不限制。
- **归档保留**：`prune_archive_dir` 按修改时间从最旧清理每个会话 `archive/` 目录，满足 `archive_keep` 份数与 `archive_max_mb` 总大小，始终至少保留最新 1 份；`rotate` 归档与手动 `logs --prune` 共用该规则，`--prune` 有删除时写一条 `archive`（`op=prune`）事件且幂等。

## 验证方式

以下单测与子进程端到端测试覆盖本文行为（`cargo test` 全量通过）：

- 查询与过滤：`goal::tests::logs_e2e_outcome_time_grep_and_events`（`--outcome` / `--since` / `--until` / `--grep` / `--events`）、`logs_e2e_default_merges_shards_formats_events_and_tail`、`logs_e2e_filters_json_all_and_watchdog`；
- 汇总与占用：`build_logs_summary_unit`、`logs_summary_and_stats_extra_e2e`（`--summary` 文本/JSON/过滤/空日志，`--stats --json` 的 `units_note` 与 `stats_extra`）、`logs_stats_e2e_text_json_defaults_and_custom`、`logs_prune_e2e_keep_size_all_and_event`；
- 操作记录闭环：`log_entry_line_cmd_sub_exit_and_validate_timeout_unit`、`logs_e2e_validate_ctx_and_cmd_sub_fields`、`validate_event_carries_goal_session_cursor_unit`；
- 机器级洞察：`build_log_observability_unit`、`attach_log_observability_to_insights_unit`、`insights_goal_log_observability_e2e`；
- 轮转与上限：`events::tests::rotate_*`、`goallog::tests::*`、`logs_rotation_e2e_goal_log_small_threshold`、`logs_rotation_e2e_goal_watchdog_small_threshold`、`logs_rotation_e2e_events_small_threshold`、`logs_rotation_e2e_total_cap_cross_family`、`archive_transcript_with_prunes_by_keep_and_size_unit`；
- 帮助与文档一致性：`help_text_mentions_logs_and_logging_config` 断言 `help_text()` 与 `SLASH_COMMAND` 列出日志查询全部新参数，`logs_usage_lists_new_flags` 断言 `LOGS_USAGE` 覆盖 `--outcome` / `--grep` / `--since` / `--until` / `--events` / `--summary`；`cargo test --test docs_layout` 校验本文档在 `docs/README.md` 有索引且命名合规。
