# 文档索引

长期文档按类别归档，每篇一个文件、命名 `YYYY-MM-DD-<slug>.md`；`docs/` 根只放本索引。
过程性产物（report / retro / review / handoff / audit）留在 `.vibe-anchor/`，不进仓库。

| 类别 | 用途 |
|---|---|
| `guides/` | 面向使用者的操作与方法说明 |
| `design/` | 设计决策与机制说明 |
| `audits/` | 审查、对比与发现记录 |
| `plans/` | 实施计划 |
| `ops/` | 发布、运维与部署 |
| `notes/` | 会议/临时笔记 |
| `archive/` | 被取代的历史文档 |

## guides

- [2027-01-02 交付质量门禁：标准可验证、证据可复核、交付前质询、目标全覆盖](guides/2027-01-02-delivery-quality.md) — 四道门禁各自拦什么、在哪拦、报错里给什么改法，判定规则与反例（笼统标准 / 敷衍与推给未来的证据 / 张冠李戴的证据 / 没人承接的目标要求），目标覆盖误伤收敛的三条经验，质量三句在续跑提示·斜线命令·help 四处同源，以及只读回放 `audit --replay --all` 在本机 109 个历史 goal 上的实测结果（已交付 78 个里拦下 66、放行 12，本仓库已达成 goal 误伤 0）。
- [2026-12-29 预算识别与「何时停」方法论](guides/2026-12-29-budget-and-stopping.md) — 提示词预算如何自动识别成 goal 预算，以及任务完成度/预算利用率/停滞后该怎么继续或收尾。
- [2027-01-02 省 token 三条规则、100k 上下文阈值与交付链接规范](guides/2027-01-02-token-efficiency.md) — token ≈ 往返 × 每往返上下文、cache_read 占 96% 的实测归因（均值 83k、p90 111k、26% 往返超 100k），批量往返/禁止整文件 dump 三条硬规则、阈值从 150k 降到 100k 的取值依据，以及交付给用户的链接一律绝对 URL 或绝对路径的规范与复核命令。
- [2027-01-01 report / review / retro 改成「说人话」](guides/2027-01-01-report-review-retro-readability.md) — 交付报告/审查单/复盘改为结论先行、「结论→关键结果→验证→附录」分层展开，方法论与门控翻成中文说明，证据按句换行、限长截断并按指纹去重，并加入给用户的最终汇报四段模板。
- [2027-01-02 vibe-goal 日志与轮转](guides/2027-01-02-goal-logs-and-rotation.md) — goal.log / goal-watchdog.log / events.log 与 archive 各自记录什么，`vibe-goal logs`（含 `--stats`、`--prune`、`--json`、`--watchdog`）各参数，三组轮转与 `max_total_mb` 总上限、归档 `archive_keep`/`archive_max_mb` 保留规则，以及 `~/.config/vibe-anchor/config.toml` 的 `[logging]` 默认值与配置示例。

## design

- [2026-12-31 官网设计与实现](design/2026-12-31-website.md) — website/ 的技术栈、页面结构、右上角 GitHub 徽标的 star 数缓存与降级、构建守卫与发布链路；暖色纸感设计系统、CSS 3D 轨道场景与 `npm run verify` 的渲染断言清单（第一轮，截图已被下一轮取代）。
- [2027-01-01 官网第二轮：把重点砸到脸上](design/2027-01-01-website-poster-and-live-viz.md) — 传单式的视觉层级规则（首屏唯一主张、每区块 48px 断言、每屏必有焦点、正文 ≥16px）、四组只播一次的数据可视化与减动效行为、`verify` 的 4b~4f 断言清单，以及把 validate 从贴着超时降到 70s 的滚动揭示修法；附三档新截图。
- [2027-01-02 vibe-goal 日志与可观测设计](design/2027-01-02-observability.md) — 日志分层（goal.log / goal-watchdog.log / events.log / archive）、`goal.log` 全事件与字段（含 cmd 的 `sub`/`exit_code` 与 validate 的 `goal_id`/`session_id`/`cursor`）、`logs` 全部查询参数与时间解析、`logs --summary` 与 `logs --stats`（`units_note`、`stats_extra`）字段、`insights` 操作日志统计段、三层轮转上限与对应测试清单。
