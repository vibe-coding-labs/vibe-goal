# report / review / retro 的可读性改造

2027-01-01。说明 vibe-goal 生成的交付报告、审查单、复盘记录现在长什么样、为什么这样排。

## 要解决的问题

之前渲染出来的文档有三个毛病：

1. **结论埋在后面**：先铺一大堆数字和过程记录，读完才知道这件事到底成没成。
2. **事实和推测混在一起**：自动统计出来的东西（事实）和「建议」「可能是」这类判断用同一种语气写，分不清哪句能信。
3. **证据是流水账**：一条证据几百上千字不换行，同一句话反复出现，过程记录里同一条事件刷屏。

## 现在的结构

- **report（交付报告）**：报告头之后紧跟 `## 结论与现状（一眼看懂）`，先列 3 条 `- 事实：`（状态/任务/质量与验收自检），再列 1 条 `- 推断：`（下一步建议）。之后才是预算利用率、任务明细、验收自检、过程记录。
- **review（审查单）**：`## 结论` 置顶，接着 `## 现状（事实）`，再是 `## 改动摘要（git）`（保留 `- 改动指纹：` 这一行格式，审查新鲜度靠它解析），清单与证据之后单列 `## 事实与推断（审查参考）`。
- **retro（复盘）**：顶部 `## 结论与现状（一眼看懂）`；`## 预算利用率` 先给 `- 结论：` 再给数字；`## 卡在哪` 每条都标 `- 事实：`，需要判断的补 `- 推断：`；`## 下次如何避免` 标为 `- 推断（改进建议）：`。

## 证据怎么限长和去重

- `format_evidence_lines(note, max_chars, indent)`：把一条证据按换行和句号/分号拆句，超过字数上限就截断并以 `…（已截断，全文见 state.json 原始记录）` 结尾；代码围栏内容原样保留。
- `dedup_evidence_notes`：按 `evidence_fingerprint`（忽略标点与空白）去重，只留第一次出现的那条。
- 各处的上限：report 任务证据 240 字、过程记录 120/200 字，review 300 字，retro 关键证据 240 字。重复项输出 `（另有 N 条重复证据已省略）` 或 `（与上文重复，已省略）`。
- 完整原文没有丢，仍然在会话的 `state.json` 里。

## 怎么验证

`cargo test` 里有 6 条新单测覆盖：`format_evidence_lines_truncates_and_wraps`、`dedup_evidence_notes_by_fingerprint`、`report_conclusion_first_and_fact_inference_split`、`report_evidence_is_bounded_and_deduped`、`review_conclusion_first_and_fingerprint_still_parses`、`retro_conclusion_first_and_evidence_bounded`。
