//! 内置 goal 模式：目标拆解 / 预算（turns·tokens·分钟）/ 证据验收 / Stop hook 自动续跑。
//!
//! 状态保存在项目目录的 `.vibe-anchor/goal/sessions/<session_id>/state.json`（每个 Claude Code 会话一份；同时生成 `.vibe-anchor/.gitignore` 忽略 `*`）。
//! 斜线命令 `/vibe-goal` 与 Stop hook 由 `vibe-goal install` 安装到 `~/.claude/`。

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::util::{home_dir, now_secs};

pub const L_DRAFT: &str = "draft";
pub const L_APPROVED: &str = "approved";
pub const L_PURSUING: &str = "pursuing";
pub const L_PAUSED: &str = "paused";
pub const L_ACHIEVED: &str = "achieved";
pub const L_UNMET: &str = "unmet";
pub const L_BUDGET: &str = "budget-limited";

/// Stop hook 被 block 后自动续跑的最大连续次数（Claude Code 默认只有 3，必须提高）。
pub const BLOCK_CAP_ENV: &str = "CLAUDE_CODE_STOP_HOOK_BLOCK_CAP";
pub const DEFAULT_BLOCK_CAP: &str = "1000";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Evidence {
    #[serde(default)]
    pub ts: i64,
    /// 1-based 验收标准序号；0 表示未指定
    #[serde(default)]
    pub criterion: usize,
    #[serde(default)]
    pub note: String,
    /// 自动记录（validate 通过自动记 c1 / tag 自动记）标志，区分人工证据
    #[serde(default)]
    pub auto: bool,
}

/// 任务的一个执行阶段（门控）：research → plan → tdd → implement → review → verify → retro 等。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Phase {
    pub name: String,
    /// pending | active | passed | skipped
    #[serde(default)]
    pub status: String,
    /// 通过/跳过时的说明（证据或理由）
    #[serde(default)]
    pub note: String,
    /// 状态变更时间
    #[serde(default)]
    pub ts: i64,
}

impl Phase {
    pub fn status_eff(&self) -> &str {
        if self.status.is_empty() {
            "pending"
        } else {
            self.status.as_str()
        }
    }
    /// 已完成（通过或显式跳过）
    pub fn satisfied(&self) -> bool {
        matches!(self.status_eff(), "passed" | "skipped")
    }
}

/// 可用方法论名称列表（报错提示用）。
pub fn methodology_names() -> Vec<&'static str> {
    vec!["standard", "tdd", "debug", "refactor", "review", "light"]
}

/// 默认标准阶段序列（`--phases standard` / `--methodology standard`）。
pub const STANDARD_PHASES: &[&str] =
    &["research", "plan", "implement", "review", "verify", "retro"];

/// TDD：红（先写失败测试并看到红色）→ 绿（最小实现跑绿）→ 重构（仍绿）→ 审查。
pub const TDD_PHASES: &[&str] = &["red", "green", "refactor", "review"];
/// 根因调试：复现 → 假设/定位根因 → 修复 → 回归测试 → 验证。
pub const DEBUG_PHASES: &[&str] = &["reproduce", "hypothesis", "fix", "regression", "verify"];
/// 重构：基线（测试绿+行为清单）→ 小步重构（每步全绿）→ 验证。
pub const REFACTOR_PHASES: &[&str] = &["baseline", "step", "verify"];
/// 审查：逐条检查 → 问题清单 → 修复 → 验证。
pub const REVIEW_PHASES: &[&str] = &["checklist", "findings", "fix", "verify"];
/// 轻量（低风险/文档 chore）：实现 → 验证。
pub const LIGHT_PHASES: &[&str] = &["implement", "verify"];

/// 按名称生成阶段序列（内置模板）。
pub fn methodology_phases(name: &str) -> Option<Vec<&'static str>> {
    match name {
        "standard" | "default" => Some(STANDARD_PHASES.to_vec()),
        "tdd" => Some(TDD_PHASES.to_vec()),
        "debug" => Some(DEBUG_PHASES.to_vec()),
        "refactor" => Some(REFACTOR_PHASES.to_vec()),
        "review" => Some(REVIEW_PHASES.to_vec()),
        "light" => Some(LIGHT_PHASES.to_vec()),
        _ => None,
    }
}

/// 方法论的一句话简介（task-add 提示/文档用）。
pub fn methodology_desc(name: &str) -> &'static str {
    match name {
        "standard" => "调研→方案→实现→自审→验证→回顾（默认，中风险任务）",
        "tdd" => "红→绿→重构→审查：测试先行，先看到失败再实现",
        "debug" => "复现→假设→修复→回归→验证：根因调试，禁止盲改",
        "refactor" => "基线→小步→验证：每步保持测试全绿，行为不变",
        "review" => "清单→问题→修复→验证：以审查视角驱动改动",
        "light" => "实现→验证：低风险/文档 chore 的轻量流程",
        "custom" => "自定义阶段序列（--phases \"a;;b;;c\"）",
        _ => "",
    }
}

/// 交付文档的组织约定（写进续跑/开工提示与 help）：一次说清、全仓库统一，避免 agent 把
/// 产物平铺在 `docs/` 根。过程性产物（report/retro/review/handoff/audit）留在会话目录，
/// 进仓库的长期文档按类别分层并进 `docs/README.md` 索引。
pub const DOCS_CONVENTION: &str = "文档落盘约定：过程性产物（report/retro/review/handoff/audit）留在 `.vibe-anchor/goal/sessions/<sid>/` 不进仓库；要进仓库的长期文档放 `docs/<类别>/YYYY-MM-DD-<slug>.md`（plans/audits/design/ops/guides/notes/archive），`docs/` 根只放 README 索引，禁止平铺；每个新文档在 `docs/README.md` 补一行索引；被取代的旧文档移到 `docs/archive/` 而不是原地改写结论。";

/// 续跑/开工提示里用的极短版（每轮注入，必须控制长度）。
pub const DOCS_CONVENTION_SHORT: &str = "文档：长期产物入 `docs/<类别>/`（plans/audits/ops/guides 等）并更新 `docs/README.md` 索引，不放 `docs/` 根；过程性产物留在 `.vibe-anchor/goal/sessions/<sid>/`。";

/// 各阶段的通用要求（写进续跑提示，引导 agent 按方法论做事）。
pub fn phase_requirement(name: &str) -> &'static str {
    match name {
        "research" => "调研现状：读相关代码/文档/测试/配置，写清现状、约束与影响面，禁止凭猜动手",
        "plan" => {
            "写清改动方案：要改哪些文件/函数、边界情况、测试计划、风险与回滚点；同时规划文档产物落在 docs/<类别>/（见文档落盘约定）"
        }
        "tdd" | "red" => {
            "测试先行（RED）：先写会失败的测试并实际运行看到红色输出（把失败输出留作证据），不要先写实现"
        }
        "green" => "GREEN：写最小实现让刚写的失败测试变绿；跑通全部测试后记录输出",
        "tdd-refactor" | "refactor" => {
            "REFACTOR：消除重复/理顺结构，行为不变，每步重构后跑全量测试仍绿"
        }
        "implement" => {
            "实现：把改动真正写完整（含错误处理、边界、必要测试），跑通构建/测试；长期文档按 docs/<类别>/ 落盘并更新 docs/README.md 索引"
        }
        "review" => {
            "自审：逐条对照验收标准检查漏改/回归/边界/TODO，核对证据可复核（`vibe-goal review` 生成 review-<task>.md）"
        }
        "verify" => "验证：运行 validate 命令看到真实通过输出，并确认每条标准都有对应证据",
        "retro" => "回顾：记录本次遇到的坑、偏离与改进点；用 `vibe-goal retro` 沉淀",
        "reproduce" => "复现：构造最小可复现步骤/失败用例并实际跑出来，记录原命令与输出",
        "hypothesis" => "验证假设、定位根因：列出候选原因并逐一用证据排除，找到真正根因再动手改",
        "fix" => "修复：针对根因做最小修复；不要顺手改无关代码",
        "regression" => "回归测试：为这个 bug 加一条会失败的回归测试，修复后变绿",
        "baseline" => "基线：先跑全量测试确认是绿的，并列出本次重构要保护的行为清单",
        "step" => "小步重构：一次只做一类等价变换，每步后跑全量测试保持绿，不改变外部行为",
        "checklist" => "逐条审查：按审查清单（正确性/边界/回归/测试覆盖/证据对应）检查当前改动",
        "findings" => {
            "问题清单：把发现的问题按严重级列出（含文件:行号与复现/证据），没有问题也要写明检查范围"
        }
        _ => "完成本阶段工作并给出可复核的结果，然后用 `vibe-goal phase next` 通过",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Task {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub criteria: Vec<String>,
    #[serde(default)]
    pub validate: String,
    /// pending | active | achieved | blocked
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default)]
    pub block_reason: String,
    /// validate 需要连续通过多少轮，才允许自动记第 1 条验收标准（0 = 用默认值 2）
    #[serde(default)]
    pub min_validate_rounds: u32,
    /// validate 最近连续通过的轮数（失败即清零）
    #[serde(default)]
    pub validate_passes: u32,
    /// 是否由自动流程（tag / Stop hook 自动验收）标记完成，而不是人工 `goal achieve`
    #[serde(default)]
    pub auto_achieved: bool,
    /// 执行阶段（空 = 老任务/无门控）
    #[serde(default)]
    pub phases: Vec<Phase>,
    /// 所用方法论名称（standard/tdd/debug/refactor/review/custom…；空 = 未指定）
    #[serde(default)]
    pub methodology: String,
    /// 任务类型：feat / fix / refactor / docs / chore / test / perf / security（空 = feat）
    #[serde(default = "default_kind")]
    pub kind: String,
    /// 风险级别：low / medium / high（空 = medium）
    #[serde(default = "default_risk")]
    pub risk: String,
    /// 最近一次 validate 失败的错误摘要（末尾几行；通过后清空）
    #[serde(default)]
    pub last_validate_error: String,
    /// 连续 validate 失败次数（成功清零；用于指数退避与提示）
    #[serde(default)]
    pub validate_fail_count: u32,
    /// validate 退避截止时间（epoch 秒；0=无退避。hook 在该时间前跳过重跑 validate，避免空耗）
    #[serde(default)]
    pub validate_retry_after: i64,
    /// 该任务执行期间消耗的模型往返次数（去重后的 assistant message 数）
    #[serde(default)]
    pub model_calls: u64,
    /// 该任务执行期间的工具调用次数（assistant 输出里的 tool_use 块数）
    #[serde(default)]
    pub tool_calls: u64,
    /// 该任务执行期间的上下文 token 累计（input + cache_creation + cache_read，按往返求和），
    /// 用于算「每往返平均上下文」——token 成本 ≈ 往返次数 × 单轮上下文
    #[serde(default)]
    pub context_sum_tokens: u64,
}

fn default_kind() -> String {
    "feat".into()
}
fn default_risk() -> String {
    "medium".into()
}

/// 门控强度分级：由任务 kind/risk 自动推导（不是一刀切）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateTier {
    /// 高风险 / 缺陷修复：全部阶段 + review 必过（不可跳过）+ validate 默认 3 轮 + 回归测试必写
    Strict,
    /// 默认：标准阶段 + validate 默认 2 轮
    Standard,
    /// 低风险 / 文档 / chore：可跳过 research/plan/review，validate 默认 1 轮
    Light,
}

impl GateTier {
    pub fn label(self) -> &'static str {
        match self {
            GateTier::Strict => "strict",
            GateTier::Standard => "standard",
            GateTier::Light => "light",
        }
    }
    /// 无显式 --min-validate-rounds 时，validate 需要连续通过的默认轮数
    pub fn default_validate_rounds(self) -> u32 {
        match self {
            GateTier::Strict => 3,
            GateTier::Standard => DEFAULT_MIN_VALIDATE_ROUNDS,
            GateTier::Light => 1,
        }
    }
    /// 该分级下，阶段是否允许跳过
    pub fn may_skip_phase(self, phase: &str) -> bool {
        match self {
            GateTier::Strict => false, // 所有阶段都必须真正通过
            GateTier::Standard => !matches!(phase, "review" | "verify"),
            GateTier::Light => !matches!(phase, "verify"),
        }
    }
}

/// 任务有效 kind（空视为 feat）与 risk（空视为 medium），大小写不敏感。
pub fn task_kind(t: &Task) -> String {
    let k = t.kind.trim().to_lowercase();
    if k.is_empty() { "feat".into() } else { k }
}
pub fn task_risk(t: &Task) -> String {
    let r = t.risk.trim().to_lowercase();
    if r.is_empty() { "medium".into() } else { r }
}

/// 按任务 kind/risk 推导门控强度：
/// risk=high 或 kind=fix/security → Strict；risk=low 或 kind=docs/chore → Light；其余 → Standard。
/// 注意：fix 即使是 low 风险也至少 Strict（缺陷修复不能轻量放行）——但 docs/chore 的 low 是 Light。
pub fn gate_for(t: &Task) -> GateTier {
    let risk = task_risk(t);
    let kind = task_kind(t);
    if risk == "high" || matches!(kind.as_str(), "fix" | "security") {
        return GateTier::Strict;
    }
    if risk == "low" || matches!(kind.as_str(), "docs" | "chore") {
        return GateTier::Light;
    }
    GateTier::Standard
}

/// validate 连续通过的默认门槛：至少 2 轮，避免「跑一次测试就当全部验收通过」。
pub const DEFAULT_MIN_VALIDATE_ROUNDS: u32 = 2;
/// validate 失败后的重试退避基数（秒）与上限：失败越多次，hook 越晚再重跑，避免每轮空耗。
pub const VALIDATE_RETRY_BASE_SECS: i64 = 30;
pub const VALIDATE_RETRY_MAX_SECS: i64 = 600;

/// 纯函数：第 fail_count 次失败后的退避秒数（指数增长，封顶 VALIDATE_RETRY_MAX_SECS）。
pub fn validate_retry_backoff_secs(fail_count: u32) -> i64 {
    if fail_count == 0 {
        return 0;
    }
    let shift = (fail_count - 1).min(5);
    let raw = VALIDATE_RETRY_BASE_SECS.saturating_mul(1i64 << shift);
    raw.min(VALIDATE_RETRY_MAX_SECS)
}

/// 纯函数：task 的 validate 是否处于退避窗口内（hook 应跳过重跑）。
pub fn validate_in_backoff(t: &Task, now: i64) -> bool {
    t.validate_retry_after > now
}

/// 纯函数：退避剩余秒数（0 = 可重试）。
pub fn validate_backoff_remaining(t: &Task, now: i64) -> i64 {
    (t.validate_retry_after - now).max(0)
}
/// 纯函数：hook 本轮是否应当运行 validate：
/// 有 validate+criteria 且不在失败退避窗口内才跑；否则返回跳过原因。
pub fn hook_should_run_validate(t: &Task, now: i64) -> Result<(), String> {
    if t.validate.is_empty() || t.criteria.is_empty() {
        return Err("无 validate/criteria".into());
    }
    if validate_in_backoff(t, now) {
        return Err(format!(
            "validate 失败 {} 次，退避中剩余 {}s",
            t.validate_fail_count,
            validate_backoff_remaining(t, now)
        ));
    }
    Ok(())
}

impl Task {
    pub fn min_validate_rounds_eff(&self) -> u32 {
        if self.min_validate_rounds == 0 {
            gate_for(self).default_validate_rounds()
        } else {
            self.min_validate_rounds
        }
    }
}

/// 证据质量校验：拒绝空/过短/敷衍的证据（如 "done"、"ok"、"完成"）。
/// 证据要能让人复核：写清做了什么、在哪、命令输出/文件/行号。
/// 中文虚词/主语/助词：判断敷衍长句（「全部完成了，测试也通过了，没问题」）时剥掉它们看核心词
const VIRTUAL_PARTICLES: &str = "了也就都全已没问的是和并且还有我它这那我们啦呀啊吧";

pub fn evidence_quality(note: &str) -> Result<(), String> {
    let t = note.trim();
    let n = t.chars().count();
    if n < 8 {
        return Err(format!(
            "证据太短（{n} 字）：请写清做了什么、在哪（文件/命令）以及验证结果，至少 8 个字"
        ));
    }
    let low = t.to_lowercase();
    let low = low.trim_matches(|c: char| c.is_whitespace() || c.is_ascii_punctuation());
    const PERFUNCTORY: &[&str] = &[
        "done",
        "ok",
        "okay",
        "pass",
        "passed",
        "fixed",
        "yes",
        "完成",
        "已完成",
        "做完",
        "做好",
        "通过",
        "好了",
        "好",
        "行",
        "可以",
        "没问题了",
        "搞定",
        "没问题",
        "测试通过",
        "全部完成",
    ];
    // 整句只是敷衍词，或由敷衍词 + 标点/空格拼成（如「全部完成，测试通过」）
    let compact: String = low
        .chars()
        .filter(|c| {
            !c.is_whitespace() && !c.is_ascii_punctuation() && !"，。、；：！？".contains(*c)
        })
        .collect();
    let all_perfunctory = !compact.is_empty()
        && PERFUNCTORY
            .iter()
            .any(|w| compact == w.chars().filter(|c| !c.is_whitespace()).collect::<String>())
        || {
            // 逐段检查：按常见分隔符切开后每一段都是敷衍词
            let segs: Vec<&str> = low
                .split(|c: char| {
                    c.is_whitespace() || c.is_ascii_punctuation() || "，。、；：！？".contains(c)
                })
                .filter(|s| !s.is_empty())
                .collect();
            !segs.is_empty() && segs.iter().all(|s| PERFUNCTORY.contains(s))
        };
    if PERFUNCTORY.contains(&low) || all_perfunctory {
        return Err(format!(
            "证据「{t}」太敷衍：请写清具体做了什么、怎么验证的（命令输出/文件/行号）"
        ));
    }
    // 拒绝「敷衍长句」：如「全部完成了，测试也通过了，没问题」——去掉标点后几乎全是敷衍词
    let words: Vec<&str> = low
        .split(|c: char| {
            c.is_whitespace()
                || c.is_ascii_punctuation()
                || "，。、；：！？（）()「」【】".contains(c)
                || c == '·'
        })
        .filter(|w| !w.is_empty())
        .collect();
    // 判断一个词是不是「填充词」：敷衍词本身，或一个字去掉前后缀虚词后剩下的仍是敷衍词（如「测试也通过了」）
    let filler = |w: &str| -> bool {
        if PERFUNCTORY.contains(&w) {
            return true;
        }
        if w.chars().all(|c| VIRTUAL_PARTICLES.contains(c)) {
            return true;
        }
        // 去掉虚词与程度前缀（「测试也通过了」→「测试通过」、「全部完成了」→「完成」），
        // 剩下的若是敷衍词或敷衍词 + 前缀（测试/工作/任务/代码）则算填充
        let mut core: String = w
            .chars()
            .filter(|c| !VIRTUAL_PARTICLES.contains(*c) && *c != '部')
            .collect();
        for pre in ["完全", "非常", "真的", "已经"] {
            if let Some(r) = core.strip_prefix(pre) {
                core = r.to_string();
            }
        }
        if core.is_empty() {
            return false;
        }
        if PERFUNCTORY.contains(&core.as_str()) || core == "测试通过" || core == "全部做完"
        {
            return true;
        }
        ["测试", "工作", "任务", "代码", "事情", "东西"]
            .iter()
            .any(|pre| {
                core.strip_prefix(pre)
                    .map(|r| PERFUNCTORY.contains(&r))
                    .unwrap_or(false)
            })
    };
    if !words.is_empty() && words.len() >= 2 && words.iter().all(|w| filler(w)) {
        return Err(format!(
            "证据「{t}」太敷衍：全部由「完成/通过」类词拼成；请写明文件/行号/命令与真实输出"
        ));
    }
    // 拒绝纯数字/纯符号/单字重复（如 "12345678"、"aaaaaaaa"、"11111111"）
    let alnum: Vec<char> = t.chars().filter(|c| c.is_alphanumeric()).collect();
    if alnum.len() >= 2 && alnum.iter().all(|c| *c == alnum[0]) {
        return Err("证据不能是重复的单个字符/数字，请写具体内容（文件/命令/输出）".into());
    }
    // 拒绝把验证推给未来：「稍后验证/下轮补/待确认/应该没问题」——证据只能写已经发生、可复核的事
    const DEFERRED: &[&str] = &[
        "稍后验证",
        "稍后再验",
        "下轮补",
        "下一轮补",
        "待确认",
        "待验证",
        "以后再验",
        "回头验证",
        "应该没问题",
        "应该可以",
        "大概没问题",
        "预计通过",
        "理论上可以",
        "还没验证",
        "未验证",
        "尚未验证",
        "TODO",
        "todo",
    ];
    // 大小写不敏感匹配，但 `todo` 要按整词边界匹配：否则 `quorum_todos`、`todos_filter`
    // 这类正常代码标识符会被当成「推给未来」误拒。
    let low_t = t.to_lowercase();
    let is_word = |w: &str| -> bool {
        if w != "todo" {
            return low_t.contains(w);
        }
        let mut from = 0usize;
        while let Some(i) = low_t[from..].find("todo") {
            let start = from + i;
            let end = start + 4;
            let before_ok = low_t[..start]
                .chars()
                .next_back()
                .map(|c| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(true);
            let after_ok = low_t[end..]
                .chars()
                .next()
                .map(|c| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(true);
            if before_ok && after_ok {
                return true;
            }
            from = end;
        }
        false
    };
    if let Some(w) = DEFERRED.iter().find(|w| is_word(&w.to_lowercase())) {
        return Err(format!(
            "证据「{t}」包含「{w}」：证据只能记录已经做完并验证过的事，不能把验证推给未来轮次；请先真的跑一遍命令/读一遍代码，再把输出摘要与文件:行号写进来"
        ));
    }
    // 拒绝「只有做法、没有任何可复核锚点」：没有路径/行号/命令输出之类可查证线索
    if !note_has_real_anchor(t) {
        return Err(format!(
            "证据「{t}」缺少可复核的锚点：只写结论不算证据。请改成这三种写法之一——①`文件:行号` + 做了什么（如 src/goal.rs:553 新增 criteria_quality）；②`命令` + 真实输出片段（如 `cargo test` 输出 141 passed）；③测试名 + 结果。纯描述、纯数字、纯引号都不算锚点"
        ));
    }
    Ok(())
}

/// 证据的「硬锚点」判定（与 criteria 的可验证物区分）：
/// - `文件:行号`：冒号后跟数字，且冒号前像路径/文件名；
/// - `第N行`：中文行号引用；
/// - 命令 + 输出：反引号/命令行 + passed/failed/exit/输出 等结果词之一；
/// - 测试名 + 结果：`xxx` 出现在 passed/ok 附近。
/// 纯数字（版本号、百分比）、纯引号、只有冒号都不算。
pub fn note_has_real_anchor(note: &str) -> bool {
    let t = note.trim();
    let low = t.to_lowercase();
    // ① 文件:行号 —— 冒号后是 1~5 位数字，冒号前有 '/' 或看起来是文件名（含 . 或长于 3 的非数字串）
    for (i, c) in t.char_indices() {
        if c != ':' && c != '：' {
            continue;
        }
        let after: String = t[i + c.len_utf8()..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if after.is_empty() || after.len() > 7 {
            continue;
        }
        let before: String = t[..i]
            .chars()
            .rev()
            .take_while(|c| !c.is_whitespace() && !"，。、；：！？（）()「」【】`\"'".contains(*c))
            .collect();
        let before: String = before.chars().rev().collect();
        if before.contains('/') {
            return true;
        }
    }
    // ② 中文行号：第3311行 / 第 3311 行
    if t.contains('第') && t.contains('行') {
        let ok = t.split('第').any(|seg| {
            seg.chars()
                .next()
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
        });
        if ok {
            return true;
        }
    }
    // ③ 命令 + 输出片段：结果词必须与命令/测试词同现
    has_command_output_pair(t, &low)
}

/// 命令 + 输出片段同现判定：证据要能被人照着复现，所以必须同时有
/// 「能跑的东西」与「跑出来的结果」。
pub fn has_command_output_pair(t: &str, low: &str) -> bool {
    // 要求具体结果词（不是「输出了…」这种含糊说法）
    let has_result = low.contains("test result")
        || low.contains("ok.")
        || low.contains("passed")
        || low.contains("pass")
        || low.contains("failed")
        || low.contains("error")
        || low.contains("exit 0")
        || low.contains("exit=")
        || low.contains("state=")
        || t.contains("通过")
        || t.contains('✓')
        || t.contains('✗');
    let has_cmd = low.contains("cargo ")
        || low.contains("npm ")
        || low.contains("pnpm ")
        || low.contains("yarn ")
        || low.contains("python")
        || low.contains("pytest")
        || low.contains("grep ")
        || low.contains("curl ")
        || low.contains("vibe-goal ")
        || low.contains("goal ")
        || low.contains("git ")
        || low.contains("输出")
        || t.contains('`');
    has_result && has_cmd
}

/// 验收标准里「万能词」：写了等于没写，无法判定做到没做到。
/// 「完成/可用/正常/优化得更好」这类词单独成句时任何任务都能声称满足，
/// 必须逼出可验证物（数字阈值、文件:行号、命令与输出、引号里的具体行为）。
const VAGUE_CRITERIA_WORDS: &[&str] = &[
    "完成",
    "已完成",
    "做完",
    "做好",
    "可用",
    "能用",
    "正常",
    "正确",
    "良好",
    "稳定",
    "健壮",
    "合理",
    "完善",
    "优化",
    "更好",
    "改进",
    "提升",
    "清晰",
    "简洁",
    "干净",
    "没问题",
    "符合预期",
    "功能齐全",
    "体验好",
    "能跑",
    "能运行",
    "能工作",
    "支持",
    "实现",
    "修复",
    "修好",
    "解决",
];

fn criteria_anchor_hits(s: &str) -> Vec<&'static str> {
    let mut hits = Vec::new();
    if s.chars().any(|c| c.is_ascii_digit()) {
        hits.push("数字");
    }
    // 文件:行号（`src/goal.rs:3311`、`goal.rs 第3311行`）
    if s.contains("第") && s.contains('行') {
        hits.push("文件:行号");
    }
    if s.contains('/') || s.contains('\\') {
        hits.push("路径");
    }
    // 引号/反引号里的具体行为或输出片段
    if s.contains('`') || s.contains('「') || s.contains('“') {
        hits.push("引号内容");
    }
    let low = s.to_lowercase();
    for cmd in [
        "cargo",
        "npm ",
        "pnpm",
        "python",
        "grep",
        "goal evidence",
        "vibe-goal",
        "test",
        "单测",
        "命令",
        "输出",
        "exit",
        "passed",
        "failed",
        "http",
    ] {
        if low.contains(cmd) {
            hits.push("命令/输出");
            break;
        }
    }
    // 「文件」「字段」「函数」「枚」「个」「行」「列」「秒」「字」等可数名词 + 上面数字，组合起来才是可验证物；
    // 单有数字也可能是版本号/序号，因此「命令/输出/路径/引号」任一命中即算，纯数字需配合量词或冒号。
    hits
}

/// 验收标准质量校验：拒绝「没法验收」的万能标准。
///
/// 判定顺序：
/// 1) 太短（<12 字）且没有任何可验证物；
/// 2) 整条由万能词拼成（「功能完成且正常可用」）；
/// 3) 完全没有可验证物（数字 / 文件:行号 / 路径 / 引号内容 / 命令与输出）。
pub fn criteria_quality(c: &str) -> Result<(), String> {
    let t = c.trim();
    let n = t.chars().count();
    if n < 6 {
        return Err(format!(
            "验收标准「{t}」太短（{n} 字）：要写到能判定的程度，例如「status 输出新增 X 行，含 Y 与 Z」或「`cargo test` 中 N 个用例覆盖 A/B 两路径」"
        ));
    }
    if n < 12 && criteria_anchor_hits(t).is_empty() {
        return Err(format!(
            "验收标准「{t}」太短且没有可验证物：请补上数字阈值、文件:行号、命令与输出或引号里的具体行为"
        ));
    }
    // 整条由万能词拼成：按分隔符切开后每一段都是万能词（含其去掉虚词后的核心词）
    let segs: Vec<String> = t
        .split(|c: char| {
            c.is_whitespace()
                || c.is_ascii_punctuation()
                || "，。、；：！？（）()「」【】".contains(c)
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let core = |w: &str| -> String {
        let mut s: String = w
            .chars()
            .filter(|c| !VIRTUAL_PARTICLES.contains(*c) && *c != '部' && *c != '地')
            .collect();
        for pre in [
            "功能", "结果", "整体", "代码", "任务", "工作", "系统", "体验",
        ] {
            if let Some(r) = s.strip_prefix(pre) {
                s = r.to_string();
            }
        }
        s
    };
    let is_vague = |w: &str| -> bool {
        if VAGUE_CRITERIA_WORDS.contains(&w) {
            return true;
        }
        // 去掉虚词与「功能/系统/体验」类前缀后仍是万能词（「功能正常」「体验更好」）
        let k = core(w);
        !k.is_empty() && VAGUE_CRITERIA_WORDS.contains(&k.as_str())
    };
    if segs.len() >= 2 && segs.iter().all(|s| is_vague(s)) {
        return Err(format!(
            "验收标准「{t}」全是「完成/可用/正常」类万能词，任何任务都能声称满足；请改成可判定的描述（数字阈值 / 文件:行号 / 命令与输出 / 引号里的具体行为）"
        ));
    }
    // 有可验证物就直接通过：即使写着「功能正常」，只要给了判定依据就能验收。
    if criteria_anchor_hits(t).is_empty() {
        return Err(format!(
            "验收标准「{t}」没有可验证物：请给出数字阈值、文件:行号、命令与输出，或把具体行为写进引号（例如「`status` 输出一行『标准体检：N 条不合格』」）"
        ));
    }
    Ok(())
}

/// 整个 goal 的标准体检：返回每条不合格标准的 (task_id, criterion_no, 原文, 原因)。
/// 只检查还没完成的任务：已完成任务是既成事实，追溯它的历史标准只会让 verify 永远 FAIL，
/// 反而逼人去绕过门禁；它们的标准仍在报告里展示（不阻断）。
pub fn criteria_audit(st: &GoalState) -> Vec<(String, usize, String, String)> {
    let mut out = Vec::new();
    for t in &st.tasks {
        if t.status == "achieved" {
            continue;
        }
        for (i, c) in t.criteria.iter().enumerate() {
            if let Err(e) = criteria_quality(c) {
                out.push((t.id.clone(), i + 1, c.clone(), e));
            }
        }
    }
    out
}

/// 标准体检的一行摘要（status / verify / 报告三处共用同一措辞）。
pub fn criteria_audit_line(st: &GoalState) -> String {
    let bad = criteria_audit(st);
    let open: usize = st
        .tasks
        .iter()
        .filter(|t| t.status != "achieved")
        .map(|t| t.criteria.len())
        .sum();
    let done_criteria: usize = st
        .tasks
        .iter()
        .filter(|t| t.status == "achieved")
        .map(|t| t.criteria.len())
        .sum();
    let tail = if done_criteria > 0 {
        format!("（已完成任务的 {done_criteria} 条历史标准不追溯）")
    } else {
        String::new()
    };
    if bad.is_empty() {
        return format!(
            "标准体检：{open} 条验收标准全部可判定（有数字/锚点/命令或具体行为）{tail}"
        );
    }
    let hit: Vec<String> = bad
        .iter()
        .map(|(id, n, _, _)| format!("{id}#{n}"))
        .collect();
    format!(
        "标准体检：{open} 条里 {} 条不合格（{}）——这类标准无法判定是否做到，请改成可验证描述{tail}",
        bad.len(),
        hit.join("、")
    )
}

/// 归一化证据文本用于查重：去空白/标点/大小写，剔除虚词与常见前缀差异。
pub fn evidence_fingerprint(note: &str) -> String {
    note.chars()
        .filter(|c| {
            !c.is_whitespace()
                && !c.is_ascii_punctuation()
                && !"，。、；：！？`'\"()（）【】[]{}<>".contains(*c)
        })
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 渲染证据/过程记录时的通用可读性格式化：把一整段挤在单行的长文本按换行与中文句末
/// 标点（。；！？）拆成多行；总长超过 `max_chars` 时在句子边界截断并注明原文位置，
/// 避免 report 里出现「一行几百字没有换行、同一个长证据贴两遍」。
///
/// 返回的每一行已带 `indent` 前缀（第一行由调用方负责加 `- 证据：` 之类前缀时传空
/// indent）；空/纯空白输入返回空 Vec，由调用方用占位兜底。截断时文本末尾追加
/// `…（已截断，全文见 state.json 原始记录）`。
pub fn format_evidence_lines(note: &str, max_chars: usize, indent: &str) -> Vec<String> {
    let raw = note.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    let max_chars = max_chars.max(24);
    // 先按换行拆段，再按中文句末标点拆句（保留标点）；代码围栏 ` ``` ` 内原样保留。
    let mut pieces: Vec<String> = Vec::new();
    let mut in_fence = false;
    for seg in raw.replace("\r\n", "\n").replace('\r', "\n").lines() {
        let line = seg.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("```") {
            in_fence = !in_fence;
            pieces.push(line.to_string());
            continue;
        }
        if in_fence {
            pieces.push(line.to_string());
            continue;
        }
        let mut cur = String::new();
        for ch in line.chars() {
            cur.push(ch);
            if matches!(ch, '。' | '；' | '！' | '？' | ';') {
                let t = cur.trim();
                if !t.is_empty() {
                    pieces.push(t.to_string());
                }
                cur.clear();
            }
        }
        let t = cur.trim();
        if !t.is_empty() {
            pieces.push(t.to_string());
        }
    }
    const SUFFIX: &str = "…（已截断，全文见 state.json 原始记录）";
    let mut out: Vec<String> = Vec::new();
    let mut used = 0usize;
    let mut truncated = false;
    for (i, piece) in pieces.iter().enumerate() {
        let plen = piece.chars().count();
        let sep = if i == 0 { 0 } else { 1 }; // 纯计数时的分隔估算
        if used + plen + sep <= max_chars {
            out.push(format!("{indent}{piece}"));
            used += plen + sep;
        } else {
            // 放不下：若还剩空间则在本句内截断，否则直接省略剩余句子
            let remain = max_chars.saturating_sub(used + sep);
            if remain >= 8 {
                let mut t: String = piece.chars().take(remain.saturating_sub(1)).collect();
                t.push('…');
                out.push(format!("{indent}{t}"));
            }
            truncated = true;
            break;
        }
    }
    if truncated {
        out.push(format!("{indent}{SUFFIX}"));
    }
    out
}

/// 同任务内按 `evidence_fingerprint` 去重证据（保留首次出现；空指纹原样保留，避免误合并）。
pub fn dedup_evidence_notes<'a>(notes: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for n in notes {
        let fp = evidence_fingerprint(n);
        if fp.is_empty() || seen.insert(fp) {
            out.push(n);
        }
    }
    out
}

/// 证据查重：同一任务内相同/近乎相同的证据（同一 criterion 或跨 criterion 复贴同一句）不允许重复。
pub fn duplicate_evidence(t: &Task, criterion: usize, note: &str) -> Option<String> {
    let fp = evidence_fingerprint(note);
    if fp.is_empty() {
        return None;
    }
    for e in &t.evidence {
        if e.criterion == criterion && evidence_fingerprint(&e.note) == fp {
            return Some(format!(
                "与已有证据重复（同 criterion {criterion}）：{}",
                e.note.chars().take(60).collect::<String>()
            ));
        }
        // 跨 criterion 复贴同一句也拒绝（避免用一条证据填满多条标准）
        if evidence_fingerprint(&e.note) == fp {
            return Some(format!(
                "该证据已用于 criterion {}，不能原样复贴到 criterion {criterion}",
                e.criterion
            ));
        }
    }
    None
}

/// 证据可复核档位：决定这条证据能不能被别人照着复原。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reviewability {
    /// 可定位：写到了存在文件的具体行（文件 + 行号都在，且行号不超过文件行数）
    Locatable,
    /// 可复现：写了命令 + 真实输出片段（照着跑能得到同样结果）
    Reproducible,
    /// 形式化：只有描述，没有可查证线索
    Formal,
}

impl Reviewability {
    pub fn label(self) -> &'static str {
        match self {
            Reviewability::Locatable => "可定位",
            Reviewability::Reproducible => "可复现",
            Reviewability::Formal => "形式化",
        }
    }
}

/// 从证据文本里抽出 `文件:行号` 引用，只保留文件真实存在且行号在文件行数内的。
/// 返回「可定位」的 (文件, 行号) 列表；抽不到或对不上就返回空。
pub fn locate_anchor_refs(note: &str, dir: &Path) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for raw in
        note.split(|c: char| c.is_whitespace() || "，。、；！？（）()「」【】`\"'".contains(c))
    {
        let t = raw.trim_matches(|c: char| ",;!?()[]{}<>".contains(c));
        let (head, tail) = match t.rsplit_once(':') {
            Some(v) => v,
            None => continue,
        };
        // 允许 `path:12-34`，只看起始行
        let start = tail.split('-').next().unwrap_or("");
        let line: usize = match start.parse() {
            Ok(v) => v,
            Err(_) => continue,
        };
        if line == 0 || head.is_empty() || head.contains("://") {
            continue;
        }
        if !extract_paths(&format!("{head}:{line}"))
            .iter()
            .any(|p| p == head)
        {
            continue;
        }
        let abs = PathBuf::from(head);
        let rel = dir.join(head);
        let path = if abs.is_file() {
            abs
        } else if rel.is_file() {
            rel
        } else {
            continue;
        };
        let total = std::fs::read_to_string(&path)
            .map(|s| s.lines().count())
            .unwrap_or(0);
        if total == 0 || line > total {
            continue;
        }
        if !out.iter().any(|(f, l)| f == head && *l == line) {
            out.push((head.to_string(), line));
        }
    }
    out
}

/// 把一条证据归到三档之一：先看是否可定位（真存在文件+行号），再看是否可复现（命令+输出），
/// 都不满足就是形式化。
pub fn evidence_reviewability(note: &str, dir: &Path) -> Reviewability {
    if !locate_anchor_refs(note, dir).is_empty() {
        return Reviewability::Locatable;
    }
    if note_has_real_anchor(note) && has_command_output_pair(note, &note.to_lowercase()) {
        return Reviewability::Reproducible;
    }
    if PathBuf::from(note.trim()).exists() {
        return Reviewability::Reproducible;
    }
    Reviewability::Formal
}

/// 全 goal 证据可复核率汇总：(可定位, 可复现, 形式化, 形式化明细)
pub fn evidence_reviewability_stats(
    st: &GoalState,
    dir: &Path,
) -> (usize, usize, usize, Vec<(String, usize, String)>) {
    let (mut loc, mut rep, mut form) = (0usize, 0usize, 0usize);
    let mut formal_list: Vec<(String, usize, String)> = Vec::new();
    for t in &st.tasks {
        for e in &t.evidence {
            if e.criterion == 0 {
                continue;
            }
            match evidence_reviewability(&e.note, dir) {
                Reviewability::Locatable => loc += 1,
                Reviewability::Reproducible => rep += 1,
                Reviewability::Formal => {
                    form += 1;
                    formal_list.push((
                        t.id.clone(),
                        e.criterion,
                        e.note.chars().take(60).collect::<String>(),
                    ));
                }
            }
        }
    }
    (loc, rep, form, formal_list)
}

/// 可复核率一行摘要（verify/status/report 共用同一措辞）。
pub fn reviewability_line(st: &GoalState, dir: &Path) -> String {
    let (loc, rep, form, list) = evidence_reviewability_stats(st, dir);
    let total = loc + rep + form;
    if total == 0 {
        return "证据可复核率：暂无证据".to_string();
    }
    let pct = (loc + rep) * 100 / total;
    let mut s = format!(
        "证据可复核率：{}/{} 条可复核（{}%）——可定位 {loc}、可复现 {rep}、形式化 {form}",
        loc + rep,
        total,
        pct
    );
    if !list.is_empty() {
        let detail: Vec<String> = list
            .iter()
            .take(6)
            .map(|(id, c, n)| format!("{id}#{c}「{n}」"))
            .collect();
        s.push_str(&format!(
            "；形式化：{}{}。重修建议：把形式化证据改成「文件:行号 + 改动」或「命令 + 输出片段」后重新记一条",
            detail.join("、"),
            if list.len() > 6 {
                format!(" 等 {} 条", list.len())
            } else {
                String::new()
            }
        ));
    } else {
        s.push_str("；全部证据都可复核");
    }
    s
}

/// 结构化锚点校验：`<evidence file="src/x.rs" line="3311"/>` 这类标签给的信息，
/// 文件不存在/行号越界要给出具体报错，而不是静默当字符串拼起来。
pub fn check_anchor_ref(file: &str, line: Option<usize>, dir: &Path) -> Result<(), String> {
    let file = file.trim();
    if file.is_empty() {
        return Ok(());
    }
    let abs = PathBuf::from(file);
    let rel = dir.join(file);
    let path = if abs.is_file() {
        abs
    } else if rel.is_file() {
        rel
    } else {
        return Err(format!(
            "证据锚点里的文件「{file}」不存在（当前目录是 {}）：请写真实存在的相对路径，例如 src/goal.rs",
            dir.display()
        ));
    };
    if let Some(n) = line {
        let total = std::fs::read_to_string(&path)
            .map(|s| s.lines().count())
            .unwrap_or(0);
        if n == 0 || n > total {
            return Err(format!(
                "证据锚点里的第 {n} 行不存在（{file} 只有 {total} 行）：核对行号后重写"
            ));
        }
    }
    Ok(())
}

/// 从 note 开头的「文件:行号 —」结构化锚点里拆出 (文件, 行号)；
/// 说明里自带的 `path:N` 引用走 locate_anchor_refs / validate_evidence_entry 的校验。
pub fn split_anchor_ref(note: &str) -> Option<(String, Option<usize>)> {
    let head = note.split('—').next().unwrap_or("").trim();
    let (file, tail) = head.rsplit_once(':')?;
    let line = tail.trim().parse::<usize>().ok();
    if !extract_paths(&format!("{file}:1"))
        .iter()
        .any(|p| p == file)
    {
        return None;
    }
    Some((file.to_string(), line))
}

/// 证据锚点有效性（achieve 门禁用的宽松版，与 evidence_quality 的严格判定互补）：
/// - 存在文件的具体行（locate_anchor_refs 命中）
/// - 存在文件路径（extract_paths 命中 dir 内或绝对存在）
/// - 或命令 + 输出片段（has_command_output_pair）
/// 无锚点的长句也拒绝（「全做完了并仔细检查过」这类没有可查证内容）。
pub fn evidence_has_anchor(note: &str, dir: &Path) -> bool {
    if !locate_anchor_refs(note, dir).is_empty() {
        return true;
    }
    let existing = extract_paths(note)
        .iter()
        .any(|p| PathBuf::from(p).exists() || dir.join(p).exists());
    if existing {
        return true;
    }
    let t = note.trim();
    has_command_output_pair(t, &t.to_lowercase())
}

/// 综合证据校验（写入/achieve 门禁共用）：
/// 1) evidence_quality 格式/敷衍词；2) 查重；3) 锚点存在/可复核。
pub fn validate_evidence_entry(
    t: &Task,
    criterion: usize,
    note: &str,
    dir: &Path,
) -> Result<(), String> {
    evidence_quality(note)?;
    if let Some(d) = duplicate_evidence(t, criterion, note) {
        return Err(format!("证据被拒：{d}；请写新的、独立的验证内容"));
    }
    if !evidence_has_anchor(note, dir) {
        return Err(format!(
            "证据「{}」缺少真实可复核锚点：请写存在的文件路径/命令行/真实输出数字（如 `cargo test passed`、src/x.rs:10、exit 0）",
            note.chars().take(80).collect::<String>()
        ));
    }
    // 证据里若写了 `文件:行号`，那行必须真的存在——写错行号等于不可复核
    for (raw, tail) in note
        .split(|c: char| c.is_whitespace() || "，。、；：！？（）()「」【】`\"'".contains(c))
        .filter_map(|w| w.rsplit_once(':'))
    {
        let head = raw.trim_matches(|c: char| ",;!?()[]{}<>".contains(c));
        let start = tail.trim_matches(|c: char| ",;!?()[]{}<>".contains(c));
        let start = start.split('-').next().unwrap_or("");
        let line: usize = match start.parse() {
            Ok(v) => v,
            Err(_) => continue,
        };
        if line == 0
            || !extract_paths(&format!("{head}:{line}"))
                .iter()
                .any(|p| p == head)
        {
            continue;
        }
        let abs = PathBuf::from(head);
        let rel = dir.join(head);
        let path = if abs.is_file() {
            abs
        } else if rel.is_file() {
            rel
        } else {
            // 文件不存在：交给 missing_anchors 的警告路径，这里不当作硬错误
            continue;
        };
        let total = std::fs::read_to_string(&path)
            .map(|s| s.lines().count())
            .unwrap_or(0);
        if total == 0 || line > total {
            return Err(format!(
                "证据「{}」引用的第 {line} 行不存在（{head} 只有 {total} 行）：核对行号后重新记一条",
                note.chars().take(60).collect::<String>()
            ));
        }
    }
    Ok(())
}

/// 当前处于 active 的阶段下标；没有则返回第一个未完成（pending）阶段的下标。
pub fn current_phase_index(t: &Task) -> Option<usize> {
    if let Some(i) = t.phases.iter().position(|p| p.status_eff() == "active") {
        return Some(i);
    }
    t.phases.iter().position(|p| p.status_eff() == "pending")
}

/// 阶段是否全部完成（无阶段 = 视为完成，兼容老任务）。
pub fn phases_done(t: &Task) -> bool {
    t.phases.is_empty() || t.phases.iter().all(|p| p.satisfied())
}

/// 进入下一个阶段：当前 active 标为 passed，下一个 pending 标为 active。
/// 返回新进入的阶段名。若没有可进入的阶段返回 None（不修改）。
pub fn phase_advance(t: &mut Task, note: &str, now: i64) -> Option<String> {
    if t.phases.is_empty() {
        return None;
    }
    // 先把第一个 pending 设为 active（若尚无 active）
    let active_idx = t.phases.iter().position(|p| p.status_eff() == "active");
    match active_idx {
        Some(i) => {
            t.phases[i].status = "passed".into();
            if !note.is_empty() {
                t.phases[i].note = note.to_string();
            }
            t.phases[i].ts = now;
        }
        None => {
            // 没有 active：把第一个 pending 激活并直接完成它
            let i = t.phases.iter().position(|p| p.status_eff() == "pending")?;
            t.phases[i].status = "passed".into();
            if !note.is_empty() {
                t.phases[i].note = note.to_string();
            }
            t.phases[i].ts = now;
        }
    }
    if let Some(next) = t.phases.iter().position(|p| p.status_eff() == "pending") {
        t.phases[next].status = "active".into();
        t.phases[next].ts = now;
        return Some(t.phases[next].name.clone());
    }
    None
}

/// 跳过当前阶段（标 skipped，进入下一个）。第一个阶段不允许 skip（research 是理解现状的基础）。
pub fn phase_skip(t: &mut Task, reason: &str, now: i64) -> Result<Option<String>, String> {
    if t.phases.is_empty() {
        return Err("该任务没有阶段".into());
    }
    let i = current_phase_index(t).ok_or("所有阶段已完成")?;
    if i == 0 && t.methodology != "light" && t.methodology != "custom" {
        // 允许 skip 但要求理由非空；不做硬性禁止（自定义模板可能没有 research）
    }
    t.phases[i].status = "skipped".into();
    t.phases[i].note = reason.to_string();
    t.phases[i].ts = now;
    if let Some(next) = t.phases.iter().position(|p| p.status_eff() == "pending") {
        t.phases[next].status = "active".into();
        t.phases[next].ts = now;
        return Ok(Some(t.phases[next].name.clone()));
    }
    Ok(None)
}

/// 给当前阶段写备注（不改变状态）。
pub fn phase_note(t: &mut Task, note: &str, now: i64) -> Result<String, String> {
    let i = current_phase_index(t).ok_or("所有阶段已完成")?;
    t.phases[i].note = note.to_string();
    t.phases[i].ts = now;
    Ok(t.phases[i].name.clone())
}

/// 把第一个 pending 阶段设为 active（start 时调用；幂等）。
pub fn phases_activate_first(t: &mut Task, now: i64) {
    if t.phases.is_empty() {
        return;
    }
    if t.phases.iter().any(|p| p.status_eff() == "active") {
        return;
    }
    if let Some(i) = t.phases.iter().position(|p| p.status_eff() == "pending") {
        t.phases[i].status = "active".into();
        t.phases[i].ts = now;
    }
}

/// 渲染当前阶段行（用于续跑提示/status/current）。
pub fn render_phases_line(t: &Task) -> String {
    if t.phases.is_empty() {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    for p in &t.phases {
        let mark = match p.status_eff() {
            "passed" => "✓",
            "skipped" => "⤼",
            "active" => "▶",
            "blocked" => "⛔",
            _ => "·",
        };
        parts.push(format!("{mark}{}", p.name));
    }
    parts.join(" → ")
}

/// 已覆盖的验收标准序号集合。
pub fn covered_criteria(t: &Task) -> BTreeSet<usize> {
    t.evidence
        .iter()
        .filter(|e| e.criterion >= 1)
        .map(|e| e.criterion)
        .collect()
}

/// validate 轮数门禁（纯函数，便于单测）：
/// 有 validate 且有验收标准时，必须连续通过 min_validate_rounds_eff() 轮才允许 achieve；
/// 返回 None = 放行，Some(说明) = 拒绝。
pub fn validate_rounds_gate(t: &Task) -> Option<String> {
    if t.validate.is_empty() || t.criteria.is_empty() {
        return None;
    }
    let need = t.min_validate_rounds_eff();
    let have = t.validate_passes;
    if have >= need {
        return None;
    }
    Some(format!(
        "validate（`{}`）只连续通过 {have}/{need} 轮（还差 {} 轮）。每轮 Stop hook 会自动跑一次 validate，再推进 {} 轮后即可 achieve。",
        t.validate,
        need - have,
        need - have
    ))
}

/// 把一次 validate 结果应用到任务上。
///
/// 关键约束：validate 通过只说明「构建/测试是绿的」，不能证明每条验收标准都真的做到。
/// 因此通过只自动记 **criterion 1**（且必须连续通过 `min_validate_rounds_eff()` 轮），
/// criterion >= 2 必须由 agent 用 `goal evidence --criterion N` 或 `<evidence .../>` 标签逐条给证据。
pub fn apply_validate(task: &mut Task, ok: Option<String>, now: i64) -> &'static str {
    match ok {
        Some(note) => {
            task.validate_fail_count = 0;
            task.validate_retry_after = 0;
            task.validate_passes = task.validate_passes.saturating_add(1);
            let need = task.min_validate_rounds_eff();
            let covered = covered_criteria(task);
            if task.criteria.is_empty() || covered.contains(&1) || task.validate_passes < need {
                return "passed";
            }
            task.evidence.push(Evidence {
                ts: now,
                criterion: 1,
                note: format!("validate 连续通过 {} 轮：{note}", task.validate_passes),
                auto: true,
            });
            "recorded-c1"
        }
        None => {
            task.validate_passes = 0;
            task.validate_fail_count = task.validate_fail_count.saturating_add(1);
            task.validate_retry_after = now + validate_retry_backoff_secs(task.validate_fail_count);
            "failed"
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Budget {
    pub turns_used: u64,
    pub turns_max: u64,
    pub tokens_used: u64,
    pub tokens_max: u64,
    pub minutes_max: u64,
    pub started_at: i64,
    /// 暂停累计秒数
    #[serde(default)]
    pub paused_total_secs: i64,
    #[serde(default)]
    pub paused_at: i64,
    /// 预算来源：prompt（从目标文本自动识别）/ flag（--turns 等显式参数）/ ""（未设置）
    #[serde(default)]
    pub origin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HistoryEntry {
    pub ts: i64,
    pub event: String,
    pub note: String,
}

/// watchdog 最近投递记录：防止多个 watchdog 周期/多个会话重复把同一条续跑指令灌进终端。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DeliveryRec {
    pub ts: i64,
    /// 投递类型：nudge / rotate / kickoff / ...
    pub kind: String,
    /// 内容摘要（用于判断「同一条消息」）
    pub digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalState {
    #[serde(default = "default_version")]
    pub version: u32,
    pub goal_id: String,
    pub mission: String,
    pub lifecycle: String,
    #[serde(default)]
    pub cursor: String,
    #[serde(default)]
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub budget: Budget,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub started_at: Option<i64>,
    #[serde(default)]
    pub ended_at: Option<i64>,
    #[serde(default)]
    pub ended_reason: Option<String>,
    #[serde(default)]
    pub transcript_path: String,
    #[serde(default)]
    pub transcript_offset: u64,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
    #[serde(default)]
    pub stop_hook_driver: bool,
    /// 连续被 Stop hook 顶回来的轮数（有实质进展就清零），用于防死循环
    #[serde(default)]
    pub consecutive_blocks: u32,
    /// 最近一次实质进展（记证据 / 通过 validate / 完成任务）的时间
    #[serde(default)]
    pub last_progress_at: i64,
    /// 暂停原因来源：human-attached / auto-stalled / ""（人工 pause）
    #[serde(default)]
    pub paused_by: String,
    /// 距上次实质进展（evidence/achieve）已经连续 block 了多少轮
    #[serde(default)]
    pub turns_since_progress: u32,
    /// watchdog 最近投递记录（去重/退避用；只保留最近若干条）
    #[serde(default)]
    pub recent_deliveries: Vec<DeliveryRec>,
    /// rotate 后为 true：提示新会话先读其会话目录下的 `handoff.md`（有进展后清零）
    #[serde(default)]
    pub handoff_pending: bool,
    /// watchdog/自动动作失败计数（rotate-failed / rebuild-failed / missing 等）
    #[serde(default)]
    pub action_fail_count: u32,
    /// 失败动作重试退避截止时间（epoch 秒；0=无退避）
    #[serde(default)]
    pub action_retry_after: i64,
    /// 最近一次失败动作摘要（成功动作清空）
    #[serde(default)]
    pub last_action_error: String,
    /// token 统计去重：上一条已计入的 assistant message.id（同一 message 在 transcript 里
    /// 会按 thinking / tool_use / text 分多条写入且 usage 相同，只计一次，避免高估 ~1.76x）
    #[serde(default)]
    pub tally_last_msg_id: String,
    /// 最近一次模型请求的上下文 token 数（input + cache_creation + cache_read）
    /// —— 比 transcript 字节数更直接的「上下文还剩多少余量」指标，用于 rotate 决策
    #[serde(default)]
    pub context_tokens: u64,
    /// 本次 goal（或 rotate 以来）观察到的上下文峰值 token 数
    #[serde(default)]
    pub context_peak_tokens: u64,
    /// 被去重的重复 assistant 记录条数（审计用：体现 token 计量修正前的高估量）
    #[serde(default)]
    pub deduped_records: u64,
    /// 绑定的 tmux 会话名（start 时取 VIBE_ANCHOR_SESSION；同一目录有多个会话时，
    /// 只有这个会话的 Stop/SessionStart hook 能驱动 goal——防止 rotate 后旧大会话
    /// 把 session_id 抢回去、用巨大上下文继续跑。空 = 未绑定（兼容旧 state / 手动调用））
    #[serde(default)]
    pub bound_tmux_session: String,
    /// 连续没有进展的 watchdog nudge 次数（mark_progress 清零；达到上限后 watchdog
    /// 自动 pause 交给人，避免每 10 分钟灌一次续跑提示空转烧 token）
    #[serde(default)]
    pub nudge_no_progress_count: u32,
    /// Stop hook 每轮续跑提示是否用紧凑版（默认 true：固定样板 ~800 字符 vs 完整版 ~2000 字符，
    /// 每轮都会进上下文反复计费）。完整指南在 SessionStart 首轮与 goal start 输出一次；
    /// 设 false 或环境变量 GOAL_PROMPT=full 可回退完整版。
    #[serde(default = "default_compact_prompt")]
    pub compact_prompt: bool,
}

fn default_compact_prompt() -> bool {
    true
}

/// 连续 block 超过这个数且长时间没有实质进展 → 放行并提示需要人
pub const MAX_CONSECUTIVE_BLOCKS: u32 = 30;
/// 连续多少轮没有新证据/进展就加「停滞警告」
pub const STALL_WARN_TURNS: u32 = 5;
/// 连续多少轮没有新证据/进展就加「严重停滞」强提示
pub const STALL_STRONG_TURNS: u32 = 15;
/// 长时间无进展的定义（秒）
pub const NO_PROGRESS_SECS: i64 = 45 * 60;
/// transcript 超过这个体量就建议 rotate（换新会话、重新基线，保住 goal）
pub const ROTATE_BYTES: u64 = 40 * 1024 * 1024;
/// 最近一次请求的上下文 token 数超过这个阈值就建议 rotate（默认 100k）。
/// 这是比 transcript 字节数更直接的「上下文成本」指标：cache_read 随上下文线性增长，
/// 上下文越长，每轮越贵。取值依据是本机实测：单轮上下文均值约 89k、约 36% 的往返超过
/// 100k，而 cache_read 占全部 token 的约 96%——把阈值从 150k 下调到 100k 能在多数往返
/// 仍保有完整工作上下文的前提下砍掉最贵的一截。可用环境变量 GOAL_ROTATE_CONTEXT_TOKENS 覆盖。
pub const ROTATE_CONTEXT_TOKENS: u64 = 100_000;

/// 纯函数：解析 rotate 上下文阈值（测试友好，不碰环境）。
/// 空/缺省/非法 → 默认 ROTATE_CONTEXT_TOKENS；<=0 → 关闭该维度（u64::MAX）。
pub fn parse_rotate_context_threshold(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse::<i64>().ok())
        .map(|v| if v <= 0 { u64::MAX } else { v as u64 })
        .unwrap_or(ROTATE_CONTEXT_TOKENS)
}

/// rotate 上下文阈值（环境变量 GOAL_ROTATE_CONTEXT_TOKENS 覆盖；<=0 表示关闭该维度，
/// 只按 transcript 字节判断）。
pub fn rotate_context_threshold() -> u64 {
    parse_rotate_context_threshold(std::env::var("GOAL_ROTATE_CONTEXT_TOKENS").ok().as_deref())
}

/// 是否需要 rotate（纯函数）：transcript 字节超阈值，或最近一次请求的上下文 token 超阈值。
/// hook 的【上下文将满】提示与 watchdog 的自动 rotate 共用同一判定。
pub fn rotate_needed(transcript_bytes: u64, context_tokens: u64) -> bool {
    transcript_bytes >= ROTATE_BYTES || context_tokens >= rotate_context_threshold()
}
/// 同一条 watchdog 投递在该窗口内只发一次（秒）；避免多 timer 周期重复灌消息
pub const DELIVERY_DEDUP_SECS: i64 = 600;
/// 进展回退（turns_since_progress>=3）时，续跑投递的退避基数（秒）：nudge 间隔随停滞轮数拉长
pub const NUDGE_BACKOFF_BASE_SECS: i64 = 600;
/// recent_deliveries 最多保留条数
pub const MAX_DELIVERIES: usize = 20;
/// watchdog 自动动作（rebuild/rotate/missing）失败后的重试退避：基数 60s，指数增长，封顶 30 分钟
pub const ACTION_RETRY_BASE_SECS: i64 = 60;
pub const ACTION_RETRY_MAX_SECS: i64 = 1800;

/// 纯函数：第 fail_count 次动作失败后的退避秒数（0 次=0）。
pub fn action_retry_backoff_secs(fail_count: u32) -> i64 {
    if fail_count == 0 {
        return 0;
    }
    let shift = (fail_count - 1).min(6);
    let raw = ACTION_RETRY_BASE_SECS.saturating_mul(1i64 << shift);
    raw.min(ACTION_RETRY_MAX_SECS)
}

/// 纯函数：动作是否仍在失败退避窗口内（watchdog 该跳过自动重建/rotate）。
pub fn action_in_backoff(st: &GoalState, now: i64) -> bool {
    st.action_retry_after > now
}

/// 纯函数：记录一次动作失败：计数+1 并设置下次允许时间；返回更新后的 fail_count。
pub fn record_action_failure(st: &mut GoalState, err: &str, now: i64) -> u32 {
    st.action_fail_count = st.action_fail_count.saturating_add(1);
    st.action_retry_after = now + action_retry_backoff_secs(st.action_fail_count);
    st.last_action_error = err.chars().take(300).collect();
    st.action_fail_count
}

/// 纯函数：记录一次动作成功：清失败计数/退避/错误摘要。
pub fn record_action_success(st: &mut GoalState) {
    st.action_fail_count = 0;
    st.action_retry_after = 0;
    st.last_action_error.clear();
}

/// 内容摘要：轻量稳定 hash（FNV-1a 64），用于判断「是不是同一条投递」。
pub fn delivery_digest(text: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// 是否应该在现在投递（kind + digest）：同一 (kind, digest) 在窗口内只发一次。
pub fn delivery_allowed(st: &GoalState, kind: &str, digest: &str, now: i64) -> bool {
    !st.recent_deliveries.iter().any(|d| {
        d.kind == kind && d.digest == digest && now - d.ts >= 0 && now - d.ts < DELIVERY_DEDUP_SECS
    })
}

/// 记录一次投递（裁剪到 MAX_DELIVERIES）。
pub fn record_delivery(st: &mut GoalState, kind: &str, digest: &str, now: i64) {
    st.recent_deliveries.push(DeliveryRec {
        ts: now,
        kind: kind.into(),
        digest: digest.into(),
    });
    if st.recent_deliveries.len() > MAX_DELIVERIES {
        let cut = st.recent_deliveries.len() - MAX_DELIVERIES;
        st.recent_deliveries.drain(0..cut);
    }
}

/// nudge 的退避增量：基础阈值（--stall-secs）之上，按停滞轮数额外多等多久（停滞越久灌得越稀）。
/// 0 轮 = 不额外等（照常按 stall 阈值）；每 3 轮加一份，最多加 2 份（封顶 20 分钟）。
pub fn nudge_backoff_extra_secs(turns_since_progress: u32) -> i64 {
    let n = (turns_since_progress / 3).min(2) as i64;
    NUDGE_BACKOFF_BASE_SECS.saturating_mul(n)
}

/// watchdog 连续无进展 nudge 的默认上限（达到后自动 pause，可通过 GOAL_MAX_NUDGES 覆盖）。
pub const MAX_NUDGES_DEFAULT: u32 = 3;

/// 纯函数：解析 nudge 上限（<=0 表示不限制）。
pub fn parse_max_nudges(raw: Option<&str>) -> u32 {
    match raw.and_then(|v| v.trim().parse::<i64>().ok()) {
        Some(v) if v <= 0 => 0,
        Some(v) => v.min(u32::MAX as i64) as u32,
        None => MAX_NUDGES_DEFAULT,
    }
}

/// 当前 nudge 上限（环境变量 GOAL_MAX_NUDGES 可覆盖；<=0 关闭该保护）。
pub fn max_nudges() -> u32 {
    parse_max_nudges(std::env::var("GOAL_MAX_NUDGES").ok().as_deref())
}

/// 纯函数：连续无进展 nudge 次数是否达到上限（上限 0 = 不限制）。
pub fn nudge_limit_reached(count: u32, limit: u32) -> bool {
    limit > 0 && count >= limit
}

fn default_version() -> u32 {
    1
}

/// 纯逻辑：同目录多记录的优先级（越小越优先）：tmux 活跃且 @va_dir 一致 > 目录不一致的跳过 > 其余。
pub(crate) fn watchdog_rec_rank(
    alive: bool,
    pane_dir_ok: bool,
    not_hold: bool,
    created_at: i64,
) -> (bool, bool, i64) {
    (!(alive && pane_dir_ok), !not_hold, -created_at)
}

/// 纯逻辑：watchdog 是否处理某条 registry 记录（默认只看本投影目录）。
/// 除逐字节相等外还认「物理解析后同一目录」：macOS 上 `/var` 是指向 `/private/var`
/// 的 symlink，子进程 `current_dir()` 会给出 `/private/var/...` 而 registry 记录里
/// 存的多是用户输入的 `/var/...`，只比字符串会两边都判成他项目、各自空转。
pub(crate) fn watchdog_record_in_scope(rec_dir: &str, self_dir: &str, all_projects: bool) -> bool {
    all_projects || same_dir(rec_dir, self_dir)
}

fn same_dir(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    // 归一化（去尾斜杠/`..`）后再比，再退一步按 canonicalize 比（目录不存在时用原值）。
    let na = crate::util::normalize_abs(a).unwrap_or_else(|_| PathBuf::from(a));
    let nb = crate::util::normalize_abs(b).unwrap_or_else(|_| PathBuf::from(b));
    if na == nb {
        return true;
    }
    let ca = std::fs::canonicalize(&na).unwrap_or_else(|_| na.clone());
    let cb = std::fs::canonicalize(&nb).unwrap_or_else(|_| nb.clone());
    ca == cb
}

/// `--dir <路径>` 参数（pause/resume/status 等需要在指定项目目录上操作时用）。
fn take_dir_arg(rest: &[String]) -> Result<PathBuf, String> {
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        if a == "--dir" || a == "-d" {
            let v = it.next().ok_or("--dir 需要跟路径")?;
            return Ok(PathBuf::from(v));
        }
        if let Some(v) = a.strip_prefix("--dir=") {
            return Ok(PathBuf::from(v));
        }
    }
    project_dir()
}

pub fn project_dir() -> Result<PathBuf, String> {
    std::env::current_dir().map_err(|e| format!("取当前目录失败：{e}"))
}

/// Hook 的项目目录只认会话的 cwd 树：从 cwd 逐级向上找最近的 `.vibe-anchor/goal/` 存储（legacy state 或任一 `sessions/*/state.json`）。
/// 不再根据 Claude 的 transcript_path（~/.claude/projects/<slug>）去 `slug.replace('-','/')`
/// 猜一个目录并读取它的 state——那会把 '-' 猜错成别的项目目录，凭空读/写别的项目的 goal。
fn resolve_hook_dir(input: &HookInput) -> Result<PathBuf, String> {
    let env_dir = std::env::var("VIBE_ANCHOR_DIR").unwrap_or_default();
    resolve_hook_dir_with_env(input, &env_dir)
}

/// 纯函数：当前 hook 调用是否来自 goal 绑定的 tmux 会话。
/// 绑定为空（旧 state）或 env 未设置（手动/非 vibe-anchor 会话）时放行；否则必须同名。
pub(crate) fn hook_session_matches(bound_tmux: &str, env_tmux: &str) -> bool {
    bound_tmux.is_empty() || env_tmux.is_empty() || bound_tmux == env_tmux
}

fn resolve_hook_dir_with_env(input: &HookInput, env_dir: &str) -> Result<PathBuf, String> {
    let sid = hook_session_override(input);
    let _guard = apply_session_override(Some(sid));
    // 1) 启动脚本（launch::render_script）给会话窗口 export 的权威项目目录：
    //    这是 tmux 会话唯一的 @va_dir，比 cwd（可能 cd 到子目录）更可信。
    if !env_dir.trim().is_empty() {
        let p = PathBuf::from(env_dir.trim());
        if has_goal_storage(&p) {
            return Ok(p);
        }
    }
    let cwd = if !input.cwd.is_empty() {
        Some(PathBuf::from(&input.cwd))
    } else {
        None
    };
    if let Some(c) = cwd {
        // 2) 没有会话 env 时：从 cwd 在同项目边界（最近 .git）内向上找最近 state；
        //    不越过 .git 边界，避免命中嵌套工作区的父项目 state。
        return Ok(resolve_project_dir(&c));
    }
    project_dir()
}

/// Hook 归属的 Claude 会话 ID：input.session_id 优先，其次环境变量。
fn hook_session_override(input: &HookInput) -> String {
    if !input.session_id.trim().is_empty() {
        return input.session_id.trim().to_string();
    }
    if cfg!(test) {
        return String::new(); // 单测不继承宿主 CLAUDE_CODE_SESSION_ID，避免环境串扰
    }
    std::env::var("CLAUDE_CODE_SESSION_ID").unwrap_or_default()
}

/// rotate 后 `session_id` 被清空，新会话（同 tmux）需要认领 goal。
/// 边界：只认领「空 session_id + 绑定 tmux 匹配」的会话；空 sid / 多个候选（歧义）/
/// 目标会话已有 state 时一律返回 None，绝不猜。正常会话（session_id 非空）不会被抢走。
fn claim_cleared_session_for_hook(dir: &Path, sid: &str, env_tmux: &str) -> Option<String> {
    if sid.trim().is_empty() {
        return None;
    }
    let sroot = root_goal_dir(dir).join("sessions");
    let mut cands: Vec<(String, GoalState)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&sroot) {
        for e in rd.flatten() {
            let sp = e.path().join("state.json");
            let text = match std::fs::read_to_string(&sp) {
                Ok(t) => t,
                Err(_) => continue,
            };
            let st: GoalState = match serde_json::from_str(&text) {
                Ok(s) => s,
                Err(_) => continue,
            };
            if st.session_id.trim().is_empty()
                && hook_session_matches(&st.bound_tmux_session, env_tmux)
            {
                cands.push((e.file_name().to_string_lossy().to_string(), st));
            }
        }
    }
    if cands.len() != 1 {
        return None;
    }
    let (old_dir, mut st) = cands.pop().unwrap();
    let _lock = ProjectMetaLock::acquire(dir, "claim.lock").ok()?;
    // 锁内复查目标未被并发认领
    let direct = session_goal_dir(dir, sid);
    if direct.join("state.json").is_file() {
        return None;
    }
    st.session_id = sid.to_string();
    if st.bound_tmux_session.is_empty() && !env_tmux.is_empty() {
        st.bound_tmux_session = env_tmux.to_string();
    }
    push_history(&mut st, "session-rebound", &format!("{old_dir} -> {sid}"));
    let text = serde_json::to_string_pretty(&st).ok()?;
    std::fs::create_dir_all(&direct).ok()?;
    write_atomic(&direct.join("state.json"), &text).ok()?;
    // 迁移同会话文档产物（report/retro/handoff/review/audit/archive），移除旧会话目录
    let old_path = session_goal_dir(dir, &old_dir);
    if old_path != direct {
        if let Ok(rd) = std::fs::read_dir(&old_path) {
            for e in rd.flatten() {
                let ns = e.file_name().to_string_lossy().to_string();
                if ns == "state.json" || ns == "state.lock" {
                    continue;
                }
                let _ = std::fs::rename(e.path(), direct.join(&ns));
            }
        }
        let _ = std::fs::remove_dir_all(&old_path);
    }
    Some(old_dir)
}

/// 项目级 goal 存储根：`.vibe-anchor/goal`（旧版 state.json 也在这里，作为迁移源）。
pub fn root_goal_dir(dir: &Path) -> PathBuf {
    dir.join(".vibe-anchor").join("goal")
}

/// 会话目录的纯路径计算：`.vibe-anchor/goal/sessions/<规范化 session_id>/`（空 → `default`）。
pub fn session_goal_dir(dir: &Path, session_id: &str) -> PathBuf {
    root_goal_dir(dir)
        .join("sessions")
        .join(normalize_session_id(session_id))
}

/// 会话产物在项目根下的相对路径（提示文案用）：`.vibe-anchor/goal/sessions/<session_id>/<name>`。
/// 会话 ID 取 state 记录值 > 显式提示 > 当前进程会话 > `default`。
fn session_rel_path_for(st: &GoalState, sid_hint: &str, name: &str) -> String {
    let sid = if !st.session_id.trim().is_empty() {
        st.session_id.trim().to_string()
    } else if !sid_hint.trim().is_empty() {
        sid_hint.trim().to_string()
    } else {
        current_session_id()
    };
    format!(
        ".vibe-anchor/goal/sessions/{}/{}",
        normalize_session_id(&sid),
        name
    )
}

/// 会话 ID 规范化成安全的目录名：空 → `default`；只保留 `[A-Za-z0-9._-]`，其余换成 `_`。
pub fn normalize_session_id(session_id: &str) -> String {
    let t = session_id.trim();
    if t.is_empty() {
        return "default".into();
    }
    let mut s: String = t
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.len() > 128 {
        s.truncate(128);
    }
    if s.is_empty() || s == "." || s == ".." {
        return "default".into();
    }
    s
}

thread_local! {
    /// 线程级会话覆盖：CLI 的 `--session-id` 或 hook 的 input.session_id 在这里生效，
    /// 让所有 goal_dir/load_state/save_state/update_state/flock 自动落到该会话目录。
    static SESSION_OVERRIDE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// 当前命令所属的 Claude 会话 ID：显式覆盖 > 环境变量 `CLAUDE_CODE_SESSION_ID`。
/// 单测构建默认不读环境变量（避免受宿主的 CLAUDE_CODE_SESSION_ID 污染，测试要显式指定）。
pub fn current_session_id() -> String {
    if let Some(s) = SESSION_OVERRIDE.with(|c| c.borrow().clone()) {
        return s;
    }
    if cfg!(test) {
        return String::new();
    }
    std::env::var("CLAUDE_CODE_SESSION_ID").unwrap_or_default()
}

/// RAII 会话覆盖：drop 时恢复上一个值（支持嵌套）。
pub(crate) struct SessionOverrideGuard {
    prev: Option<String>,
}

pub(crate) fn apply_session_override(session_id: Option<String>) -> SessionOverrideGuard {
    let prev = SESSION_OVERRIDE.with(|c| c.replace(session_id));
    SessionOverrideGuard { prev }
}

thread_local! {
    /// 线程级 tmux 会话覆盖：单测在并行测试里显式指定 VIBE_ANCHOR_SESSION，不改进程环境变量。
    static TMUX_OVERRIDE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// 当前 hook 所属 tmux 会话名：线程级覆盖 > 环境变量 `VIBE_ANCHOR_SESSION`。
fn current_tmux_session() -> String {
    if let Some(s) = TMUX_OVERRIDE.with(|c| c.borrow().clone()) {
        return s;
    }
    std::env::var("VIBE_ANCHOR_SESSION").unwrap_or_default()
}

/// RAII tmux 覆盖：drop 时恢复上一个值。
pub(crate) struct TmuxOverrideGuard {
    prev: Option<String>,
}

pub(crate) fn apply_tmux_override(tmux: Option<String>) -> TmuxOverrideGuard {
    let prev = TMUX_OVERRIDE.with(|c| c.replace(tmux));
    TmuxOverrideGuard { prev }
}

impl Drop for SessionOverrideGuard {
    fn drop(&mut self) {
        SESSION_OVERRIDE.with(|c| *c.borrow_mut() = self.prev.take());
    }
}

/// 进程内跨线程串行化旧 state 迁移/会话认领的锁（独立于 state.lock）。
struct ProjectMetaLock {
    file: std::fs::File,
}

impl ProjectMetaLock {
    fn acquire(dir: &Path, name: &str) -> Result<Self, String> {
        let gd = root_goal_dir(dir);
        std::fs::create_dir_all(&gd).map_err(|e| format!("创建 goal 目录失败：{e}"))?;
        let p = gd.join(name);
        use std::os::unix::io::AsRawFd;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&p)
            .map_err(|e| format!("打开 {} 失败：{e}", p.display()))?;
        loop {
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
            if rc == 0 {
                break;
            }
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                return Err(format!("goal 元数据加锁失败：{err}"));
            }
        }
        Ok(ProjectMetaLock { file })
    }
}

impl Drop for ProjectMetaLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

/// 把旧版单份 `.vibe-anchor/goal/state.json` 迁到 `sessions/<sid>/`（按其 session_id 归属）。
/// 只有当前会话是它的主人（sid 相同；或旧 state 没记 session_id 时由当前会话认领）才迁移；
/// 其他会话读不到它、也不会动它。迁移失败/不可认领返回 None。
fn try_claim_legacy(db_dir: &Path, cur_sid: &str) -> Option<PathBuf> {
    let gd = root_goal_dir(db_dir);
    let legacy = gd.join("state.json");
    if !legacy.is_file() {
        return None;
    }
    let cur = cur_sid.trim();
    let peek = |p: &Path| -> Option<GoalState> {
        let text = std::fs::read_to_string(p).ok()?;
        serde_json::from_str(&text).ok()
    };
    let mut lst = peek(&legacy)?;
    let legacy_sid = lst.session_id.trim().to_string();
    if !legacy_sid.is_empty() && !cur.is_empty() && legacy_sid != cur {
        return None;
    }
    // 迁移目标：优先当前会话；当前无会话 ID 时用旧 state 记的 session_id（都没有则 default）。
    let owner_sid = if !cur.is_empty() {
        cur.to_string()
    } else {
        legacy_sid.clone()
    };
    let dest = session_goal_dir(db_dir, &owner_sid);
    let _lock = ProjectMetaLock::acquire(db_dir, "migrate.lock").ok()?;
    // 锁内复查（可能被并发进程先迁移了）
    if !legacy.is_file() {
        return if dest.join("state.json").is_file() {
            Some(dest)
        } else {
            None
        };
    }
    // 目标会话已有 state（并发/重复迁移后的残留 legacy）：不覆盖目标，只搬走不冲突的文档产物并清掉旧 state。
    if dest.join("state.json").is_file() {
        move_legacy_docs(&gd, &dest);
        let _ = std::fs::remove_file(&legacy);
        return Some(dest);
    }
    lst = peek(&legacy)?;
    if lst.session_id.trim().is_empty() && !cur.is_empty() {
        lst.session_id = cur.to_string();
    }
    std::fs::create_dir_all(&dest).ok()?;
    let text = serde_json::to_string_pretty(&lst).ok()?;
    write_atomic(&dest.join("state.json"), &text).ok()?;
    move_legacy_docs(&gd, &dest);
    let _ = std::fs::remove_file(&legacy);
    Some(dest)
}

/// 把旧版根目录下的文档产物（report/retro/handoff/review/audit/archive）搬进会话目录；
/// 目标已有同名文件时不覆盖（保留会话目录里更新的版本），只搬不冲突的。
fn move_legacy_docs(gd: &Path, dest: &Path) {
    if let Ok(rd) = std::fs::read_dir(gd) {
        for e in rd.flatten() {
            let ns = e.file_name().to_string_lossy().to_string();
            if ns == "sessions"
                || ns == "state.json"
                || ns == "state.lock"
                || ns == "migrate.lock"
                || ns == "claim.lock"
                || ns.starts_with('.')
                || ns.ends_with(".lock")
            {
                continue;
            }
            let to = dest.join(&ns);
            if to.exists() {
                continue;
            }
            let _ = std::fs::rename(e.path(), to);
        }
    }
}

/// 按会话解析 goal 目录（含旧 state 迁移；无会话 ID 且项目只有一个会话时兼容落到该会话）。
pub fn goal_dir_for(dir: &Path, session_id: &str) -> PathBuf {
    resolve_session_goal_dir(dir, session_id)
}

fn resolve_session_goal_dir(dir: &Path, session_id: &str) -> PathBuf {
    let cur = session_id.trim();
    let direct = session_goal_dir(dir, cur);
    let root = root_goal_dir(dir);
    if direct.join("state.json").is_file() {
        // 目标会话已存在时也检查是否有归属本会话的 legacy 残留（并发迁移后留在根目录的 state.json）：
        // 只在归属匹配时清理，绝不动其他会话的 legacy；不影响返回的 direct 目录。
        if root.join("state.json").is_file() {
            let _ = try_claim_legacy(dir, cur);
        }
        return direct;
    }
    if root.join("state.json").is_file() {
        if let Some(d) = try_claim_legacy(dir, cur) {
            return d;
        }
    }
    // 非 Claude 上下文（无会话 ID，如手动 shell）：default 不存在时，若项目只有一个会话则落到它，
    // 避免手动 `vibe-goal status` 看不到唯一那个会话的 goal；有显式会话 ID 时绝不回退。
    if cur.is_empty() {
        let sroot = root.join("sessions");
        if let Ok(rd) = std::fs::read_dir(&sroot) {
            let dirs: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join("state.json").is_file())
                .collect();
            if dirs.len() == 1 {
                return dirs[0].clone();
            }
        }
    }
    direct
}

/// 当前会话的 goal 目录（`.vibe-anchor/goal/sessions/<sid>/`）。
pub fn goal_dir(dir: &Path) -> PathBuf {
    resolve_session_goal_dir(dir, &current_session_id())
}

pub fn state_path(dir: &Path) -> PathBuf {
    goal_dir(dir).join("state.json")
}

pub fn state_path_for(dir: &Path, session_id: &str) -> PathBuf {
    resolve_session_goal_dir(dir, session_id).join("state.json")
}

pub fn load_state(dir: &Path) -> Option<GoalState> {
    load_state_for(dir, &current_session_id())
}

pub fn load_state_for(dir: &Path, session_id: &str) -> Option<GoalState> {
    let p = state_path_for(dir, session_id);
    let text = std::fs::read_to_string(&p).ok()?;
    serde_json::from_str(&text).ok()
}

/// 项目目录下是否存在任意会话（或旧版单份）的 goal state——用于识别项目根，
/// 不用于读取具体会话内容。
pub fn has_goal_storage(dir: &Path) -> bool {
    let root = root_goal_dir(dir);
    if root.join("state.json").is_file() {
        return true;
    }
    if let Ok(rd) = std::fs::read_dir(root.join("sessions")) {
        for e in rd.flatten() {
            if e.path().join("state.json").is_file() {
                return true;
            }
        }
    }
    false
}

/// 枚举项目目录下所有会话的 goal state：`(session_id, GoalState)`（按会话目录名排序）。
/// 旧版单份 state 也列入（session_id 取 state 内记录值，空则 default）。
pub fn list_session_states(dir: &Path) -> Vec<(String, GoalState)> {
    let mut out: Vec<(String, GoalState)> = Vec::new();
    let root = root_goal_dir(dir);
    let read_one = |p: &Path| -> Option<GoalState> {
        let text = std::fs::read_to_string(p).ok()?;
        serde_json::from_str(&text).ok()
    };
    if let Ok(rd) = std::fs::read_dir(root.join("sessions")) {
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for d in dirs {
            if let Some(st) = read_one(&d.join("state.json")) {
                let sid = d
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                out.push((sid, st));
            }
        }
    }
    // 旧版单份（尚未迁移）：也纳入列表，避免 insights/watchdog 漏掉
    if let Some(st) = read_one(&root.join("state.json")) {
        let sid = if st.session_id.trim().is_empty() {
            "default".to_string()
        } else {
            st.session_id.trim().to_string()
        };
        if !out.iter().any(|(s, _)| *s == sid) {
            out.push((sid, st));
        }
    }
    out
}

/// 进程内可重入的 goal state 锁：flock 只对跨进程生效，同进程嵌套加锁会自锁，
/// 所以这里按锁文件记录重入深度；最外层才真正 flock，最外层释放才 unlock。
fn goal_locks()
-> &'static std::sync::Mutex<std::collections::HashMap<(PathBuf, std::thread::ThreadId), usize>> {
    static LOCKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<(PathBuf, std::thread::ThreadId), usize>>,
    > = std::sync::OnceLock::new();
    LOCKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

struct GoalLockGuard {
    key: (PathBuf, std::thread::ThreadId),
    outer: bool,
    file: Option<std::fs::File>,
    path: PathBuf,
}

fn flock_goal_for(dir: &Path, session_id: &str) -> Result<GoalLockGuard, String> {
    let gd = resolve_session_goal_dir(dir, session_id);
    std::fs::create_dir_all(&gd).map_err(|e| format!("创建 goal 目录失败：{e}"))?;
    let lp = gd.join("state.lock");
    let canon = std::fs::canonicalize(&gd).unwrap_or(gd.clone());
    let canon = canon.join("state.lock");
    let key = (canon.clone(), std::thread::current().id());
    {
        let mut m = goal_locks().lock().unwrap();
        if let Some(c) = m.get_mut(&key) {
            *c += 1;
            return Ok(GoalLockGuard {
                key,
                outer: false,
                file: None,
                path: canon,
            });
        }
    }
    use std::os::unix::io::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lp)
        .map_err(|e| format!("打开 goal 锁失败 {}：{e}", lp.display()))?;
    loop {
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if rc == 0 {
            break;
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(format!("goal 加锁失败：{err}"));
        }
    }
    goal_locks().lock().unwrap().insert(key.clone(), 1);
    Ok(GoalLockGuard {
        key,
        outer: true,
        file: Some(file),
        path: canon,
    })
}

fn flock_goal(dir: &Path) -> Result<GoalLockGuard, String> {
    flock_goal_for(dir, &current_session_id())
}

impl Drop for GoalLockGuard {
    fn drop(&mut self) {
        let mut m = goal_locks().lock().unwrap();
        if !self.outer {
            if let Some(c) = m.get_mut(&self.key) {
                *c -= 1;
            }
            return;
        }
        if let Some(entry) = m.get_mut(&self.key) {
            *entry -= 1;
            if *entry > 0 {
                return;
            }
            m.remove(&self.key);
        }
        if let Some(f) = &self.file {
            use std::os::unix::io::AsRawFd;
            unsafe {
                libc::flock(f.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }
}

fn save_state_unlocked_for(dir: &Path, session_id: &str, st: &GoalState) -> Result<(), String> {
    let gd = resolve_session_goal_dir(dir, session_id);
    std::fs::create_dir_all(&gd).map_err(|e| format!("创建 goal 目录失败：{e}"))?;
    let gi = dir.join(".vibe-anchor").join(".gitignore");
    if !gi.exists() {
        let _ = std::fs::write(&gi, "# vibe-anchor 运行状态，不入库\n*\n");
    }
    let text =
        serde_json::to_string_pretty(st).map_err(|e| format!("序列化 goal state 失败：{e}"))?;
    write_atomic(&gd.join("state.json"), &text)
}

fn save_state_unlocked(dir: &Path, st: &GoalState) -> Result<(), String> {
    save_state_unlocked_for(dir, &current_session_id(), st)
}

/// 原子写文件：同目录唯一临时文件 + rename，避免并发读到半截/互踩固定 tmp 名。
pub(crate) fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tid =
        format!("{:?}", std::thread::current().id()).replace(|c: char| !c.is_alphanumeric(), "");
    let tmp = path.with_extension(format!("tmp.{}.{}.{seq}", std::process::id(), tid));
    std::fs::write(&tmp, content).map_err(|e| format!("写 {} 失败：{e}", path.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("更新 {} 失败：{e}", path.display()))?;
    Ok(())
}

/// 锁内读-改-写 goal state：读最新磁盘内容 → 应用闭包 → 原子写回。
/// 所有修改 state 的入口都应走这里，杜绝「锁外旧快照整份覆盖并发写入」。
pub fn update_state<R>(dir: &Path, f: impl FnOnce(&mut GoalState) -> R) -> Result<R, String> {
    update_state_for(dir, &current_session_id(), f)
}

pub fn update_state_for<R>(
    dir: &Path,
    session_id: &str,
    f: impl FnOnce(&mut GoalState) -> R,
) -> Result<R, String> {
    let _ctx = crate::goallog::set_ctx_dir(dir);
    let _lock = flock_goal_for(dir, session_id)?;
    let mut st = load_state_for(dir, session_id).ok_or("当前目录没有 goal")?;
    let out = f(&mut st);
    save_state_unlocked_for(dir, session_id, &st)?;
    Ok(out)
}

pub fn save_state(dir: &Path, st: &GoalState) -> Result<(), String> {
    save_state_for(dir, &current_session_id(), st)
}

pub fn save_state_for(dir: &Path, session_id: &str, st: &GoalState) -> Result<(), String> {
    let _ctx = crate::goallog::set_ctx_dir(dir);
    let _lock = flock_goal_for(dir, session_id)?;
    save_state_unlocked_for(dir, session_id, st)
}

/// 整个命令期间持有项目 goal 锁（跨进程互斥 + 进程内可重入），
/// 从而保证命令里「load → 多步改 → save」期间别的进程无法插队覆盖。
pub fn with_project_lock<T>(
    dir: &Path,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    with_project_lock_for(dir, &current_session_id(), f)
}

pub fn with_project_lock_for<T>(
    dir: &Path,
    session_id: &str,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let _ctx = crate::goallog::set_ctx_dir(dir);
    let _lock = flock_goal_for(dir, session_id)?;
    f()
}

/// 有实质进展：清零连续 block 计数并刷新进展时间（防死循环判断用）。
fn mark_progress(st: &mut GoalState) {
    st.consecutive_blocks = 0;
    st.turns_since_progress = 0;
    st.nudge_no_progress_count = 0;
    st.last_progress_at = now_secs();
    st.handoff_pending = false;
}

fn push_history(st: &mut GoalState, event: &str, note: &str) {
    let ts = now_secs();
    st.history.push(HistoryEntry {
        ts,
        event: event.into(),
        note: note.into(),
    });
    if st.history.len() > 300 {
        let cut = st.history.len() - 300;
        st.history.drain(0..cut);
    }
    // 完整过程记录另写 goal.log（不受 state.history 300 条上限约束，按配置轮转）
    crate::goallog::log(
        "history",
        note,
        serde_json::json!({
            "history_event": event,
            "note": note,
            "ts": ts,
            "dir": crate::goallog::ctx_dir(),
            "goal_id": st.goal_id,
            "session_id": if st.session_id.is_empty() { current_session_id() } else { st.session_id.clone() },
            "cursor": st.cursor,
        }),
    );
}

fn next_task_id(st: &GoalState) -> String {
    let mut n = st.tasks.len() + 1;
    loop {
        let id = format!("T{n}");
        if !st.tasks.iter().any(|t| t.id == id) {
            return id;
        }
        n += 1;
    }
}

fn active_task_index(st: &GoalState) -> Option<usize> {
    if !st.cursor.is_empty() {
        if let Some(i) = st.tasks.iter().position(|t| t.id == st.cursor) {
            return Some(i);
        }
    }
    st.tasks.iter().position(|t| t.status == "active")
}

fn advance_cursor(st: &mut GoalState) -> bool {
    if let Some(i) = active_task_index(st) {
        if st.tasks[i].status == "active" {
            st.tasks[i].status = "pending".into();
        }
    }
    if let Some(i) = st.tasks.iter().position(|t| t.status == "pending") {
        st.tasks[i].status = "active".into();
        st.cursor = st.tasks[i].id.clone();
        return true;
    }
    st.cursor.clear();
    false
}

// ---------------------------------------------------------------------------
// 预算解析
// ---------------------------------------------------------------------------

/// 解析数量（turns 用：裸数字；tokens 用 k/m）。
pub fn parse_amount(s: &str) -> Result<u64, String> {
    let s = s.trim();
    if let Ok(n) = s.parse::<u64>() {
        return Ok(n);
    }
    let last = s.chars().last().unwrap_or(' ');
    let (num, mult) = match last {
        'm' | 'M' => (&s[..s.len() - 1], 1u64),
        'h' | 'H' => (&s[..s.len() - 1], 60u64),
        'k' | 'K' => (&s[..s.len() - 1], 1000u64),
        's' | 'S' => (&s[..s.len() - 1], 1u64),
        _ => return Err(format!("无法解析数量：{s}")),
    };
    let n: u64 = num
        .trim()
        .parse()
        .map_err(|_| format!("无法解析数量：{s}"))?;
    Ok(n * mult)
}

/// 解析 token 数：支持 5000000 / 500k / 5m / 5M（m=百万）。
pub fn parse_tokens(s: &str) -> Result<u64, String> {
    let s = s.trim();
    if let Ok(n) = s.parse::<u64>() {
        return Ok(n);
    }
    let last = s.chars().last().unwrap_or(' ');
    let (num, mult) = match last {
        'k' | 'K' => (&s[..s.len() - 1], 1_000u64),
        'm' | 'M' => (&s[..s.len() - 1], 1_000_000u64),
        _ => {
            return Err(format!(
                "无法解析 token 数：{s}（可写 5000000 / 500k / 5m）"
            ));
        }
    };
    let n: u64 = num
        .trim()
        .parse()
        .map_err(|_| format!("无法解析 token 数：{s}"))?;
    Ok(n * mult)
}

/// 解析时间（分钟）：裸数字=分钟；5m=5 分钟；2h=120 分钟；90s→2 分钟。
pub fn parse_minutes(s: &str) -> Result<u64, String> {
    let s = s.trim();
    if let Ok(n) = s.parse::<u64>() {
        return Ok(n);
    }
    let last = s.chars().last().unwrap_or(' ');
    match last {
        'm' | 'M' => s[..s.len() - 1]
            .trim()
            .parse()
            .map_err(|_| format!("无法解析时间：{s}")),
        'h' | 'H' => {
            let n: u64 = s[..s.len() - 1]
                .trim()
                .parse()
                .map_err(|_| format!("无法解析时间：{s}"))?;
            Ok(n * 60)
        }
        's' | 'S' => {
            let n: u64 = s[..s.len() - 1]
                .trim()
                .parse()
                .map_err(|_| format!("无法解析时间：{s}"))?;
            Ok((n + 59) / 60)
        }
        _ => Err(format!("无法解析时间：{s}（可写 240 / 240m / 4h）")),
    }
}

/// 从目标文本里识别出的预算（各轴 None = 没识别到）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InferredBudget {
    pub turns: Option<u64>,
    pub tokens: Option<u64>,
    pub minutes: Option<u64>,
}

impl InferredBudget {
    pub fn any(&self) -> bool {
        self.turns.is_some() || self.tokens.is_some() || self.minutes.is_some()
    }

    /// 人类可读的一句话摘要（供 plan/status 打印），如 `turns≤100 tokens≤5m minutes≤4h`。
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(v) = self.turns {
            parts.push(format!("turns≤{v}"));
        }
        if let Some(v) = self.tokens {
            parts.push(format!(
                "tokens≤{}",
                if v % 1_000_000 == 0 {
                    format!("{}m", v / 1_000_000)
                } else if v % 1_000 == 0 {
                    format!("{}k", v / 1_000)
                } else {
                    v.to_string()
                }
            ));
        }
        if let Some(v) = self.minutes {
            parts.push(format!(
                "minutes≤{}",
                if v % 60 == 0 {
                    format!("{}h", v / 60)
                } else {
                    v.to_string()
                }
            ));
        }
        parts.join(" ")
    }
}

/// 从目标文本里识别用户自带的三轴预算（轮次 / token / 时长），供 `plan` 自动写入 budget。
///
/// 显式 CLI 参数写法（`--turns 20` / `--tokens 2m` / `--minutes 1h`）优先并按原解析规则换算；
/// 之后按自然语言匹配数字 + 关键词，任一轴重复出现时取最小的那个（用户给的是上限）。
/// 刻意不匹配的形态：日期（`2026-12-29`）、百分比（`100%`）、版本号——那些紧跟的关键词不是预算词。
pub fn infer_budget_text(text: &str) -> InferredBudget {
    let mut out = InferredBudget::default();
    let t = text.to_lowercase();
    // 1) 文本里直接出现的 CLI 参数（参数值允许带引号/中文标点）
    fn trim_val(s: &str) -> &str {
        s.trim_matches(['"', '\'', ',', '，', '。', '、'])
    }
    let toks: Vec<&str> = t.split_whitespace().collect();
    let mut i = 0;
    while i < toks.len() {
        match toks[i] {
            "--turns" | "--max-iter" => {
                if let Some(v) = toks.get(i + 1).and_then(|s| parse_amount(trim_val(s)).ok()) {
                    out.turns = Some(v);
                }
                i += 1;
            }
            "--tokens" | "--token-budget" => {
                if let Some(v) = toks.get(i + 1).and_then(|s| parse_tokens(trim_val(s)).ok()) {
                    out.tokens = Some(v);
                }
                i += 1;
            }
            "--minutes" | "--time-budget" => {
                if let Some(v) = toks
                    .get(i + 1)
                    .and_then(|s| parse_minutes(trim_val(s)).ok())
                {
                    out.minutes = Some(v);
                }
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    // 2) 自然语言：数字（允许 1.5 这种小数）+ 紧跟的关键词
    let chars: Vec<char> = t.chars().collect();
    let mut idx = 0;
    while idx < chars.len() {
        if !chars[idx].is_ascii_digit() {
            idx += 1;
            continue;
        }
        // 收集数字（含小数点和千分位逗号）
        let start = idx;
        let mut float = String::new();
        while idx < chars.len()
            && (chars[idx].is_ascii_digit() || chars[idx] == '.' || chars[idx] == ',')
        {
            if chars[idx] != ',' {
                float.push(chars[idx]);
            }
            idx += 1;
        }
        let num: Option<f64> = float.parse().ok();
        // 跳过空格，看紧跟的单位/关键词
        let mut j = idx;
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        let rest: String = chars[j..].iter().take(12).collect();
        let take_min = |slot: &mut Option<u64>, v: u64| {
            if v > 0 {
                *slot = Some(slot.map_or(v, |old| old.min(v)));
            }
        };
        let n = match num {
            Some(n) if n > 0.0 => n,
            _ => {
                idx = start + 1;
                continue;
            }
        };
        // 轮次：轮 / 轮次 / iterations / iteration(s) / turns / rounds
        if rest.starts_with('轮')
            || rest.starts_with("回")
            || rest.starts_with("iterations")
            || rest.starts_with("iteration")
            || rest.starts_with("turns")
            || rest.starts_with("turn")
            || rest.starts_with("rounds")
            || rest.starts_with("round")
        {
            take_min(&mut out.turns, n as u64);
            idx = j;
            continue;
        }
        // token：万 / 千 / m / k / tokens / token
        if rest.starts_with('万') {
            take_min(&mut out.tokens, (n * 10_000.0) as u64);
            idx = j + 1;
            continue;
        }
        if rest.starts_with('千') {
            take_min(&mut out.tokens, (n * 1_000.0) as u64);
            idx = j + 1;
            continue;
        }
        if rest.starts_with("tokens") || rest.starts_with("token") {
            // 数字与 token 词之间的距离可能夹着单位
            take_min(&mut out.tokens, n as u64);
            idx = j;
            continue;
        }
        // 时长：小时 / 分钟 / 天 / h / m(仅分钟语境) / hours / minutes / days
        let unit_hour =
            rest.starts_with('小') || rest.starts_with("hour") || rest.starts_with("hr");
        let unit_min =
            rest.starts_with('分') || rest.starts_with("minute") || rest.starts_with("mins");
        let unit_day = rest.starts_with('天') || rest.starts_with("day");
        let unit_h_ascii =
            rest.starts_with('h') && !rest.starts_with("hour") && !rest.starts_with("hr");
        if unit_hour || unit_h_ascii {
            take_min(&mut out.minutes, (n * 60.0) as u64);
            idx = j;
            continue;
        }
        if unit_min {
            take_min(&mut out.minutes, n as u64);
            idx = j;
            continue;
        }
        if unit_day {
            take_min(&mut out.minutes, (n * 1440.0) as u64);
            idx = j;
            continue;
        }
        // 数字后紧跟 m/K/M（token 缩写）——只在前后文出现 token 词时才当作 token
        if rest.starts_with('k') || rest.starts_with('m') {
            let before: String = chars[start.saturating_sub(8)..start].iter().collect();
            let after: String = chars[j..].iter().skip(1).take(8).collect();
            let tokenish = before.contains("token") || after.contains("token");
            if tokenish {
                let mult = if rest.starts_with('k') {
                    1_000.0
                } else {
                    1_000_000.0
                };
                take_min(&mut out.tokens, (n * mult) as u64);
                idx = j + 1;
                continue;
            }
        }
        idx = start + 1;
    }
    out
}

/// 规范的预算耗尽判定：返回 (轴名, 可读说明)。轴顺序 turns → tokens → minutes。
pub fn budget_exhausted_detail(st: &GoalState, now: i64) -> Option<(&'static str, String)> {
    let axis = budget_exhausted(st, now)?;
    let detail = format!(
        "budget exhausted: {axis} (turns {}/{}, tokens {}/{}, minutes {}/{})",
        st.budget.turns_used,
        st.budget.turns_max,
        st.budget.tokens_used,
        st.budget.tokens_max,
        elapsed_secs(st, now) / 60,
        st.budget.minutes_max
    );
    Some((axis, detail))
}

pub fn elapsed_secs(st: &GoalState, now: i64) -> i64 {
    let start = st.budget.started_at;
    if start <= 0 {
        return 0;
    }
    let paused = st.budget.paused_total_secs
        + if st.budget.paused_at > 0 {
            now - st.budget.paused_at
        } else {
            0
        };
    (now - start - paused).max(0)
}

pub fn remaining_minutes(st: &GoalState, now: i64) -> i64 {
    let max = st.budget.minutes_max as i64;
    if max <= 0 {
        return -1; // 不限
    }
    max - elapsed_secs(st, now) / 60
}

pub fn budget_exhausted(st: &GoalState, now: i64) -> Option<&'static str> {
    let b = &st.budget;
    if b.turns_max > 0 && b.turns_used >= b.turns_max {
        return Some("turns");
    }
    if b.tokens_max > 0 && b.tokens_used >= b.tokens_max {
        return Some("tokens");
    }
    if b.minutes_max > 0 && elapsed_secs(st, now) >= (b.minutes_max as i64) * 60 {
        return Some("minutes");
    }
    None
}

/// 预算各轴的已用百分比（0-100+）；上限为 0（不限）返回 None。
pub fn budget_pct(st: &GoalState, now: i64) -> (Option<u64>, Option<u64>, Option<u64>) {
    let b = &st.budget;
    let p = |used: u64, max: u64| -> Option<u64> {
        if max == 0 {
            None
        } else {
            Some(used.saturating_mul(100) / max)
        }
    };
    (
        p(b.turns_used, b.turns_max),
        p(b.tokens_used, b.tokens_max),
        p(
            elapsed_secs(st, now).max(0) as u64,
            b.minutes_max.saturating_mul(60),
        ),
    )
}

/// 预算是否进入「将尽」区间（任一有限轴 ≥ 阈值，默认 80%）。
pub const BUDGET_WARN_PCT: u64 = 80;
pub fn budget_nearing_limit(st: &GoalState, now: i64) -> Option<&'static str> {
    let (t, k, m) = budget_pct(st, now);
    if t.map(|x| x >= BUDGET_WARN_PCT).unwrap_or(false) {
        return Some("turns");
    }
    if k.map(|x| x >= BUDGET_WARN_PCT).unwrap_or(false) {
        return Some("tokens");
    }
    if m.map(|x| x >= BUDGET_WARN_PCT).unwrap_or(false) {
        return Some("minutes");
    }
    None
}

/// 续跑时「该不该停/该收尾还是继续」的判定结果。渲染成提示里一行，避免每轮都塞完整的
/// 方法论：无预算上限且进展正常时是 None（不花 token），其它情况只给一条可执行指令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopAdvice {
    /// 证据已齐 → 立刻 finish/achieve，不要为用完预算扩大范围
    FinishNow,
    /// 预算已用 ≥BUDGET_WARN_PCT%，任务还没收尾 → 优先收尾，确实要更多才 extend
    WrapUp(&'static str),
    /// 有预算上限且连续多轮无进展 → 换方案或 block（空转最贵）
    StallWithBudget(u32),
}

/// 「什么时候停」的三信号判定：任务完成度 > 预算利用率 > 停滞轮数。
/// 任务完成度优先——已经能交付就别为了用完预算继续加活（那才是浪费）。
pub fn stop_advice(st: &GoalState, _now: i64) -> Option<StopAdvice> {
    if st.lifecycle != L_PURSUING {
        return None;
    }
    let t = active_task_index(st).map(|i| &st.tasks[i]);
    if let Some(t) = t {
        let has_task_budget =
            st.budget.turns_max > 0 || st.budget.tokens_max > 0 || st.budget.minutes_max > 0;
        let all_evidenced = (1..=t.criteria.len()).all(|n| covered_criteria(t).contains(&n));
        if has_task_budget && all_evidenced && phases_done(t) {
            return Some(StopAdvice::FinishNow);
        }
    }
    if let Some(axis) = budget_nearing_limit(st, _now) {
        return Some(StopAdvice::WrapUp(axis));
    }
    let has_budget =
        st.budget.turns_max > 0 || st.budget.tokens_max > 0 || st.budget.minutes_max > 0;
    if has_budget && st.turns_since_progress >= STALL_WARN_TURNS {
        return Some(StopAdvice::StallWithBudget(st.turns_since_progress));
    }
    None
}

/// 预算利用率（纯函数）：各轴 used/max、(used 百分比)、是否按时达成。
/// 返回 (是否限制了预算, 各轴文本行, 一句话结论)。早停 = 成功达成时 turns 没用完。
pub fn budget_efficiency_lines(st: &GoalState, now: i64) -> (bool, Vec<String>, String) {
    let b = &st.budget;
    let (pt, pk, pm) = budget_pct(st, now);
    let unlimited = b.turns_max == 0 && b.tokens_max == 0 && b.minutes_max == 0;
    let axis = |label: &str, used: u64, max: u64, pct: Option<u64>| -> String {
        if max == 0 {
            format!("- {}：{used}/∞（不限）", axis_cn(label))
        } else {
            format!(
                "- {}：{used}/{max}（{}%）",
                axis_cn(label),
                pct.map(|p| p.to_string()).unwrap_or_else(|| "0".into())
            )
        }
    };
    let mut lines = vec![
        axis("turns", b.turns_used, b.turns_max, pt),
        axis("tokens", b.tokens_used, b.tokens_max, pk),
        axis(
            "minutes",
            (elapsed_secs(st, now) / 60).max(0) as u64,
            b.minutes_max,
            pm,
        ),
    ];
    if let Some(axis_name) = budget_nearing_limit(st, now) {
        lines.push(format!(
            "- 最紧的是{}（已用 ≥{BUDGET_WARN_PCT}%）",
            axis_cn(axis_name)
        ));
    }
    let exceeded = budget_exhausted_detail(st, now);
    let finished = st.lifecycle == L_ACHIEVED;
    let verdict = if finished && b.turns_max > 0 && b.turns_used < b.turns_max {
        let saved = b.turns_max - b.turns_used;
        let pct = (saved * 100).div_ceil(b.turns_max);
        lines.push(format!("- 早停 {saved} 轮（节省 {pct}%）"));
        format!(
            "按时达成：在 {}/{b_turns_max} 轮完成，早停 {saved} 轮，没有为用完预算扩大范围。",
            b.turns_used,
            b_turns_max = b.turns_max
        )
    } else if finished && !unlimited {
        "按时达成：预算用尽前完成了全部任务。".to_string()
    } else if finished {
        "不限预算下完成：建议下次在提示词里给出轮次/token/时长，便于衡量是否空转。".to_string()
    } else if let Some((axis_name, detail)) = exceeded {
        budget_exhausted_cn(axis_name, &detail)
    } else if unlimited {
        "不限预算：没有上限就无法判断是否空转，可考虑在提示词里加上预算。".to_string()
    } else {
        format!(
            "未完成，预算仍有余量（轮次已用 {}%）：继续推进或收窄范围。",
            pt.map(|p| p.to_string()).unwrap_or_else(|| "0".into())
        )
    };
    (!unlimited, lines, verdict)
}

/// 把 StopAdvice 渲染成续跑提示里一行（compact 与完整版共用，措辞保持简短）。
pub fn stop_advice_line(st: &GoalState, now: i64) -> Option<String> {
    match stop_advice(st, now)? {
        StopAdvice::FinishNow => Some(
            "【预算平衡】当前任务证据已齐：立刻 `vibe-goal finish`，不要为了用完预算扩大范围（做完即停=最省 token，也是用户要的效果）。\n"
                .to_string(),
        ),
        StopAdvice::WrapUp(axis) => Some(format!(
            "【预算平衡】{} 已用 ≥{BUDGET_WARN_PCT}%：优先收尾当前任务（落证据→finish），别开新的大改动；确实还需要更多预算就 `vibe-goal extend --turns/--tokens/--minutes` 并在说明里写清理由。\n",
            axis_cn(axis)
        )),
        StopAdvice::StallWithBudget(n) => Some(format!(
            "【预算平衡】已连续 {n} 轮无进展且有预算上限：换方案或 `vibe-goal block \"原因\"`，不要用剩余预算重复同样的尝试。\n"
        )),
    }
}

// ---------------------------------------------------------------------------
// 渲染
// ---------------------------------------------------------------------------

/// 生成交付报告（Markdown）：目标、任务、每条验收标准与证据、validate、耗时、history 摘要。
/// 质量统计（report 的「结论与现状」与「质量摘要（真实产出）」共用，避免两处口径不一致）。
struct QualityStats {
    ev_total: usize,
    ev_ok: usize,
    auto_ev: usize,
    dup: usize,
    cov: usize,
    crit: usize,
}

fn quality_stats(st: &GoalState) -> QualityStats {
    let ev_total: usize = st.tasks.iter().map(|t| t.evidence.len()).sum();
    let ev_ok: usize = st
        .tasks
        .iter()
        .flat_map(|t| t.evidence.iter())
        .filter(|e| evidence_quality(&e.note).is_ok())
        .count();
    let auto_ev = st
        .tasks
        .iter()
        .flat_map(|t| t.evidence.iter())
        .filter(|e| e.auto)
        .count();
    let mut fps = std::collections::HashSet::new();
    let dup = st
        .tasks
        .iter()
        .flat_map(|t| t.evidence.iter())
        .filter(|e| {
            let fp = evidence_fingerprint(&e.note);
            !fp.is_empty() && !fps.insert(fp)
        })
        .count();
    let cov = st
        .tasks
        .iter()
        .map(|t| covered_criteria(t).len())
        .sum::<usize>();
    let crit: usize = st.tasks.iter().map(|t| t.criteria.len()).sum();
    QualityStats {
        ev_total,
        ev_ok,
        auto_ev,
        dup,
        cov,
        crit,
    }
}

/// 表格/行内标题截断：只有超过 `max_chars` 才截断并加省略号，避免出现半截词。
fn truncate_title(title: &str, max_chars: usize) -> String {
    if title.chars().count() <= max_chars {
        title.to_string()
    } else {
        format!("{}…", title.chars().take(max_chars).collect::<String>())
    }
}

/// 渲染一个证据列表项：首行带前缀（如 `- 证据：`），其余行为缩进续行；空 note 输出占位。
fn push_evidence_item(
    out: &mut String,
    prefix: &str,
    note: &str,
    max_chars: usize,
    cont_indent: &str,
    empty: &str,
) {
    let lines = format_evidence_lines(note, max_chars, "");
    if lines.is_empty() {
        out.push_str(&format!("{prefix}{empty}\n"));
        return;
    }
    out.push_str(&format!("{prefix}{}\n", lines[0]));
    for l in &lines[1..] {
        out.push_str(&format!("{cont_indent}{l}\n"));
    }
}

/// 验收自检未通过项：每任务一条「T1: ["✗ validate：..."]」，用于报告结论前置段。
fn selfcheck_failures(st: &GoalState) -> Vec<(String, Vec<String>)> {
    st.tasks
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let fails: Vec<String> = static_verify_checks(st, i)
                .into_iter()
                .filter(|it| !it.pass)
                .map(|it| {
                    if it.detail.is_empty() {
                        format!("✗ {}", it.name)
                    } else {
                        format!("✗ {}：{}", it.name, truncate_title(&it.detail, 60))
                    }
                })
                .collect();
            if fails.is_empty() {
                None
            } else {
                Some((t.id.clone(), fails))
            }
        })
        .collect()
}

/// 自动验收且证据偏少的任务（复核提示 / 报告建议共用）。
fn weak_evidence_tasks(st: &GoalState) -> Vec<String> {
    st.tasks
        .iter()
        .filter(|t| {
            t.status == "achieved"
                && !t.criteria.is_empty()
                && t.evidence.iter().filter(|e| e.criterion >= 1).count() <= t.criteria.len()
        })
        .map(|t| t.id.clone())
        .collect()
}

/// 生命周期状态的中文说明：报告/复盘里给读者看的是人话，英文枚举值只作为括号里的原值。
fn lifecycle_cn(s: &str) -> &'static str {
    match s {
        L_DRAFT => "草稿",
        L_APPROVED => "已批准",
        L_PURSUING => "推进中",
        L_PAUSED => "已暂停",
        L_ACHIEVED => "已达成",
        L_UNMET => "未达成",
        L_BUDGET => "预算耗尽",
        _ => "未知状态",
    }
}

/// 任务状态的中文说明。
fn task_status_cn(s: &str) -> &'static str {
    match s {
        "pending" => "待开始",
        "active" => "进行中",
        "achieved" => "已完成",
        "blocked" => "已阻塞",
        _ => "未知",
    }
}

/// 去掉标题自带的 `<任务id> ` / `<任务id>：` 前缀后的纯标题，避免渲染出 `T1 T1 …` 的重复。
/// 只有剩余部分以空白或常见分隔符开头时才认为带前缀（`T10…` 不会被误删）。
fn title_without_id(t: &Task) -> &str {
    strip_task_id_prefix(&t.id, &t.title)
}

/// 同 `title_without_id`，但按 (id, title) 两个字符串工作，供没有 `Task` 对象的摘要结构复用。
fn strip_task_id_prefix<'a>(id: &str, title: &'a str) -> &'a str {
    match title.strip_prefix(id) {
        Some(rest) => {
            let mut chars = rest.chars();
            let prefixed = match chars.next() {
                None => true,
                Some(c) => c.is_whitespace() || !c.is_alphanumeric(),
            };
            if prefixed {
                rest.trim_start_matches(|c: char| {
                    c.is_whitespace()
                        || matches!(
                            c,
                            '：' | ':'
                                | '—'
                                | '–'
                                | '-'
                                | '、'
                                | '.'
                                | '）'
                                | ')'
                                | ']'
                                | '】'
                                | '」'
                        )
                })
                .trim()
            } else {
                title
            }
        }
        None => title,
    }
}

/// 任务的行内标签：`T1 标题`；标题自带 `T1 ` 前缀时不会重复成 `T1 T1 标题`。
fn task_label(t: &Task) -> String {
    let title = title_without_id(t);
    if title.is_empty() {
        t.id.clone()
    } else {
        format!("{} {}", t.id, title)
    }
}

/// 句子里引用的任务名：`T1「标题」`（同样去掉重复前缀）。
fn task_label_quoted(t: &Task) -> String {
    let title = title_without_id(t);
    if title.is_empty() {
        t.id.clone()
    } else {
        format!("{}「{}」", t.id, title)
    }
}

/// 阶段名的中文说明（面向读者的报告/复盘/审查用；续跑提示里的英文阶段名保持不变）。
fn phase_cn(name: &str) -> &str {
    match name {
        "research" => "调研",
        "plan" => "方案",
        "implement" => "实现",
        "review" => "审查",
        "verify" => "验证",
        "retro" => "回顾",
        "red" => "红",
        "green" => "绿",
        "refactor" => "重构",
        "reproduce" => "复现",
        "hypothesis" => "假设定位",
        "fix" => "修复",
        "regression" => "回归",
        "baseline" => "基线",
        "step" => "小步",
        "checklist" => "清单",
        "findings" => "问题清单",
        _ => name,
    }
}

/// 阶段进度行的中文版（状态符号与英文版一致），供报告/复盘/审查展示。
fn render_phases_line_cn(t: &Task) -> String {
    if t.phases.is_empty() {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    for p in &t.phases {
        let mark = match p.status_eff() {
            "passed" => "✓",
            "skipped" => "⤼",
            "active" => "▶",
            "blocked" => "⛔",
            _ => "·",
        };
        parts.push(format!("{mark}{}", phase_cn(&p.name)));
    }
    parts.join(" → ")
}

/// 方法论的中文名（英文原名放括号里或单独列）。
fn methodology_cn(name: &str) -> &str {
    match name {
        "standard" | "default" => "标准流程",
        "tdd" => "测试先行",
        "debug" => "根因调试",
        "refactor" => "小步重构",
        "review" => "审查驱动",
        "light" => "轻量流程",
        "custom" => "自定义流程",
        _ => name,
    }
}

/// 门控等级的中文名。
fn gate_label_cn(label: &str) -> &str {
    match label {
        "strict" => "严格",
        "standard" => "标准",
        "light" => "轻量",
        other => other,
    }
}

/// 门控等级（枚举）的中文名。
fn gate_cn(tier: GateTier) -> &'static str {
    match tier {
        GateTier::Strict => "严格",
        GateTier::Standard => "标准",
        GateTier::Light => "轻量",
    }
}

/// 预算轴名的中文说法（turns/tokens/minutes）。
fn axis_cn(axis: &str) -> &str {
    match axis {
        "turns" => "轮次",
        "tokens" => "token 数",
        "minutes" => "时长",
        other => other,
    }
}

/// 把历史事件的原始 note（内部格式，带英文阶段名/`c1`/绝对路径等）翻成给人看的说法。
/// 去重仍按原始 note 做指纹，这里只影响展示文本。
fn history_note_cn(st: &GoalState, event: &str, note: &str) -> String {
    let n = note.trim();
    if n.is_empty() {
        return String::new();
    }
    match event {
        "phase-passed" => {
            // 原始格式：`{tid} {from} -> {to}` 或 `{tid} {from} -> done`
            if let Some((tid, rest)) = n.split_once(' ') {
                if let Some((from, to)) = rest.split_once(" -> ") {
                    let to_cn = if to == "done" {
                        "全部完成".to_string()
                    } else {
                        phase_cn(to).to_string()
                    };
                    return format!("{tid}：{} → {}", phase_cn(from), to_cn);
                }
            }
            n.to_string()
        }
        "phase-skipped" => {
            // 原始格式：`{tid} {phase}: {reason}`
            if let Some((tid, rest)) = n.split_once(' ') {
                if let Some((ph, reason)) = rest.split_once(": ") {
                    return format!("{tid}：跳过{}阶段，原因：{reason}", phase_cn(ph));
                }
            }
            n.to_string()
        }
        "retro" => {
            // 原始存的是绝对路径：给人看时换成会话目录里的相对路径。
            if n.ends_with("retro.md") {
                format!("已生成 {}", session_rel_path_for(st, "", "retro.md"))
            } else {
                n.to_string()
            }
        }
        "evidence" | "evidence(tag)" => {
            // 原始格式：`{tid} c{n}: {note}` → `{tid} 第 {n} 条验收标准：{note}`
            if let Some((tid, rest)) = n.split_once(' ') {
                if let Some(after_c) = rest.strip_prefix('c') {
                    if let Some((num, ev)) = after_c.split_once(": ") {
                        if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
                            return format!("{tid} 第 {num} 条验收标准：{ev}");
                        }
                    }
                }
            }
            n.to_string()
        }
        "validate-passed" => {
            // 原始格式：`{tid}（连续 {passes} 轮）自动记 c1：{summary}`
            if let Some((head, summary)) = n.split_once("自动记 c1：") {
                return format!("{head}自动记第 1 条验收标准：{summary}");
            }
            n.to_string()
        }
        "review" => {
            // 原始格式：`{tid}: （auto）goal finish 自动生成审查产物` 等
            if let Some((tid, rest)) = n.split_once(": ") {
                let r = rest
                    .trim_start_matches("（auto）")
                    .replace(
                        "goal finish 自动生成审查产物",
                        "goal finish 时自动生成审查产物",
                    )
                    .replace(
                        "phase next --all 自动生成审查产物",
                        "推进阶段时自动生成审查产物",
                    );
                return format!("{tid}：{r}");
            }
            n.to_string()
        }
        "task-blocked" | "task-blocked(tag)" => {
            // 原始格式：`{tid}: {reason}`
            if let Some((tid, rest)) = n.split_once(": ") {
                return format!("{tid}：{rest}");
            }
            n.to_string()
        }
        "validate-failed" => {
            // 原始格式：`{tid}: {summary}`
            if let Some((tid, rest)) = n.split_once(": ") {
                return format!("{tid}：{rest}");
            }
            n.to_string()
        }
        "budget-inferred" => {
            // 原始格式：`{summary（turns≤.. tokens≤.. minutes≤..）}（来源：目标文本）`
            n.replace("turns≤", "轮次≤")
                .replace("tokens≤", "token 数≤")
                .replace("minutes≤", "分钟≤")
        }
        "budget-limited" => {
            if n == "turns" || n == "tokens" || n == "minutes" {
                axis_cn(n).to_string()
            } else {
                n.to_string()
            }
        }
        "session-rebound" => {
            // 原始格式：`{old_dir} -> {sid}`
            if let Some((old, sid)) = n.split_once(" -> ") {
                return format!("从 {} 重绑到 {}", old, sid);
            }
            n.to_string()
        }
        _ => n.to_string(),
    }
}

/// 过程事件的中文说明；未知事件回退原名，不丢信息。
fn event_cn(event: &str) -> &str {
    match event {
        "evidence" | "evidence(tag)" => "记录证据",
        "validate-passed" => "validate 通过",
        "validate-failed" => "validate 失败",
        "phase-passed" => "阶段通过",
        "phase-skipped" => "跳过阶段",
        "budget-inferred" => "预算识别",
        "plan-created" => "建立计划",
        "task-added" => "新增任务",
        "task-achieved" => "任务完成",
        "task-achieved(auto)" => "任务自动验收",
        "task-achieved(tag)" => "任务自动验收",
        "task-blocked" | "task-blocked(tag)" => "任务阻塞",
        "started" => "开始推进",
        "approved" => "人工批准",
        "auto-approved" => "自动批准",
        "achieved" => "目标达成",
        "unmet" => "目标未达成",
        "retro" => "复盘",
        "review" => "审查",
        "rotate" => "上下文轮换",
        "auto-paused" => "自动暂停",
        "paused" => "暂停",
        "resumed" => "恢复",
        "abandoned" => "放弃目标",
        "budget-limited" => "预算耗尽",
        "budget-inherited" => "继承预算",
        "extended" => "追加预算",
        "extended-still-limited" => "追加后仍受限",
        "human-attached" => "人工接管",
        "human-released" => "人工交还",
        "session-rebound" => "会话重绑",
        "phases-added" => "补充阶段",
        "phase-reset" => "重置阶段",
        _ => event,
    }
}

/// 结束原因的中文说法：内部存的英文原因只作为状态字段，展示给人看时翻成中文。
fn ended_reason_cn(reason: &str) -> String {
    if reason == "all tasks achieved" {
        return "全部任务达成".into();
    }
    if reason == "abandoned" {
        return "已放弃".into();
    }
    if let Some(rest) = reason.strip_prefix("blocked on ") {
        if let Some((id, why)) = rest.split_once(": ") {
            return format!("任务 {id} 阻塞：{why}");
        }
        return format!("任务阻塞：{rest}");
    }
    if let Some(rest) = reason.strip_prefix("budget exhausted: ") {
        let (axis, detail) = rest
            .split_once(" (")
            .map(|(a, d)| (a, d.trim_end_matches(')').to_string()))
            .unwrap_or((rest, String::new()));
        return budget_exhausted_cn(axis, &detail);
    }
    reason.to_string()
}

/// 预算耗尽的展示文案：把 `turns 5/5, tokens 10/0, minutes 0/0` 这串英文轴名换成中文。
fn budget_exhausted_cn(axis: &str, detail: &str) -> String {
    let inner = detail
        .split_once('(')
        .and_then(|(_, r)| r.split_once(')'))
        .map(|(s, _)| s)
        .unwrap_or(detail);
    let nums = inner
        .replace("turns", "轮次")
        .replace("tokens", "token 数")
        .replace("minutes", "分钟");
    if nums.trim().is_empty() {
        format!("预算耗尽，先耗尽的是{}", axis_cn(axis))
    } else {
        format!("预算耗尽，先耗尽的是{}（{nums}）", axis_cn(axis))
    }
}

/// 把一段可能多行的文字压成一行（空白折叠并只取第一句），再按字数截断，供「关键结果」一句话使用。
/// 截断优先落在子句边界（逗号/顿号/冒号/破折号/空白），避免把词从中间切断。
fn one_line_text(s: &str, max_chars: usize) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let first = joined
        .split_inclusive(['。', '；', ';'])
        .next()
        .unwrap_or(joined.as_str())
        .trim()
        .to_string();
    if first.chars().count() <= max_chars {
        return first;
    }
    let chars: Vec<char> = first.chars().collect();
    let window = &chars[..max_chars.min(chars.len())];
    let is_clause = |c: char| matches!(c, '，' | ',' | '、' | '：' | ':' | '—' | '–' | '；' | ';');
    let mut clause_cut = 0usize;
    for (i, &c) in window.iter().enumerate() {
        if is_clause(c) {
            clause_cut = i;
        }
    }
    let cut = if clause_cut >= max_chars / 2 {
        clause_cut
    } else {
        let mut space_cut = 0usize;
        for (i, &c) in window.iter().enumerate() {
            if c.is_whitespace() {
                space_cut = i;
            }
        }
        if space_cut >= max_chars / 2 {
            space_cut
        } else {
            max_chars.saturating_sub(1)
        }
    };
    let mut t: String = chars[..cut].iter().collect();
    while t.ends_with(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '，' | ',' | '、' | '：' | ':' | '—' | '–' | '「' | '（' | '；' | ';'
            )
    }) {
        t.pop();
    }
    t.push('…');
    t
}

/// 报告「关键结果」里每个任务的一句话：标题 + 完成后对用户意味着什么 + 验收情况。
fn key_result_line(t: &Task) -> String {
    let mark = match t.status.as_str() {
        "achieved" => "✓",
        "blocked" => "⛔",
        "active" => "▶",
        _ => "·",
    };
    let tag = match t.status.as_str() {
        "achieved" if t.auto_achieved => "（已完成·自动验收）",
        "achieved" => "（已完成）",
        "active" => "（进行中）",
        "blocked" => "（已阻塞）",
        "pending" => "（待开始）",
        _ => "（状态未知）",
    };
    let desc = one_line_text(&t.description, 100);
    let desc = desc.trim_end_matches(['。', '.', '；', ';']).to_string();
    let meaning = match t.status.as_str() {
        "achieved" => {
            if desc.is_empty() {
                "已通过验收，可以直接交付使用。".to_string()
            } else {
                format!("{desc}；已通过验收，可以直接交付使用。")
            }
        }
        "active" => {
            if desc.is_empty() {
                "正在推进，尚未完成。".to_string()
            } else {
                format!("当前在做：{desc}（尚未完成）。")
            }
        }
        "blocked" => {
            let why = if t.block_reason.is_empty() {
                "原因未记录".to_string()
            } else {
                one_line_text(&t.block_reason, 80)
            };
            format!("被阻塞（{why}），尚未完成。")
        }
        _ => {
            if desc.is_empty() {
                "还没开始。".to_string()
            } else {
                format!("还没开始，计划要做的是：{desc}。")
            }
        }
    };
    let cov = if t.criteria.is_empty() {
        "没有显式验收标准".to_string()
    } else {
        format!(
            "{}/{} 条验收标准有证据",
            covered_criteria(t).len(),
            t.criteria.len()
        )
    };
    let val = if t.validate.is_empty() {
        "没有设置 validate".to_string()
    } else {
        format!("validate 连续通过 {} 轮", t.validate_passes)
    };
    let acceptance = if t.status == "achieved" {
        let how = if t.auto_achieved {
            "自动验收"
        } else {
            "人工确认完成"
        };
        format!("{cov}，{val}，完成方式：{how}")
    } else {
        format!("{cov}，{val}")
    };
    format!(
        "- {mark} **{}**{tag}：{meaning}验收情况：{acceptance}。\n",
        task_label(t)
    )
}

/// 交付报告：结构固定为「结论 → 关键结果 → 验证 → 附录」。
/// - 结论：一段完整中文句子，说清现状、任务完成情况、验收是否全部通过、下一步；
/// - 关键结果：每个任务一句话（标题 + 对用户意味着什么 + 验收情况）；
/// - 验证：预算利用率 / 质量摘要 / 验收自检，各只出现一次；
/// - 附录：任务证据明细（保留 `[x] #N` 与原始证据锚点）、过程记录、方法论与阶段、运行审计、文档产物位置。
pub fn render_report(st: &GoalState, now: i64) -> String {
    render_report_with_dir(st, now, Path::new("."))
}

/// 带项目目录的报告渲染：证据可复核率要按项目目录核对文件/行号是否真实存在。
pub fn render_report_with_dir(st: &GoalState, now: i64, dir: &Path) -> String {
    let mut out = String::new();
    let total = st.tasks.len();
    let done = st.tasks.iter().filter(|t| t.status == "achieved").count();
    let q = quality_stats(st);
    let q_pct = (q.ev_ok * 100).checked_div(q.ev_total).unwrap_or(100);
    let failures = selfcheck_failures(st);
    let weak = weak_evidence_tasks(st);
    let blocked = st.tasks.iter().filter(|t| t.status == "blocked").count();
    let pass_cnt = total.saturating_sub(failures.len());

    out.push_str(&format!("# vibe-goal 交付报告：{}\n\n", st.goal_id));
    out.push_str(&format!("- 目标：{}\n", one_line_text(&st.mission, 160)));
    out.push_str(&format!("- 状态：{}", lifecycle_cn(&st.lifecycle)));
    if let Some(r) = &st.ended_reason {
        out.push_str(&format!("，结束原因：{}", ended_reason_cn(r)));
    }
    out.push('\n');
    out.push_str(&format!("- 进度：{done}/{total} 完成\n\n"));

    // 结论：最先给读者一段完整的话，说清现状、验收是否全部通过、下一步。
    out.push_str("## 结论\n\n");
    {
        let mut c = String::new();
        c.push_str(&format!(
            "这个目标目前处于「{}」状态，{total} 个任务里已完成 {done} 个。",
            lifecycle_cn(&st.lifecycle)
        ));
        if total == 0 {
            c.push_str("当前还没有拆分出任务。");
        } else if st.lifecycle == L_ACHIEVED && failures.is_empty() {
            c.push_str(&format!(
                "验收自检全部通过（{total}/{total} 个任务），每条标准的证据、validate 轮数和阶段门控都已满足，这次交付可以收下。"
            ));
        } else if failures.is_empty() {
            c.push_str(&format!(
                "验收自检已全部通过（{total}/{total} 个任务通过），但目标尚未标记为达成。"
            ));
        } else {
            // 结论句里只点名是哪几个任务没过、卡在哪一项，具体细节留给「验收自检」段，避免一句话塞满术语。
            let brief: Vec<String> = failures
                .iter()
                .map(|(id, fs)| {
                    let names: Vec<String> = fs
                        .iter()
                        .map(|f| {
                            let s = f.trim_start_matches("✗ ");
                            s.split('：').next().unwrap_or(s).to_string()
                        })
                        .collect();
                    format!("{id}（{}）", names.join("、"))
                })
                .collect();
            let why = if st.lifecycle == L_ACHIEVED {
                "但目标已标为达成，交付前请核对以下未通过项"
            } else {
                "这是还没收尾的正常状态，细节见下面「验收自检」"
            };
            c.push_str(&format!(
                "验收自检尚未全部通过：{pass_cnt}/{total} 个任务通过，未通过的是 {}，{why}。",
                brief.join("；")
            ));
        }
        let rest: Vec<String> = st
            .tasks
            .iter()
            .filter(|t| t.status != "achieved")
            .map(|t| {
                if t.status == "blocked" && !t.block_reason.is_empty() {
                    format!("{}（阻塞：{}）", task_label(t), t.block_reason)
                } else {
                    format!("{}（{}）", task_label(t), task_status_cn(&t.status))
                }
            })
            .collect();
        if !rest.is_empty() {
            c.push_str(&format!("还没完成的任务：{}。", rest.join("；")));
        }
        let advice = if st.lifecycle == L_ACHIEVED {
            if failures.is_empty() {
                "任务已完成并交付，可按文末「文档产物位置」归档结论。".to_string()
            } else {
                format!(
                    "状态虽已标为已达成，但验收自检还有 {} 个任务未通过，交付前先核对原因。",
                    failures.len()
                )
            }
        } else if blocked > 0 {
            "先解决阻塞任务，再继续推进剩下的任务。".to_string()
        } else if st.lifecycle == L_BUDGET || st.lifecycle == L_UNMET {
            "预算已耗尽或目标未达成，可以追加预算（goal extend）或缩小范围后重新推进。".to_string()
        } else {
            "继续推进当前任务，全部证据齐备后运行 finish 收尾。".to_string()
        };
        c.push_str(&format!("下一步：{advice}"));
        // 目标覆盖：交付「完成」但目标要求没落地，是这次要解决的核心痛点，结论里必须点名
        let cov = mission_coverage(st);
        if !cov.is_empty() {
            let missing: Vec<&MissionCoverage> = cov.iter().filter(|x| !x.covered()).collect();
            if missing.is_empty() {
                c.push_str(&format!("目标里的 {} 条要求已全部有任务承接。", cov.len()));
            } else {
                let list: Vec<String> = missing
                    .iter()
                    .map(|x| format!("「{}」", truncate_title(&x.segment, 40)))
                    .collect();
                c.push_str(&format!(
                    "但目标里的 {} 条要求还有 {} 条没有任务承接：{}。",
                    cov.len(),
                    missing.len(),
                    list.join("、")
                ));
            }
        }
        out.push_str(&c);
        out.push_str("\n\n");
    }

    // 关键结果：每个任务一句话说清做成了什么、对用户意味着什么、验收情况。
    out.push_str("## 关键结果\n\n");
    if st.tasks.is_empty() {
        out.push_str("还没有任务。\n\n");
    } else {
        for t in &st.tasks {
            out.push_str(&key_result_line(t));
        }
        out.push('\n');
    }

    // 验证：预算利用率、质量摘要、验收自检各只出现一次。
    out.push_str("## 验证\n\n");
    out.push_str("### 预算利用率\n\n");
    {
        let (_, lines, verdict) = budget_efficiency_lines(st, now);
        out.push_str(&verdict);
        out.push_str("\n\n");
        for l in &lines {
            out.push_str(l);
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str("### 质量摘要（真实产出）\n\n");
    out.push_str(&format!(
        "证据合格率 {q_pct}%（{} 条；自动记录 {} 条、人工填写 {} 条）；重复证据 {} 条；有效验收覆盖 {}/{}；距上次进展停滞 {} 轮。\n\n",
        q.ev_total,
        q.auto_ev,
        q.ev_total.saturating_sub(q.auto_ev),
        q.dup,
        q.cov,
        q.crit,
        st.turns_since_progress
    ));
    out.push_str("### 验收自检\n\n");
    for (i, t) in st.tasks.iter().enumerate() {
        let items = static_verify_checks(st, i);
        let failed: Vec<String> = items
            .iter()
            .filter(|it| !it.pass)
            .map(|it| {
                if it.detail.is_empty() {
                    format!("✗ {}", it.name)
                } else {
                    format!("✗ {}：{}", it.name, truncate_title(&it.detail, 60))
                }
            })
            .collect();
        let passed = items.len() - failed.len();
        let ok_list = items
            .iter()
            .filter(|it| it.pass)
            .map(|it| format!("✓ {}", it.name))
            .collect::<Vec<_>>()
            .join("、");
        if failed.is_empty() {
            out.push_str(&format!(
                "- {}：{}/{} 通过（{}）\n",
                task_label(t),
                passed,
                items.len(),
                ok_list
            ));
        } else if ok_list.is_empty() {
            out.push_str(&format!(
                "- {}：{}/{} 通过（未通过：{}）\n",
                task_label(t),
                passed,
                items.len(),
                failed.join("；")
            ));
        } else {
            out.push_str(&format!(
                "- {}：{}/{} 通过（{}；未通过：{}）\n",
                task_label(t),
                passed,
                items.len(),
                ok_list,
                failed.join("；")
            ));
        }
    }
    if !weak.is_empty() {
        out.push_str(&format!(
            "\n复核提示：{} 的验收证据条数与标准条数持平（没有冗余证据），建议抽查每条证据是否都落到可复核锚点。\n",
            weak.join("、")
        ));
    }
    out.push_str(&format!("\n{}\n", criteria_audit_line(st)));
    out.push_str(&format!("{}\n", reviewability_line(st, dir)));
    out.push('\n');

    // 附录：证据明细、过程记录、方法论与阶段、运行审计、文档产物位置。
    out.push_str("## 附录\n\n");
    out.push_str("### 任务证据明细（可复核锚点）\n\n");
    for t in &st.tasks {
        out.push_str(&format!("#### {}\n\n", task_label(t)));
        out.push_str(&format!("- 状态：{}", task_status_cn(&t.status)));
        if t.status == "achieved" && t.auto_achieved {
            out.push_str("（自动验收）");
        }
        out.push('\n');
        if !t.description.is_empty() {
            out.push_str(&format!("- 说明：{}\n", one_line_text(&t.description, 200)));
        }
        if !t.validate.is_empty() {
            out.push_str(&format!(
                "- validate：`{}`（连续通过 {} 轮）\n",
                t.validate, t.validate_passes
            ));
        }
        if !t.block_reason.is_empty() {
            out.push_str(&format!("- 阻塞原因：{}\n", t.block_reason));
        }
        if t.criteria.is_empty() {
            out.push_str("- 验收标准：（无显式标准）\n");
        } else {
            out.push_str("- 验收标准与证据：\n");
            for (ci, c) in t.criteria.iter().enumerate() {
                let n = ci + 1;
                let evs: Vec<&Evidence> = t.evidence.iter().filter(|e| e.criterion == n).collect();
                out.push_str(&format!(
                    "  - [{}] #{} {}\n",
                    if evs.is_empty() { " " } else { "x" },
                    n,
                    c
                ));
                let notes: Vec<&str> = evs.iter().map(|e| e.note.as_str()).collect();
                let uniq = dedup_evidence_notes(notes.iter().copied());
                let skipped = notes.len() - uniq.len();
                for note in uniq {
                    push_evidence_item(&mut out, "    - 证据：", note, 240, "      ", "（空）");
                }
                if skipped > 0 {
                    out.push_str(&format!("    - （另有 {skipped} 条重复证据已省略）\n"));
                }
            }
        }
        out.push('\n');
    }

    // history 摘要（最近 30 条）：长 note 限长换行，重复 note 去重
    out.push_str("### 过程记录（最近 30 条）\n\n");
    {
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for h in st.history.iter().rev().take(30).rev() {
            let fp = evidence_fingerprint(&h.note);
            if !fp.is_empty() && !seen.insert(fp) {
                out.push_str(&format!(
                    "- {} {}（与上文重复，已省略）\n",
                    crate::util::fmt_time(h.ts),
                    event_cn(&h.event)
                ));
                continue;
            }
            let note_cn = history_note_cn(st, &h.event, &h.note);
            let limit = if h.event.starts_with("evidence") {
                120
            } else {
                200
            };
            let lines = format_evidence_lines(&note_cn, limit, "");
            if lines.is_empty() {
                out.push_str(&format!(
                    "- {} {}\n",
                    crate::util::fmt_time(h.ts),
                    event_cn(&h.event)
                ));
            } else {
                out.push_str(&format!(
                    "- {} {}：{}\n",
                    crate::util::fmt_time(h.ts),
                    event_cn(&h.event),
                    lines[0]
                ));
                for l in &lines[1..] {
                    out.push_str(&format!("  {l}\n"));
                }
            }
        }
        if st.history.is_empty() {
            out.push_str("（暂无过程记录）\n");
        }
        out.push('\n');
    }

    // 方法论与阶段：每任务的方法论/分级/阶段完成情况 + 审查/复盘产物状态
    out.push_str("### 方法论与阶段\n\n");
    out.push_str(
        "| 任务 | 类型/风险 | 门控 | 方法论 | 阶段 | 审查产物 |\n|---|---|---|---|---|---|\n",
    );
    for t in &st.tasks {
        let phases = if t.phases.is_empty() {
            "（无阶段）".to_string()
        } else {
            render_phases_line_cn(t)
        };
        let rv = if task_review_passed(t) { "有" } else { "—" };
        out.push_str(&format!(
            "| {} | {}/{} | {} | {} | {} | {} |\n",
            truncate_title(&task_label(t), 40),
            kind_cn(&task_kind(t)),
            risk_cn(&task_risk(t)),
            gate_cn(gate_for(t)),
            if t.methodology.is_empty() {
                "—".to_string()
            } else {
                format!("{}（{}）", methodology_cn(&t.methodology), t.methodology)
            },
            phases,
            rv
        ));
    }
    let has_retro = st.history.iter().any(|h| h.event == "retro");
    out.push_str(&format!(
        "\n- 复盘（retro）：{}\n\n",
        if has_retro {
            format!("已记录（{}）", session_rel_path_for(st, "", "retro.md"))
        } else {
            "未生成（可用 `goal retro`）".to_string()
        }
    ));

    // 运行审计：过程事件统计 + 上下文/效率（三轴预算数字只在上面「预算利用率」出现一次）
    out.push_str("### 运行审计\n\n");
    {
        let mut cnt: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for h in &st.history {
            *cnt.entry(h.event.as_str()).or_insert(0) += 1;
        }
        let g = |k: &str| cnt.get(k).copied().unwrap_or(0);
        let auto_ah = st
            .tasks
            .iter()
            .filter(|t| t.status == "achieved" && t.auto_achieved)
            .count();
        let human_ah = st
            .tasks
            .iter()
            .filter(|t| t.status == "achieved" && !t.auto_achieved)
            .count();
        out.push_str(&format!(
            "- 事件：记录证据 {} 条；validate 失败 {} 次；上下文轮换 {} 次；自动验收 {} 个；人工确认完成 {} 个；任务阻塞 {} 个\n",
            g("evidence") + g("evidence(tag)"),
            g("validate-failed"),
            g("rotate"),
            auto_ah,
            human_ah,
            g("task-blocked") + g("task-blocked(tag)"),
        ));
        let ev_cnt: usize = st.tasks.iter().map(|t| t.evidence.len()).sum();
        let done_cnt = st.tasks.iter().filter(|t| t.status == "achieved").count();
        out.push_str(&format!(
            "- 上下文：{} tokens / 峰值 {} tokens；已去重 {} 条重复记录\n- 效率：每证据约 {} tokens；每完成任务约 {} tokens\n\n",
            st.context_tokens,
            st.context_peak_tokens,
            st.deduped_records,
            if ev_cnt == 0 { 0 } else { st.budget.tokens_used / ev_cnt as u64 },
            if done_cnt == 0 { 0 } else { st.budget.tokens_used / done_cnt as u64 },
        ));
    }

    let path = docs_suggested_path(st, None, now);
    out.push_str(&docs_placement_lines(false, &path));
    out
}

/// 把 git remote 地址规整成可拼网页链接的根（`https://<host>/<owner>/<repo>`）。
/// 支持 `https://github.com/o/r(.git)`、`git@github.com:o/r(.git)`、`ssh://git@github.com/o/r(.git)`；
/// 本地路径/无法识别的远端返回 None（模板会退回通用占位写法）。
pub fn web_root_from_remote(remote: &str) -> Option<String> {
    let raw = remote.trim().trim_end_matches('/');
    if raw.is_empty() {
        return None;
    }
    let (host, path) = if let Some((_, rest)) = raw.split_once("://") {
        // 去掉可能的 user@（如 ssh://git@github.com/o/r）
        let rest = rest.rsplit_once('@').map(|(_, r)| r).unwrap_or(rest);
        let (host, path) = rest.split_once('/')?;
        (host.to_string(), path.to_string())
    } else if let Some((userhost, path)) = raw.split_once(':') {
        // scp 风格：git@github.com:owner/repo.git
        let host = userhost
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(userhost);
        (host.to_string(), path.to_string())
    } else {
        return None;
    };
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if host.is_empty() || segs.len() < 2 {
        return None;
    }
    Some(format!("https://{host}/{}", segs.join("/")))
}

/// 仓库内文件的绝对可点开链接（origin remote + 当前分支推导），例如
/// `https://github.com/vibe-coding-labs/vibe-goal/blob/main/src/goal.rs`；不是 git 仓库/
/// 没有 origin/无法识别 host 时返回 None。
pub fn repo_absolute_url(dir: &Path, rel_path: &str) -> Option<String> {
    let run = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let root = web_root_from_remote(&run(&["remote", "get-url", "origin"])?)?;
    let branch = run(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let branch = if branch.is_empty() || branch == "HEAD" {
        "main".to_string()
    } else {
        branch
    };
    let rel = rel_path.trim_start_matches("./").trim_start_matches('/');
    Some(format!("{root}/blob/{branch}/{rel}"))
}

/// 「交付链接」要求段：给用户的链接/文件位置必须是能直接点开的绝对 URL 或绝对路径，
/// 禁止只写仓库内相对路径；仓库文件示例按 origin remote 推导（推不出来就用通用占位）。
pub fn delivery_links_section() -> String {
    let repo_example = std::env::current_dir()
        .ok()
        .and_then(|d| repo_absolute_url(&d, "<path>"))
        .unwrap_or_else(|| "https://github.com/<org>/<repo>/blob/main/<path>".to_string());
    format!(
        "### 交付链接\n\n\
给用户的每个链接/文件位置都必须是能直接点开的绝对 URL 或绝对路径，禁止只写相对路径（含仓库内相对路径，如 `docs/guides/x.md`）。\
仓库文件用 `{repo_example}`（把 `<path>` 换成实际路径，私有仓库也照样给这个链接）；\
本机服务用 `http://<本机IP>:<端口>`（只绑回环时改给局域网可访问的 IP，并确认已监听）；\
本机文件用 `/home/<用户>/...` 全路径（远程用户打不开，能进仓库就改给上面的仓库链接）。\
交付前用 `gh api repos/<org>/<repo>/contents/<path>` 核对链接确实指向存在的文件。\n\n"
    )
}

/// 给用户的最终汇报模板（`finish`/`achieve` 达成时自动打印，也是提示词约束最终回复写法的样板）。
/// 固定四段：一句话结论 → 关键结果 → 验证方式 → 遗留风险/下一步；每段都用连贯的完整中文句子，
/// 先直接回答「结果怎样、重点是什么」，再展开，禁止零碎要点堆砌、长路径清单和内部术语堆砌。
pub fn render_delivery_summary(st: &GoalState, _now: i64) -> String {
    let total = st.tasks.len();
    let done = st.tasks.iter().filter(|t| t.status == "achieved").count();
    let failures = selfcheck_failures(st);
    let weak = weak_evidence_tasks(st);
    let q = quality_stats(st);
    let q_pct = (q.ev_ok * 100).checked_div(q.ev_total).unwrap_or(100);
    let mission = one_line_text(&st.mission, 60);
    let mission = mission.trim_end_matches(['。', '.', '；', ';']);

    let mut out = String::new();
    out.push_str("## 给用户的最终汇报（按这个结构写给用户）\n\n");

    // 一、一句话结论：先直接说结果怎样、能不能交付。
    out.push_str("### 一句话结论\n\n");
    let concl = match st.lifecycle.as_str() {
        L_ACHIEVED if failures.is_empty() => format!(
            "目标「{mission}」已经达成：{total} 个任务全部完成并通过验收，这次交付可以直接使用。"
        ),
        L_ACHIEVED => format!(
            "目标「{mission}」已标记达成，但验收自检还有 {} 个任务没有通过，交付前需要先核对原因。",
            failures.len()
        ),
        L_BUDGET => format!(
            "目标「{mission}」因为预算耗尽而停下：{total} 个任务完成了 {done} 个，剩下的还没收尾。"
        ),
        L_UNMET => format!(
            "目标「{mission}」没有达成：{total} 个任务完成了 {done} 个，有任务被阻塞或放弃。"
        ),
        _ => format!(
            "目标「{mission}」目前还在推进中：{total} 个任务完成了 {done} 个，还没有到可以交付的程度。"
        ),
    };
    out.push_str(&concl);
    out.push_str("\n\n");

    // 二、关键结果：每个任务用一句话说清做成了什么、验收情况如何。
    out.push_str("### 关键结果\n\n");
    if st.tasks.is_empty() {
        out.push_str("这个目标还没有拆分出任务，所以暂时没有可交付的结果。\n\n");
    } else {
        let mut sentences: Vec<String> = Vec::new();
        for t in &st.tasks {
            let desc = one_line_text(&t.description, 100);
            let desc = desc.trim_end_matches(['。', '.', '；', ';']);
            match t.status.as_str() {
                "achieved" => {
                    let what = if desc.is_empty() {
                        "已经完成并验收通过".to_string()
                    } else {
                        format!("已经完成并验收通过，结果是{desc}")
                    };
                    let cov = if t.criteria.is_empty() {
                        "没有显式验收标准".to_string()
                    } else {
                        format!(
                            "{}/{} 条验收标准有证据",
                            covered_criteria(t).len(),
                            t.criteria.len()
                        )
                    };
                    sentences.push(format!("{}{what}（{cov}）。", task_label_quoted(t)));
                }
                "blocked" => {
                    let why = if t.block_reason.trim().is_empty() {
                        "原因还没有记录".to_string()
                    } else {
                        one_line_text(&t.block_reason, 80)
                    };
                    sentences.push(format!(
                        "{}被阻塞（{why}），还没有完成。",
                        task_label_quoted(t)
                    ));
                }
                "active" => {
                    sentences.push(format!("{}还在进行中，尚未完成。", task_label_quoted(t)))
                }
                _ => sentences.push(format!("{}还没有开始。", task_label_quoted(t))),
            }
        }
        out.push_str(&sentences.join(""));
        out.push_str("\n\n");
    }

    // 三、验证方式：说清靠什么证明做对了（证据、validate 轮数、验收自检）。
    out.push_str("### 验证方式\n\n");
    let mut v: Vec<String> = Vec::new();
    v.push(format!(
        "逐条核对了验收标准的可复核证据，共 {} 条，证据合格率 {q_pct}%。",
        q.ev_total
    ));
    let mut cmds: Vec<String> = Vec::new();
    for t in &st.tasks {
        let cmd = t.validate.trim();
        if !cmd.is_empty() && !cmds.iter().any(|c| c == cmd) {
            cmds.push(cmd.to_string());
        }
    }
    if !cmds.is_empty() {
        let list = cmds
            .iter()
            .map(|c| format!("`{c}`"))
            .collect::<Vec<_>>()
            .join("、");
        v.push(format!(
            "实际跑过 validate 命令 {list}，并确认连续通过达到要求的轮数。"
        ));
    }
    let pass_cnt = total.saturating_sub(failures.len());
    v.push(format!("验收自检 {pass_cnt}/{total} 个任务通过。"));
    out.push_str(&v.join(""));
    out.push_str("\n\n");

    // 四、遗留风险 / 下一步：没过的、阻塞的、证据偏薄的，以及接下来该做什么。
    out.push_str("### 遗留风险 / 下一步\n\n");
    let mut risk: Vec<String> = Vec::new();
    for (id, fs) in &failures {
        let names: Vec<String> = fs
            .iter()
            .map(|f| {
                f.trim_start_matches("✗ ")
                    .split('：')
                    .next()
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        risk.push(format!(
            "{id} 的验收自检还有未通过项（{}），需要先核对",
            names.join("、")
        ));
    }
    for t in st.tasks.iter().filter(|t| t.status == "blocked") {
        let why = if t.block_reason.trim().is_empty() {
            "原因还没有记录".to_string()
        } else {
            one_line_text(&t.block_reason, 80)
        };
        risk.push(format!(
            "{}被阻塞（{why}），需要先解决",
            task_label_quoted(t)
        ));
    }
    if !weak.is_empty() {
        risk.push(format!(
            "{} 的证据刚好覆盖每条标准、没有冗余，建议抽查证据是否都落到可复核的锚点",
            weak.join("、")
        ));
    }
    let next = match st.lifecycle.as_str() {
        L_ACHIEVED if failures.is_empty() => {
            "可以把核心结论整理进 `docs/` 并补 `docs/README.md` 索引，然后把这段汇报直接发给用户。"
                .to_string()
        }
        L_ACHIEVED => "先核对未通过项、修好后再交付。".to_string(),
        L_UNMET => "先解决阻塞任务或缩减范围，再重新推进。".to_string(),
        L_BUDGET => "追加预算（`goal extend`）或缩小范围后重新推进。".to_string(),
        _ => "继续推进当前任务，全部证据齐备后运行 `finish` 收尾。".to_string(),
    };
    if risk.is_empty() {
        out.push_str(&format!(
            "没有遗留风险：所有验收标准都有证据，validate 也已通过。下一步：{next}\n\n"
        ));
    } else {
        out.push_str(&format!(
            "遗留风险：{}。下一步：{next}\n\n",
            risk.join("；")
        ));
    }
    out.push_str(
        "（写给用户时保持这四段的顺序和完整句子：先给一句话结论，再写关键结果、验证方式和遗留风险/下一步；不要改写成零碎要点、长路径清单或术语堆砌。）\n",
    );
    // 五、交付链接：链接一律绝对 URL/绝对路径，禁止只给仓库内相对路径。
    out.push('\n');
    out.push_str(&delivery_links_section());
    out
}

/// goal 达成时的收尾输出（`cmd_finish` 与 `cmd_achieve` 共用）：达成提示 + 报告/复盘路径 + 最终汇报模板。
fn achieved_output(
    st: &GoalState,
    report_path: Option<&Path>,
    retro_path: &Path,
    now: i64,
) -> String {
    let mut out = format!("🎉 全部任务完成，goal 达成（achieved）：{}\n", st.goal_id);
    if let Some(p) = report_path {
        out.push_str(&format!("交付报告：{}\n", p.display()));
    }
    out.push_str(&format!("复盘记录：{}\n\n", retro_path.display()));
    out.push_str(&render_delivery_summary(st, now));
    out
}

/// 纯函数：任务是否走过审查（review 阶段已通过/跳过）。
fn task_review_passed(t: &Task) -> bool {
    t.phases.iter().any(|p| p.name == "review" && p.satisfied())
}

/// 把报告写到当前会话的 `.vibe-anchor/goal/sessions/<session_id>/report.md`，返回路径。
/// 今日日期前缀（YYYY-MM-DD），用于 docs 文档命名。
fn today_slug(now: i64) -> String {
    crate::util::fmt_time(now).chars().take(10).collect()
}

/// 建议文档归档路径：按任务类别给出 `docs/<类别>/YYYY-MM-DD-<slug>.md`。
/// 供 report/retro/review 三处渲染与 `finish`/`achieve` 输出共用，保证建议一致。
pub fn docs_suggested_path(st: &GoalState, t: Option<&Task>, now: i64) -> String {
    let (cat, slug) = match t {
        Some(t) => {
            let cat = match task_kind(t).as_str() {
                "docs" => "guides",
                "fix" | "bug" => "ops",
                "refactor" | "perf" => "design",
                _ => "design",
            };
            let title_slug = title_without_id(t)
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect::<String>()
                .trim_matches('-')
                .chars()
                .take(40)
                .collect::<String>();
            // 纯中文标题按 ASCII 过滤后会只剩空串，别退化成 `t4-t4` 这种重复编号：
            // 有 slug 用 `{id}-{slug}`，没有就只用 `{id}`。
            let tid = t.id.to_ascii_lowercase();
            let slug = if title_slug.is_empty() || title_slug == tid {
                tid
            } else {
                format!("{tid}-{title_slug}")
            };
            (cat, slug)
        }
        None => ("audits", st.goal_id.to_ascii_lowercase()),
    };
    format!("docs/{cat}/{}-{slug}.md", today_slug(now))
}

/// 报告/复盘/审查三件套统一的「文档产物位置」段（渲染到 Markdown 尾部）。
fn docs_placement_lines(is_task_level: bool, path: &str) -> String {
    let mut out = String::new();
    out.push_str("\n## 文档产物位置\n\n");
    out.push_str(
        "- 本件是过程性产物：留在会话目录 `.vibe-anchor/goal/sessions/<sid>/`，不进仓库。\n",
    );
    out.push_str(&format!(
        "- 需要进仓库的结论/方案/审计：放 `{}`（`docs/<类别>/YYYY-MM-DD-<slug>.md`），{cat}，并在 `docs/README.md` 补一行索引。\n",
        path,
        cat = if is_task_level { "按任务类别选目录" } else { "目标级审计归 docs/audits" }
    ));
    out.push_str(
        "- 禁止把文档平铺在 `docs/` 根；被取代的旧文档移到 `docs/archive/` 而不是原地改写。\n",
    );
    let tip = std::env::current_dir()
        .ok()
        .filter(|d| d.join(".git").exists())
        .and_then(|d| repo_absolute_url(&d, path))
        .map(|u| format!("推送后给用户的链接写成绝对 URL：`{u}`"))
        .unwrap_or_else(|| "推送后给用户的链接写成绝对 URL（`https://github.com/<org>/<repo>/blob/main/<path>`），只给仓库内相对路径用户点不开".to_string());
    out.push_str(&format!(
        "- 交付链接：本件的仓库内相对路径本轮不算交付，{tip}；本机文件给 `/home/...` 绝对路径，本机服务给 `http://<IP>:<端口>`。\n",
    ));
    out
}

pub fn write_report(dir: &Path, st: &GoalState, now: i64) -> Result<PathBuf, String> {
    let p = goal_dir(dir).join("report.md");
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 goal 目录失败：{e}"))?;
    }
    write_atomic(&p, &render_report_with_dir(st, now, dir))
        .map_err(|e| format!("写报告失败：{e}"))?;
    Ok(p)
}

/// rotate 交接记录（Markdown）：新会话读它就能接上，不再靠 --continue 复灌几十 MiB 旧历史。
pub fn render_handoff(st: &GoalState, now: i64) -> String {
    render_handoff_for(st, "", now)
}

fn render_handoff_for(st: &GoalState, sid_hint: &str, now: i64) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "# vibe-goal 交接记录（rotate 后新会话先读我）\n\n"
    ));
    out.push_str(&format!("- goal：{}（{}）\n", st.goal_id, st.lifecycle));
    out.push_str(&format!("- 目标：{}\n", st.mission));
    let done = st.tasks.iter().filter(|t| t.status == "achieved").count();
    out.push_str(&format!(
        "- 进度：{}/{} 个任务已完成；生成时间：{}（{}）\n\n",
        done,
        st.tasks.len(),
        crate::util::fmt_time(now),
        elapsed_secs(st, now) / 60
    ));
    out.push_str("## 当前任务（cursor）\n\n");
    match active_task_index(st) {
        Some(i) => {
            let t = &st.tasks[i];
            out.push_str(&format!(
                "- **{} — {}**（状态：{}）\n",
                t.id,
                title_without_id(t),
                t.status
            ));
            if !t.description.is_empty() {
                out.push_str(&format!("- 描述：{}\n", t.description));
            }
            out.push_str(&format!(
                "- 方法论/分级：{} · kind={} risk={} → gate={}{}\n",
                if t.methodology.is_empty() {
                    "未指定"
                } else {
                    &t.methodology
                },
                task_kind(t),
                task_risk(t),
                gate_for(t).label(),
                if t.phases.is_empty() {
                    String::new()
                } else {
                    format!(
                        " · 阶段 {}（当前 {}）",
                        render_phases_line(t),
                        current_phase_index(t)
                            .map(|i| format!("{}/{} {}", i + 1, t.phases.len(), t.phases[i].name))
                            .unwrap_or_else(|| "已完成".into())
                    )
                }
            ));
            for (pi, p) in t.phases.iter().enumerate() {
                out.push_str(&format!(
                    "  - 阶段 {}. {} [{}]{} {}\n",
                    pi + 1,
                    p.name,
                    p.status_eff(),
                    if p.note.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", p.note.chars().take(120).collect::<String>())
                    },
                    if p.status_eff() == "active" {
                        format!("← {}", phase_requirement(&p.name))
                    } else {
                        String::new()
                    }
                ));
            }
            if !t.validate.is_empty() {
                out.push_str(&format!(
                    "- validate：`{}`（连续通过 {}/{} 轮）\n",
                    t.validate,
                    t.validate_passes,
                    t.min_validate_rounds_eff()
                ));
            }
            if t.criteria.is_empty() {
                out.push_str("- 验收标准：（无）\n");
            } else {
                out.push_str("- 验收标准（每条都必须有证据）：\n");
                for (j, c) in t.criteria.iter().enumerate() {
                    let n = j + 1;
                    let evs: Vec<&str> = t
                        .evidence
                        .iter()
                        .filter(|e| e.criterion == n)
                        .map(|e| e.note.as_str())
                        .collect();
                    out.push_str(&format!(
                        "  - [{}] #{} {}\n",
                        if evs.is_empty() { " " } else { "x" },
                        n,
                        c
                    ));
                    for e in evs {
                        out.push_str(&format!(
                            "    - 证据：{}\n",
                            e.chars().take(400).collect::<String>()
                        ));
                    }
                }
            }
            // 其他证据（criterion=0 或超出范围）
            let extra: Vec<&Evidence> = t
                .evidence
                .iter()
                .filter(|e| e.criterion == 0 || e.criterion > t.criteria.len())
                .collect();
            if !extra.is_empty() {
                out.push_str("- 其他证据：\n");
                for e in extra {
                    out.push_str(&format!(
                        "  - {}\n",
                        e.note.chars().take(400).collect::<String>()
                    ));
                }
            }
            out.push_str(&format!(
                "\n### 下一步\n\n- 当前任务还缺的证据：{} 条（口径见上）；\n- 完成后：`vibe-goal evidence --criterion N \"...\"`，再 `vibe-goal achieve`；\n- 先运行一次 validate 确认测试仍绿；\n\n",
                t.criteria.len() - covered_criteria(t).len()
            ));
        }
        None => out.push_str("（当前没有执行中的任务）\n\n"),
    }
    out.push_str("## 已完成任务（要点）\n\n");
    let mut any = false;
    for t in &st.tasks {
        if t.status == "achieved" {
            any = true;
            out.push_str(&format!("- ✓ {}\n", task_label(t)));
            for e in t.evidence.iter().rev().take(2) {
                out.push_str(&format!(
                    "  - c{}：{}\n",
                    e.criterion,
                    e.note.chars().take(240).collect::<String>()
                ));
            }
        } else if t.status == "blocked" {
            any = true;
            out.push_str(&format!("- ⛔ {}：{}\n", task_label(t), t.block_reason));
        }
    }
    if !any {
        out.push_str("（暂无）\n");
    }
    out.push_str("\n## 剩余任务\n\n");
    let rest: Vec<&Task> = st.tasks.iter().filter(|t| t.status == "pending").collect();
    if rest.is_empty() {
        out.push_str("（无）\n");
    } else {
        for t in rest {
            out.push_str(&format!(
                "- · {}（criteria {} 条）\n",
                task_label(t),
                t.criteria.len()
            ));
        }
    }
    out.push_str("\n## 最近过程记录\n\n");
    for h in st.history.iter().rev().take(10).rev() {
        out.push_str(&format!(
            "- [{}] {} {}\n",
            crate::util::fmt_time(h.ts),
            h.event,
            h.note.chars().take(160).collect::<String>()
        ));
    }
    out.push_str(&format!(
        "\n> 旧会话的对话记录已归档到 `{}`（不会自动载入）。以上内容就是全部上下文。\n",
        session_rel_path_for(st, sid_hint, "archive/")
    ));
    out
}

/// 写 handoff.md（rotate 时生成；新会话读它接续）到指定会话目录。
pub fn write_handoff_for(
    dir: &Path,
    session_id: &str,
    st: &GoalState,
    now: i64,
) -> Result<PathBuf, String> {
    let p = goal_dir_for(dir, session_id).join("handoff.md");
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 goal 目录失败：{e}"))?;
    }
    write_atomic(&p, &render_handoff_for(st, session_id, now))
        .map_err(|e| format!("写 handoff.md 失败：{e}"))?;
    Ok(p)
}

/// 写当前会话的 handoff.md。
#[allow(dead_code)]
pub fn write_handoff(dir: &Path, st: &GoalState, now: i64) -> Result<PathBuf, String> {
    write_handoff_for(dir, &current_session_id(), st, now)
}

/// 归档指定会话的当前 transcript（rotate 前调用；失败不阻断 rotate）。
/// 归档后按 `[logging]` 的 archive_keep / archive_max_mb 清理最旧归档（始终保留最新一份）。
fn archive_transcript_for(
    dir: &Path,
    session_id: &str,
    st: &GoalState,
    now: i64,
) -> Option<PathBuf> {
    let lg = crate::config::Config::load()
        .map(|c| c.logging)
        .unwrap_or_default();
    archive_transcript_with(dir, session_id, st, now, &lg)
}

/// 与 `archive_transcript_for` 相同，但显式接收 `[logging]` 配置（便于单测注入小阈值）。
fn archive_transcript_with(
    dir: &Path,
    session_id: &str,
    st: &GoalState,
    now: i64,
    lg: &crate::config::Logging,
) -> Option<PathBuf> {
    let src = PathBuf::from(&st.transcript_path);
    if st.transcript_path.is_empty() || !src.exists() {
        return None;
    }
    let ad = goal_dir_for(dir, session_id).join("archive");
    let _ = std::fs::create_dir_all(&ad);
    let base = src
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "transcript.jsonl".into());
    let mut dst = ad.join(format!("{now}-{base}"));
    let mut n = 1;
    while dst.exists() {
        dst = ad.join(format!("{now}-{n}-{base}"));
        n += 1;
    }
    let archived = match std::fs::copy(&src, &dst) {
        Ok(_) => Some(dst.clone()),
        Err(_) => None,
    };
    if archived.is_none() {
        return None;
    }
    let pruned = prune_archive_dir(&ad, lg);
    crate::goallog::log(
        "archive",
        &format!(
            "归档 transcript {}（{} 字节）；清理旧归档 {} 份 / {} 字节",
            dst.display(),
            std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0),
            pruned.files_removed,
            pruned.bytes_removed
        ),
        serde_json::json!({
            "dir": dir.to_string_lossy(),
            "goal_id": st.goal_id,
            "session_id": session_id,
            "archived": dst.to_string_lossy(),
            "archive_bytes": std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0),
            "keep": lg.archive_keep,
            "max_bytes": lg.archive_max_bytes(),
            "removed": pruned.files_removed,
            "removed_bytes": pruned.bytes_removed,
        }),
    );
    Some(dst)
}

/// 清理归档的统计结果（可单测）。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ArchivePruneStats {
    pub files_removed: usize,
    pub bytes_removed: u64,
    pub files_kept: usize,
    pub bytes_kept: u64,
}

/// 按 archive_keep（份数）与 archive_max_mb（大小）清理归档目录中最旧的文件，
/// 始终保留最新一份（按文件修改时间 mtime，最旧优先删）。
pub fn prune_archive_dir(ad: &Path, lg: &crate::config::Logging) -> ArchivePruneStats {
    let mut stats = ArchivePruneStats::default();
    let mut entries: Vec<(std::path::PathBuf, u64, std::time::SystemTime)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(ad) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file()
                && let Ok(m) = std::fs::metadata(&p)
            {
                entries.push((p, m.len(), m.modified().unwrap_or(std::time::UNIX_EPOCH)));
            }
        }
    }
    // 最旧在前（mtime 升序，同 mtime 按文件名）
    entries.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
    let keep = lg.archive_keep;
    let max_bytes = lg.archive_max_bytes();
    let total: u64 = entries.iter().map(|(_, n, _)| *n).sum();
    let mut cur_total = total;
    let mut cur_count = entries.len();
    let mut removed_any: Vec<(std::path::PathBuf, u64)> = Vec::new();
    // 从最旧开始删，直到满足份数 ≤ keep（若 keep>0）且总大小 ≤ max_bytes（若 max_bytes>0），
    // 且至少保留最新 1 份。
    for (p, size, _) in &entries {
        if cur_count <= 1 {
            break;
        }
        let over_count = keep > 0 && cur_count > keep;
        let over_bytes = max_bytes > 0 && cur_total > max_bytes;
        if !over_count && !over_bytes {
            break;
        }
        if std::fs::remove_file(p).is_ok() {
            cur_count -= 1;
            cur_total = cur_total.saturating_sub(*size);
            stats.files_removed += 1;
            stats.bytes_removed += *size;
            removed_any.push((p.clone(), *size));
        }
    }
    stats.files_kept = cur_count;
    stats.bytes_kept = cur_total;
    let _ = removed_any;
    stats
}

pub fn render_status(st: &GoalState, now: i64) -> String {
    render_status_with_dir(st, now, Path::new("."))
}

/// 带项目目录的 status 渲染（证据可复核率要按项目目录核对文件/行号）。
pub fn render_status_with_dir(st: &GoalState, now: i64, dir: &Path) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "goal：{}（{}）\n目标：{}\n状态：{}\n",
        st.goal_id,
        lifecycle_cn(&st.lifecycle),
        st.mission,
        lifecycle_cn(&st.lifecycle)
    ));
    // 质量健康行：证据合格、重复证据、自动/人工占比（让 status 一眼看到真实产出质量）
    let ev_total: usize = st.tasks.iter().map(|t| t.evidence.len()).sum();
    let ev_ok: usize = st
        .tasks
        .iter()
        .flat_map(|t| t.evidence.iter())
        .filter(|e| evidence_quality(&e.note).is_ok())
        .count();
    let mut fps: std::collections::HashSet<String> = std::collections::HashSet::new();
    let dup: usize = st
        .tasks
        .iter()
        .flat_map(|t| t.evidence.iter())
        .filter(|e| {
            let fp = evidence_fingerprint(&e.note);
            !fp.is_empty() && !fps.insert(fp)
        })
        .count();
    let auto_ev: usize = st
        .tasks
        .iter()
        .flat_map(|t| t.evidence.iter())
        .filter(|e| e.auto)
        .count();
    let q_pct = if ev_total == 0 {
        100
    } else {
        (ev_ok * 100) / ev_total
    };
    out.push_str(&format!(
        "质量：证据合格率 {}%（{} 条，自动记录 {} 条、人工填写 {} 条）；重复证据 {} 条\n",
        q_pct,
        ev_total,
        auto_ev,
        ev_total - auto_ev,
        dup
    ));
    out.push_str(&criteria_audit_line(st));
    out.push('\n');
    out.push_str(&reviewability_line(st, dir));
    out.push('\n');
    if st.action_fail_count > 0 {
        out.push_str(&format!(
            "重试：动作失败 {} 次，退避剩余 {}s（{}）\n",
            st.action_fail_count,
            (st.action_retry_after - now_secs()).max(0),
            st.last_action_error
        ));
    }
    let b = &st.budget;
    let big = |max: u64| {
        if max == 0 {
            "∞".to_string()
        } else {
            max.to_string()
        }
    };
    let (pt, pk, pm) = budget_pct(st, now);
    let pct = |x: Option<u64>| x.map(|v| format!(" {v}%")).unwrap_or_default();
    out.push_str(&format!(
        "预算：轮次 {}/{}{}；token 数 {}/{}{}；时长 {}/{}{}（已用 {:.1} 分钟）\n",
        b.turns_used,
        big(b.turns_max),
        pct(pt),
        b.tokens_used,
        big(b.tokens_max),
        pct(pk),
        elapsed_secs(st, now) / 60,
        big(b.minutes_max),
        pct(pm),
        elapsed_secs(st, now) as f64 / 60.0
    ));
    if !b.origin.is_empty() {
        let label = match b.origin.as_str() {
            "prompt" => "从目标文本自动识别（可在 `start --turns/--tokens/--minutes` 覆盖）",
            "flag" => "start 时显式指定",
            other => other,
        };
        out.push_str(&format!("预算来源：{label}\n"));
    }
    if let Some(axis) = budget_nearing_limit(st, now) {
        out.push_str(&format!(
            "⚠ 预算将尽（{} 已用 ≥{BUDGET_WARN_PCT}%）\n",
            axis_cn(axis)
        ));
    }
    {
        let transcript_bytes = std::fs::metadata(&st.transcript_path)
            .map(|m| m.len())
            .unwrap_or(0);
        let rotate_hint = rotate_needed(transcript_bytes, st.context_tokens);
        out.push_str(&format!(
            "上下文：{} tokens（峰值 {} tokens；轮换阈值 {} tokens / {} MiB；对话记录 {} MiB{}{}）\n",
            st.context_tokens,
            st.context_peak_tokens,
            rotate_context_threshold().min(1_000_000_000),
            ROTATE_BYTES / (1024 * 1024),
            transcript_bytes / (1024 * 1024),
            if st.deduped_records > 0 {
                format!("；已去重 {} 条重复记录", st.deduped_records)
            } else {
                String::new()
            },
            if rotate_hint { "；⚠ 已超阈值，建议 goal rotate" } else { "" }
        ));
    }
    if !st.cursor.is_empty() {
        out.push_str(&format!("当前任务：{}\n", st.cursor));
    }
    // token 归因：成本 ≈ 往返次数 × 每往返上下文。没有往返记录（旧 state / 新 goal 首轮）不输出。
    let calls_total: u64 = st.tasks.iter().map(|t| t.model_calls).sum();
    if calls_total > 0 {
        let tools_total: u64 = st.tasks.iter().map(|t| t.tool_calls).sum();
        let ctx_sum: u64 = st.tasks.iter().map(|t| t.context_sum_tokens).sum();
        out.push_str(&format!(
            "往返：本 goal 共 {} 次模型往返；工具调用 {} 次；每往返工具 {:.2} 个；每往返平均上下文 {} tokens\n",
            calls_total,
            tools_total,
            tools_total as f64 / calls_total as f64,
            ctx_sum / calls_total
        ));
        if let Some(i) = active_task_index(st) {
            let t = &st.tasks[i];
            if t.model_calls > 0 {
                out.push_str(&format!(
                    "      当前任务 {}：往返 {} 次；工具调用 {} 次；每往返平均上下文 {} tokens\n",
                    t.id,
                    t.model_calls,
                    t.tool_calls,
                    avg_context_per_call(t)
                ));
            }
        }
    }
    if let Some(r) = &st.ended_reason {
        out.push_str(&format!("结束原因：{}\n", ended_reason_cn(r)));
    }
    out.push_str("\n任务列表：\n");
    for (i, t) in st.tasks.iter().enumerate() {
        let mark = if t.id == st.cursor {
            "▶"
        } else {
            match t.status.as_str() {
                "achieved" => "✓",
                "blocked" => "⛔",
                "active" => "●",
                _ => "·",
            }
        };
        let val = if t.validate.is_empty() {
            "无"
        } else {
            t.validate.as_str()
        };
        let auto_tag = if t.auto_achieved {
            "·自动验收"
        } else {
            ""
        };
        let gate_tag = format!(
            "{}/{}（{}门控）",
            kind_cn(&task_kind(t)),
            risk_cn(&task_risk(t)),
            gate_cn(gate_for(t))
        );
        out.push_str(&format!(
            "  {mark} {n}. {} [{}{auto_tag}] {gate_tag} 验收标准 {} 条；validate 命令：{val}\n",
            task_label(t),
            task_status_cn(&t.status),
            t.criteria.len(),
            n = i + 1,
        ));
        if !t.criteria.is_empty() {
            let covered = covered_criteria(t);
            let mut parts: Vec<String> = Vec::new();
            for (i, c) in t.criteria.iter().enumerate() {
                let n = i + 1;
                parts.push(format!(
                    "{}#{n} {c}",
                    if covered.contains(&n) { "✓" } else { "·" }
                ));
            }
            out.push_str(&format!("      验收标准：{}\n", parts.join(" | ")));
            if !t.validate.is_empty() {
                out.push_str(&format!(
                    "      validate 连续通过：{}/{} 轮\n",
                    t.validate_passes,
                    t.min_validate_rounds_eff()
                ));
            }
        }
        if !t.evidence.is_empty() {
            out.push_str(&format!("      证据：{} 条\n", t.evidence.len()));
        }
        if !t.phases.is_empty() {
            out.push_str(&format!("      阶段：{}\n", render_phases_line_cn(t)));
        }
        if !t.block_reason.is_empty() {
            out.push_str(&format!("      阻塞：{}\n", t.block_reason));
        }
    }
    out
}

pub fn render_cursor(st: &GoalState, now: i64) -> String {
    let idx = match active_task_index(st) {
        Some(i) => i,
        None => return "没有处于执行中的任务。".into(),
    };
    let t = &st.tasks[idx];
    let mut out = String::new();
    out.push_str(&format!("当前任务：{} — {}\n", t.id, title_without_id(t)));
    if !t.description.is_empty() {
        out.push_str(&format!("说明：{}\n", t.description));
    }
    if !t.phases.is_empty() {
        out.push_str(&format!(
            "方法论：{}\n阶段：{}\n",
            if t.methodology.is_empty() {
                "未命名".to_string()
            } else {
                format!("{}（{}）", methodology_cn(&t.methodology), t.methodology)
            },
            render_phases_line_cn(t)
        ));
        if let Some(i) = current_phase_index(t) {
            out.push_str(&format!(
                "当前阶段：{}/{} {} — {}\n",
                i + 1,
                t.phases.len(),
                phase_cn(&t.phases[i].name),
                phase_requirement(&t.phases[i].name)
            ));
        }
    }
    if !t.validate.is_empty() {
        out.push_str(&format!("验收命令：{}\n", t.validate));
    }
    if t.criteria.is_empty() {
        out.push_str("验收标准：（无）\n");
    } else {
        out.push_str("验收标准：\n");
        for (i, c) in t.criteria.iter().enumerate() {
            let covered = t.evidence.iter().any(|e| e.criterion == i + 1);
            out.push_str(&format!(
                "  [{}] #{} {}\n",
                if covered { "x" } else { " " },
                i + 1,
                c
            ));
        }
    }
    out.push_str(&format!(
        "预算：轮次 {}/{}，token 数 {}/{}，时长 {:.1}/{}\n",
        st.budget.turns_used,
        if st.budget.turns_max == 0 {
            "∞".into()
        } else {
            st.budget.turns_max.to_string()
        },
        st.budget.tokens_used,
        if st.budget.tokens_max == 0 {
            "∞".into()
        } else {
            st.budget.tokens_max.to_string()
        },
        elapsed_secs(st, now) as f64 / 60.0,
        if st.budget.minutes_max == 0 {
            "∞".into()
        } else {
            st.budget.minutes_max.to_string()
        },
    ));
    out
}

/// 按字符数截断（超出加 `…`），用于续跑提示里压缩长文本。
pub(crate) fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// 纯函数：本轮续跑提示用紧凑版还是完整版。
/// GOAL_PROMPT=full 强制完整版；GOAL_PROMPT=compact 强制紧凑版；否则按 state.compact_prompt。
pub fn prompt_is_compact(state_compact: bool, env_goal_prompt: Option<&str>) -> bool {
    match env_goal_prompt
        .map(|v| v.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("full") => false,
        Some("compact") | Some("brief") => true,
        _ => state_compact,
    }
}

/// Stop hook / watchdog / SessionStart 共用的续跑提示入口：默认紧凑版（省 token），
/// GOAL_PROMPT=full 或 state.compact_prompt=false 时回退完整版。
pub(crate) fn continuation_prompt_for(st: &GoalState, now: i64) -> String {
    let env = std::env::var("GOAL_PROMPT").ok();
    if prompt_is_compact(st.compact_prompt, env.as_deref()) {
        compact_prompt(st, now)
    } else {
        continuation_prompt(st, now)
    }
}

/// 紧凑续跑提示（每轮 Stop hook 注入）：只保留本轮真正需要的信息——阶段/任务/未完成标准/
/// validate 状态/证据条数/预算与上下文告警/三条省 token 硬规则/关键操作指令；完整指南只在
/// SessionStart 与 goal start 输出一次（省 token：固定样板控制在 ~1000 字符内）。
pub(crate) fn compact_prompt(st: &GoalState, now: i64) -> String {
    let t = match active_task_index(st) {
        Some(i) => &st.tasks[i],
        None => {
            return "【vibe-goal】没有可执行的任务，运行 `vibe-goal status` 查看。".into();
        }
    };
    let mut p = String::new();
    p.push_str("【vibe-goal 续跑】");
    if st.handoff_pending {
        p.push_str(&format!(
            "先 Read `{}` 接续 rotate 前的进度。",
            session_rel_path_for(st, "", "handoff.md")
        ));
    }
    p.push('\n');
    if let Some(i) = current_phase_index(t) {
        let ph = &t.phases[i];
        p.push_str(&format!(
            "阶段 {}/{}：{}（{}）要求：{}；阶段进度：{}。完成后 `vibe-goal phase next \"说明\"`。\n",
            i + 1,
            t.phases.len(),
            ph.name,
            if t.methodology.is_empty() { "未命名" } else { &t.methodology },
            truncate_chars(phase_requirement(&ph.name), 60),
            render_phases_line(t),
        ));
    }
    p.push_str(&format!(
        "任务 {}：{}（{}/{}，gate={}，validate 需连续 {} 轮）\n",
        t.id,
        truncate_chars(title_without_id(t), 60),
        task_kind(t),
        task_risk(t),
        gate_for(t).label(),
        t.min_validate_rounds_eff()
    ));
    let mut done = 0usize;
    let mut pending: Vec<String> = Vec::new();
    for (i, c) in t.criteria.iter().enumerate() {
        if t.evidence.iter().any(|e| e.criterion == i + 1) {
            done += 1;
        } else {
            pending.push(format!("#{} {}", i + 1, truncate_chars(c, 50)));
        }
    }
    p.push_str(&format!("验收标准：{}/{} 已完成", done, t.criteria.len()));
    if !pending.is_empty() {
        p.push_str(&format!("；待补证据：{}", pending.join("；")));
    }
    p.push('\n');
    if !t.validate.is_empty() {
        p.push_str(&format!(
            "validate：{}（连续通过 {}/{} 轮）",
            truncate_chars(&t.validate, 80),
            t.validate_passes,
            t.min_validate_rounds_eff()
        ));
        if t.validate_fail_count > 0 {
            p.push_str(&format!(
                "；连续失败 {} 次，退避剩余 {}s",
                t.validate_fail_count,
                validate_backoff_remaining(t, now)
            ));
        }
        if !t.last_validate_error.is_empty() {
            p.push_str(&format!(
                "；上次失败：{}",
                truncate_chars(&t.last_validate_error, 120)
            ));
        }
        p.push('\n');
    }
    let (pt, pk, pm) = budget_pct(st, now);
    let opt_pct = |x: Option<u64>| x.map(|v| format!("({v}%)")).unwrap_or_default();
    p.push_str(&format!(
        "预算：turns {}/{}{} tokens {}/{}{} minutes {}/{}{} | 上下文 {} tokens（峰值 {}，阈值 {}）{}",
        st.budget.turns_used,
        if st.budget.turns_max == 0 { "∞".into() } else { st.budget.turns_max.to_string() },
        opt_pct(pt),
        st.budget.tokens_used,
        if st.budget.tokens_max == 0 { "∞".into() } else { st.budget.tokens_max.to_string() },
        opt_pct(pk),
        elapsed_secs(st, now) / 60,
        if st.budget.minutes_max == 0 { "∞".into() } else { st.budget.minutes_max.to_string() },
        opt_pct(pm),
        st.context_tokens,
        st.context_peak_tokens,
        rotate_context_threshold().min(1_000_000_000),
        if rotate_needed(
            std::fs::metadata(&st.transcript_path).map(|m| m.len()).unwrap_or(0),
            st.context_tokens
        ) {
            " ⚠超阈值"
        } else {
            ""
        }
    ));
    if let Some(axis) = budget_nearing_limit(st, now) {
        p.push_str(&format!("；预算将尽({axis})"));
    }
    p.push('\n');
    if let Some(line) = stop_advice_line(st, now) {
        p.push_str(&line);
    }
    let transcript_bytes = std::fs::metadata(&st.transcript_path)
        .map(|m| m.len())
        .unwrap_or(0);
    if rotate_needed(transcript_bytes, st.context_tokens) {
        p.push_str("【上下文将满】先落证据/achieve 当前任务，再 `vibe-goal rotate`（被拒=有人连接/hold，不要重试，继续当前任务）；新会话先读 handoff.md。\n");
    }
    if st.turns_since_progress >= STALL_WARN_TURNS {
        p.push_str(&format!(
            "【停滞警告】已连续 {} 轮无进展：换方案或 `vibe-goal block \"原因\"`，不要重复同样尝试。\n",
            st.turns_since_progress
        ));
    }
    if st.budget.turns_max > 0 {
        let left = st.budget.turns_max.saturating_sub(st.budget.turns_used);
        if left <= 3 {
            p.push_str(&format!("【预算将尽】仅剩 {left} 轮：优先收尾当前任务。\n"));
        }
    }
    p.push_str(DOCS_CONVENTION_SHORT);
    p.push('\n');
    p.push_str(TOKEN_RULES_SHORT);
    p.push('\n');
    p.push_str(LINK_RULE_SHORT);
    p.push('\n');
    p.push_str(
        "规则：把当前任务做到可交付并跑通 validate；证据写具体锚点（文件:行号/输出），用 `<evidence criterion=\"N\" note=\"...\"/>` 标签（0 次 CLI 调用）或 `goal evidence --criterion 1 \"…\" --criterion 2 \"…\"` 批量记；齐后一条 `goal finish`（或 `goal achieve`）收尾；无法推进 `goal block \"原因\"`；详见 `vibe-goal help`。",
    );
    p
}

/// 省 token 三条硬规则（紧凑版与完整版共用同一措辞，避免口径分叉）。
/// 依据实测：token 消耗 ≈ 模型往返次数 × 每往返上下文，cache_read 占总量 ~96%，
/// 平均每往返上下文约 89k tokens——减少往返、禁止整文件 dump 比压缩提示更省。
pub const TOKEN_RULES_SHORT: &str = "省 token（token ≈ 往返次数 × 每轮上下文）：①一轮内把互不依赖的查证/编辑批量发出，别一件事一次往返；②禁止整文件 dump/整篇 cat，先 grep -n 再 Read 局部或 head/tail；③同一文件别反复整篇读写，改完一次跑全量测试。";

/// 交付链接硬规则：给用户的链接必须是可点开的绝对 URL 或绝对路径，禁止只给相对路径。
pub const LINK_RULE_SHORT: &str = "交付链接：给用户的每个链接/文件位置都要可点开的绝对 URL 或绝对路径（github 文件 `https://github.com/<org>/<repo>/blob/main/<path>`，本机服务 `http://<IP>:<端口>`，本机文件 `/home/...`），禁止只写相对路径。";

fn continuation_prompt(st: &GoalState, now: i64) -> String {
    let t = match active_task_index(st) {
        Some(i) => &st.tasks[i],
        None => return "没有可执行的任务，调用 `vibe-goal status` 查看。".into(),
    };
    let mut p = String::new();
    p.push_str("【vibe-goal 自动续跑】\n");
    // rotate 后的新会话上下文是干净的：必须先读交接记录，否则会丢失前因后果
    if st.handoff_pending {
        p.push_str(
            &format!(
                "【先读交接记录】上下文刚经过 rotate 重置（新会话不再 --continue 旧对话）。\n第一步务必先读 `{}`（用 Read 工具），它包含：目标、当前任务与验收标准、\
已有证据、已完成任务要点、下一步。读完再动手，不要凭记忆猜。\n",
                session_rel_path_for(st, "", "handoff.md")
            ),
        );
    }
    // 阶段门控：当前阶段的要求写在最前面（方法论驱动的执行顺序）
    if let Some(i) = current_phase_index(t) {
        let ph = &t.phases[i];
        p.push_str(&format!(
            "【当前阶段 {}/{}：{}】（{}）\n要求：{}\n阶段进度：{}\n通过本阶段：完成要求后运行 `vibe-goal phase next \"说明\"`（不可跳过的 review/verify 需先满足门控）。\n",
            i + 1,
            t.phases.len(),
            ph.name,
            if t.methodology.is_empty() { "未命名" } else { &t.methodology },
            phase_requirement(&ph.name),
            render_phases_line(t),
        ));
    }
    p.push_str(&format!(
        "分级：kind={} risk={} → gate={}（validate 连续通过门槛 {} 轮{}）\n",
        task_kind(t),
        task_risk(t),
        gate_for(t).label(),
        t.min_validate_rounds_eff(),
        if gate_for(t) == GateTier::Strict {
            "；strict：全部阶段必须真正通过，review 必须有审查产物，修 bug 要带回归测试"
        } else {
            ""
        }
    ));
    p.push_str(&format!("总目标：{}\n", st.mission));
    p.push_str(&format!("当前任务 {}：{}\n", t.id, title_without_id(t)));
    if !t.description.is_empty() {
        p.push_str(&format!(
            "任务描述：{}\n",
            truncate_chars(&t.description, 600)
        ));
    }
    if t.criteria.is_empty() {
        p.push_str("验收标准：（无显式标准，请自行确保任务真正完成）\n");
    } else {
        // 每条标准只标 [x]/[ ] 与标准文本：证据全文不再塞进这里（否则每轮重复几千字）
        p.push_str("验收标准（每条都必须有证据；已完成的标 x，最近证据摘要见下）：\n");
        for (i, c) in t.criteria.iter().enumerate() {
            let ev: Vec<&Evidence> = t.evidence.iter().filter(|e| e.criterion == i + 1).collect();
            p.push_str(&format!(
                "  [{}] #{} {}（证据 {} 条）\n",
                if ev.is_empty() { " " } else { "x" },
                i + 1,
                c,
                ev.len()
            ));
        }
    }
    if !t.validate.is_empty() {
        let need = t.min_validate_rounds_eff();
        p.push_str(&format!(
            "验证命令（validate）：{}（连续通过 {}/{} 轮才允许自动记 #1；criterion≥2 仍须逐条真证据；achieve 也要求连续通过达 {} 轮）\n",
            t.validate,
            t.validate_passes.min(need * 10),
            need,
            need
        ));
        if t.validate_fail_count > 0 {
            p.push_str(&format!(
                "【validate 重试状态】连续失败 {} 次；退避中剩余 {}s 后 hook 自动重试（手动 `goal achieve` 不受退避限制）\n",
                t.validate_fail_count,
                validate_backoff_remaining(t, now)
            ));
        }
        if !t.last_validate_error.is_empty() {
            p.push_str(&format!(
                "【validate 上次失败】{}（修到它通过；失败会清零连续计数）\n",
                t.last_validate_error
            ));
        }
    }
    // 已有证据摘要：按 criterion 汇总「条数 + 最近一条截断摘要」，不重复贴证据全文
    if !t.evidence.is_empty() {
        let mut lines: Vec<String> = Vec::new();
        let mut crits: Vec<usize> = t.evidence.iter().map(|e| e.criterion).collect();
        crits.sort_unstable();
        crits.dedup();
        for c in crits {
            let evs: Vec<&Evidence> = t.evidence.iter().filter(|e| e.criterion == c).collect();
            if let Some(last) = evs.last() {
                lines.push(format!(
                    "  - [c{}] {} 条，最近：{}",
                    c,
                    evs.len(),
                    truncate_chars(&last.note, 120)
                ));
            }
        }
        p.push_str("已有证据（摘要）：\n");
        for l in lines {
            p.push_str(&l);
            p.push('\n');
        }
    }
    let (pt, pk, pm) = budget_pct(st, now);
    let pct_s = |x: Option<u64>| x.map(|v| format!("（已用 {v}%）")).unwrap_or_default();
    p.push_str(&format!(
        "预算：turns {}/{}{}，tokens {}/{}{}，minutes {}/{}{}\n",
        st.budget.turns_used,
        if st.budget.turns_max == 0 {
            "∞".into()
        } else {
            st.budget.turns_max.to_string()
        },
        pct_s(pt),
        st.budget.tokens_used,
        if st.budget.tokens_max == 0 {
            "∞".into()
        } else {
            st.budget.tokens_max.to_string()
        },
        pct_s(pk),
        {
            let r = remaining_minutes(st, now);
            if r < 0 {
                "∞".to_string()
            } else {
                r.to_string()
            }
        },
        st.budget.minutes_max,
        pct_s(pm),
    ));
    if let Some(axis) = budget_nearing_limit(st, now) {
        p.push_str(&format!(
            "【预算将尽·{axis}】已用 ≥{BUDGET_WARN_PCT}%：优先收尾当前任务（落证据/achieve），不要开新的大改动；\n如果确实还需要更多轮次/时间/预算，显式用 `vibe-goal extend --turns/--tokens/--minutes` 追加并说明理由。\n"
        ));
    }
    // 上下文体检：transcript 体量 + 最近一次请求的上下文 token 数（后者直接决定每轮 cache_read 成本）
    let transcript_bytes = std::fs::metadata(&st.transcript_path)
        .map(|m| m.len())
        .unwrap_or(0);
    let rotate_hint = rotate_needed(transcript_bytes, st.context_tokens);
    p.push_str(&format!(
        "上下文：{} tokens / 峰值 {} tokens（rotate 阈值 {}，transcript {} MiB / 阈值 {} MiB，block 计数 {}/{}，距上次进展 {} 轮{}）\n",
        st.context_tokens,
        st.context_peak_tokens,
        rotate_context_threshold().min(1_000_000_000),
        transcript_bytes / (1024 * 1024),
        ROTATE_BYTES / (1024 * 1024),
        st.consecutive_blocks,
        MAX_CONSECUTIVE_BLOCKS,
        st.turns_since_progress,
        if rotate_hint {
            "，已超阈值：先把当前任务做完并记录证据，再按 rotate 指引换新会话"
        } else {
            ""
        }
    ));
    if rotate_hint {
        p.push_str(&format!(
            "【上下文将满】先落证据/achieve 当前任务，然后运行 `vibe-goal rotate`\n\
（会写 `{}` 交接记录 + 归档旧 transcript，再用干净上下文重建会话，\n\
新会话第一步先 read handoff.md 接上；goal 不会丢）。若 rotate 被拒（有人连接/人工接管 hold）不要重试，继续当前任务，分离/交还自动后再 rotate。\n",
            session_rel_path_for(st, "", "handoff.md")
        ));
    }
    // 停滞感知：连续多轮没有新证据/进展 → 升级提示，避免原地打转或偷懒
    if st.turns_since_progress >= STALL_WARN_TURNS {
        p.push_str(&format!(
            "【停滞警告】已经连续 {} 轮没有新的证据/进展。不要再重复同样的尝试：\n\
- 重新读一遍当前任务的验收标准与已有证据，确认到底还缺什么；\n\
- 如果卡在同一个报错/设计问题上，换一种方案（查文档/读源码/写最小复现）；\n\
- 如果确实无法推进，用 `vibe-goal block \"原因\"` 说明，不要空转。\n",
            st.turns_since_progress
        ));
    }
    if st.turns_since_progress >= STALL_STRONG_TURNS {
        p.push_str(&format!(
            "【严重停滞】已连续 {} 轮无进展：本轮必须做出可验证的推进（改代码/跑命令/落证据），\
否则请 block 或缩小任务范围；不要只输出计划。\n",
            st.turns_since_progress
        ));
    }
    // 预算收尾提示：剩余轮次/时间不多时提醒先收尾交付
    if st.budget.turns_max > 0 {
        let left = st.budget.turns_max.saturating_sub(st.budget.turns_used);
        if left <= 3 {
            p.push_str(&format!(
                "【预算将尽】剩余 turns 仅 {left} 轮：优先把当前任务收尾（落证据/achieve），不要开新的大改动。\n"
            ));
        }
    }
    if let Some(line) = stop_advice_line(st, now) {
        p.push_str(&line);
    }
    p.push_str(
        "\n【全自动模式 · 完整推进】不要复述计划/询问/等确认，把当前任务做到可交付：\n\
调研（读代码/测试，不凭猜）→ 方案（改动点/边界）→ 实现（含错误处理与测试）→ 跑构建/测试 → 自审 → 交付。\n\
质量要求：不能只改一半就 achieve，「应该可以」不算验证；validate 必须真通过；证据要具体可复核（文件:行号/命令/输出，禁止 done/ok）；标准不合理用 `goal block` 说明。\n\
文档：长期产物入 `docs/<类别>/`（plans/audits/design/ops/guides/notes/archive）并更新 `docs/README.md` 索引，不放 `docs/` 根。\n\
【自审清单】（achieve 前逐项打勾，不要跳过）：\n\
- [ ] 逐条对照验收标准：每条能指出对应代码/文件:行号或命令输出，不能用「测试绿了」代替具体标准；\n\
- [ ] 回归检查：改动涉及的调用方/相邻功能/旧行为有没有被破坏（跑全量测试）；\n\
- [ ] 边界与错误处理：空输入/多候选/失败/超时/并发（按任务相关度）已覆盖并测过；\n\
- [ ] 没有遗留 TODO / 调试输出 / 未验证的「应该可以」；\n\
- [ ] 证据与标准一一对应，且每条都能让别人照着复核（文件:行号 / 命令 / 输出摘要）；\n\
- [ ] 文档产物按落盘约定归位（类别目录 + 索引），没有新文件平铺在 `docs/` 根。\n\
【省 token 规则】（token ≈ 往返次数 × 每轮上下文；cache_read 约占 96%、每往返均值约 89k tokens，先减往返再谈其它）：\n\
- 一轮内把互不依赖的查证/编辑批量发出（同一条消息里多个工具调用），不要一件事一次往返；\n\
- 禁止整文件 dump（不要 cat 整个大文件）：先 grep -n 定位，再 Read 局部或 head/tail；大输出只看尾部/关键行；\n\
- 同一文件不反复整篇读写；改完一次跑全量测试（不要边改边全量重跑）；\n\
- 不反复 Read 大图片/截图（每次进上下文都会反复付 cache_read）；优先用脚本断言 DOM/样式/文本；\n\
- 上下文超阈值（见下方上下文行）先落证据再 `vibe-goal rotate`；证据只写「文件:行号 + 命令 + 输出摘要」。\n\
收尾（Stop hook 自动带回下一轮，直到达成或预算耗尽）：\n\
1. 记证据尽量用 `<evidence criterion=\"N\" note=\"文件:行号/命令输出\"/>` 标签（Stop hook 自动写入，0 次 CLI 调用）或一条 `goal evidence --criterion 1 \"…\" --criterion 2 \"…\"` 批量记；\n\
2. 收尾用**一条 `vibe-goal finish`**（自动跑满 validate 轮数/自动补剩余阶段含 review 产物/achieve 推进下一任务）；也可分开 `goal phase next --all` → `goal achieve`；\n\
3. 无法推进：`vibe-goal block \"阻塞原因\"`；不要输出完成承诺，除非 status 已显示完成。\n",
    );
    p.push_str(LINK_RULE_SHORT);
    p.push('\n');
    p
}

// ---------------------------------------------------------------------------
// 子命令
// ---------------------------------------------------------------------------

/// 同项目防分裂检查：cwd 位于某项目子目录时，如果祖先目录已经有一份 goal state，
/// 直接在该祖先目录上操作（而不是在子目录再建第二套 `.vibe-anchor/goal/state.json`）。
/// 只向上爬到最近的「项目边界」（`.git`）为止：越过 `.git` 就是另一个项目（例如
/// 嵌套工作区 myaigchub/token-book 的父目录 myaigchub 也有一份 state），绝不能命中。
pub(crate) fn project_root_with_state(dir: &Path) -> Option<PathBuf> {
    let mut cur = dir.parent();
    while let Some(d) = cur {
        if has_goal_storage(d) {
            return Some(d.to_path_buf());
        }
        // 到达最近的 git 项目根（且没有自己的 state）：停止向上，不借用父项目 state。
        if d.join(".git").exists() {
            return None;
        }
        cur = d.parent();
    }
    None
}

/// 项目目录统一解析：dir 自己有 state → dir；否则在同项目边界内找最近祖先 state；
/// 都没有就返回 dir 自身（供 plan/new 建新 state）。
pub(crate) fn resolve_project_dir(dir: &Path) -> PathBuf {
    if has_goal_storage(dir) {
        return dir.to_path_buf();
    }
    project_root_with_state(dir).unwrap_or_else(|| dir.to_path_buf())
}

fn cmd_plan(dir: &Path, rest: &[String], force: bool) -> Result<i32, String> {
    if rest.is_empty() {
        return Err("用法：vibe-goal plan <目标描述>".into());
    }
    let mission = rest.join(" ");
    // 隔离防分裂：在子目录执行 goal plan 时，如果祖先目录已有本项目的 goal state，
    // 就用祖先目录（同项目唯一一套 state），不在子目录另建第二套。
    let resolved = resolve_project_dir(dir);
    let effective_dir = if resolved != dir && load_state(&resolved).is_some() {
        Some(resolved.clone())
    } else {
        None
    };
    let dir: &Path = resolved.as_path();
    if effective_dir.is_some() {
        println!(
            "检测到祖先目录已有本项目 goal state，使用项目根：{}",
            dir.display()
        );
    }
    if let Some(st) = load_state(dir) {
        if !force
            && matches!(
                st.lifecycle.as_str(),
                L_PURSUING | L_PAUSED | L_APPROVED | L_DRAFT
            )
            && st.lifecycle != L_DRAFT
        {
            return Err(format!(
                "已有进行中的 goal（{}，lifecycle={}）。用 --force 覆盖，或先 `vibe-goal abandon/clear`。",
                st.goal_id, st.lifecycle
            ));
        }
    }
    let now = now_secs();
    let slug: String = mission
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    let slug = if slug.is_empty() {
        format!("g{}", now)
    } else {
        slug.chars().take(24).collect()
    };
    let mut st = GoalState {
        version: 1,
        goal_id: format!(
            "{slug}-{}",
            &format!("{:x}", now)[..6.min(format!("{:x}", now).len())]
        ),
        mission,
        lifecycle: L_DRAFT.into(),
        cursor: String::new(),
        tasks: vec![],
        budget: Budget::default(),
        session_id: current_session_id(),
        created_at: now,
        started_at: None,
        ended_at: None,
        ended_reason: None,
        transcript_path: String::new(),
        transcript_offset: 0,
        history: vec![],
        stop_hook_driver: true,
        consecutive_blocks: 0,
        last_progress_at: 0,
        paused_by: String::new(),
        turns_since_progress: 0,
        recent_deliveries: vec![],
        handoff_pending: false,
        action_fail_count: 0,
        action_retry_after: 0,
        last_action_error: String::new(),
        tally_last_msg_id: String::new(),
        context_tokens: 0,
        context_peak_tokens: 0,
        deduped_records: 0,
        bound_tmux_session: String::new(),
        nudge_no_progress_count: 0,
        compact_prompt: true,
    };
    // 用户常在目标文本里直接写预算（「迭代 100 轮」「5m tokens」「4 小时」）：
    // 在这里一次性识别并写入 budget，start 不带参数时沿用，省掉再手动传参。
    let inferred = infer_budget_text(&st.mission);
    if inferred.any() {
        st.budget.turns_max = inferred.turns.unwrap_or(0);
        st.budget.tokens_max = inferred.tokens.unwrap_or(0);
        st.budget.minutes_max = inferred.minutes.unwrap_or(0);
        st.budget.origin = "prompt".into();
        push_history(
            &mut st,
            "budget-inferred",
            &format!("{}（来源：目标文本）", inferred.summary()),
        );
    }
    let m = st.mission.clone();
    push_history(&mut st, "plan-created", &m);
    save_state(dir, &st)?;
    println!("已创建 goal（draft）：{}", st.goal_id);
    println!("目标：{}", st.mission);
    if inferred.any() {
        println!(
            "从目标文本识别到预算：{}（start 不带参数时沿用；显式 --turns/--tokens/--minutes 会覆盖）",
            inferred.summary()
        );
    }
    println!(
        "下一步：用 `vibe-goal task-add` 添加任务，或本命令的规划流程会自动拆分；然后 `vibe-goal approve` 与 `vibe-goal start`。"
    );
    Ok(0)
}

fn cmd_task_add(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal，先 `vibe-goal plan <目标>`")?;
    if st.lifecycle != L_DRAFT && st.lifecycle != L_APPROVED {
        return Err(format!(
            "只能在 draft/approved 阶段添加任务（当前 {}）",
            st.lifecycle
        ));
    }
    let mut title = String::new();
    let mut desc = String::new();
    let mut criteria: Vec<String> = Vec::new();
    let mut validate = String::new();
    let mut rounds: u32 = 0;
    let mut id: Option<String> = None;
    let mut phases_arg: Vec<String> = Vec::new();
    let mut methodology = String::new();
    let mut kind = String::new();
    let mut risk = String::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--title" | "-t" => {
                i += 1;
                title = rest.get(i).cloned().unwrap_or_default();
            }
            "--desc" | "--description" => {
                i += 1;
                desc = rest.get(i).cloned().unwrap_or_default();
            }
            "--criteria" | "-c" => {
                i += 1;
                let raw = rest.get(i).cloned().unwrap_or_default();
                criteria = raw
                    .split(";;")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "--validate" | "-v" => {
                i += 1;
                validate = rest.get(i).cloned().unwrap_or_default();
            }
            "--min-validate-rounds" | "--rounds" => {
                i += 1;
                rounds = rest.get(i).and_then(|s| s.trim().parse().ok()).unwrap_or(0);
            }
            "--id" => {
                i += 1;
                id = rest.get(i).cloned();
            }
            "--phases" => {
                i += 1;
                let raw = rest.get(i).cloned().unwrap_or_default();
                phases_arg = raw
                    .split(";;")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "--methodology" | "--method" => {
                i += 1;
                methodology = rest.get(i).cloned().unwrap_or_default();
            }
            "--kind" | "--type" => {
                i += 1;
                kind = rest
                    .get(i)
                    .cloned()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
            }
            "--risk" => {
                i += 1;
                risk = rest
                    .get(i)
                    .cloned()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
            }
            other => {
                if title.is_empty() {
                    title = other.to_string();
                }
            }
        }
        i += 1;
    }
    if title.trim().is_empty() {
        return Err("task-add 需要 --title <标题>".into());
    }
    // 标准体检：没法判定的验收标准一律拒绝入库（否则后面「证据齐了」只是形式）。
    for (i, c) in criteria.iter().enumerate() {
        if let Err(e) = criteria_quality(c) {
            return Err(format!(
                "第 {} 条验收标准不合格：{e}\n（其余标准：{}）\n拒绝创建 {} 之前请先改写这条标准。",
                i + 1,
                if criteria.len() > 1 {
                    "同样会逐条体检"
                } else {
                    "本任务只有这一条"
                },
                id.as_deref().unwrap_or("该任务")
            ));
        }
    }
    let tid = id.unwrap_or_else(|| next_task_id(&st));
    if st.tasks.iter().any(|t| t.id == tid) {
        return Err(format!("任务 ID 已存在：{tid}"));
    }
    const KINDS: &[&str] = &[
        "feat", "fix", "refactor", "docs", "chore", "test", "perf", "security",
    ];
    const RISKS: &[&str] = &["low", "medium", "high"];
    if !kind.is_empty() && !KINDS.contains(&kind.as_str()) {
        return Err(format!("未知 kind `{kind}`；可用：{}", KINDS.join(" / ")));
    }
    if !risk.is_empty() && !RISKS.contains(&risk.as_str()) {
        return Err(format!("未知 risk `{risk}`；可用：{}", RISKS.join(" / ")));
    }
    let kind_eff = if kind.is_empty() {
        "feat".to_string()
    } else {
        kind.clone()
    };
    let risk_eff = if risk.is_empty() {
        "medium".to_string()
    } else {
        risk.clone()
    };
    // 分级建议（未显式给 methodology/phases 时按 gate 自动选模板）
    let tier_preview = {
        let probe = Task {
            kind: kind_eff.clone(),
            risk: risk_eff.clone(),
            ..Default::default()
        };
        gate_for(&probe)
    };
    if methodology.is_empty() && phases_arg.is_empty() && tier_preview == GateTier::Light {
        methodology = "light".into();
    }
    // 阶段序列：--phases 显式指定优先；否则按 --methodology 模板；都没有 → 无阶段（老行为）
    let mut phases_vec: Vec<Phase> = Vec::new();
    let phases_names: Vec<String> = if !phases_arg.is_empty() {
        if methodology.is_empty() {
            methodology = "custom".into();
        }
        phases_arg.clone()
    } else if !methodology.is_empty() {
        match methodology_phases(&methodology) {
            Some(v) => v.into_iter().map(String::from).collect(),
            None if methodology == "custom" => {
                return Err(
                    "--methodology custom 需要同时给 --phases \"a;;b;;c\" 指定阶段序列".into(),
                );
            }
            None => {
                return Err(format!(
                    "未知方法论 `{methodology}`；可用：{}（括号内为说明：{}）；或用 --phases \"a;;b;;c\" 自定义",
                    methodology_names().join(" / "),
                    methodology_names()
                        .iter()
                        .map(|n| format!("{n}:{}", methodology_desc(n)))
                        .collect::<Vec<_>>()
                        .join("; ")
                ));
            }
        }
    } else {
        Vec::new()
    };
    for (k, name) in phases_names.iter().enumerate() {
        phases_vec.push(Phase {
            name: name.clone(),
            status: if k == 0 {
                "active".into()
            } else {
                "pending".into()
            },
            note: String::new(),
            ts: now_secs(),
        });
    }
    st.tasks.push(Task {
        id: tid.clone(),
        title,
        description: desc,
        criteria,
        validate,
        status: "pending".into(),
        evidence: vec![],
        block_reason: String::new(),
        min_validate_rounds: rounds,
        validate_passes: 0,
        auto_achieved: false,
        phases: phases_vec.clone(),
        methodology: methodology.clone(),
        kind: kind_eff.clone(),
        risk: risk_eff.clone(),
        last_validate_error: String::new(),
        validate_fail_count: 0,
        validate_retry_after: 0,
        model_calls: 0,
        tool_calls: 0,
        context_sum_tokens: 0,
    });
    let no_criteria = st
        .tasks
        .last()
        .map(|t| t.criteria.is_empty())
        .unwrap_or(false);
    let no_validate = st
        .tasks
        .last()
        .map(|t| t.validate.is_empty())
        .unwrap_or(false);
    push_history(&mut st, "task-added", &tid);
    save_state(dir, &st)?;
    println!("已添加任务 {tid}（共 {} 个任务）", st.tasks.len());
    println!(
        "分级：kind={} risk={} → gate={}（validate 默认 {} 轮{}）",
        kind_eff,
        risk_eff,
        tier_preview.label(),
        tier_preview.default_validate_rounds(),
        if tier_preview == GateTier::Strict {
            "，全部阶段不可跳过"
        } else {
            ""
        }
    );
    if !phases_vec.is_empty() {
        println!(
            "阶段（{}）：{}",
            if methodology.is_empty() {
                "未命名"
            } else {
                &methodology
            },
            phases_vec
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(" → ")
        );
        let d = methodology_desc(&methodology);
        if !d.is_empty() {
            println!("方法论：{}", d);
        }
    }
    if no_criteria {
        println!(
            "⚠ 任务 {tid} 没有验收标准（--criteria）：achieve 时无法逐条核对，建议补上可验证的标准"
        );
    }
    if no_validate {
        println!("⚠ 任务 {tid} 没有 validate 命令：建议给一个真实的构建/测试命令（如 cargo test）");
    }
    Ok(0)
}

fn cmd_task_rm(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    let id = rest.first().ok_or("用法：vibe-goal task-rm <id>")?;
    let before = st.tasks.len();
    st.tasks.retain(|t| &t.id != id);
    if st.tasks.len() == before {
        return Err(format!("没有任务 {id}"));
    }
    save_state(dir, &st)?;
    println!("已删除任务 {id}");
    Ok(0)
}

fn cmd_approve(dir: &Path) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    if st.lifecycle != L_DRAFT {
        return Err(format!("当前不是 draft（{}）", st.lifecycle));
    }
    if st.tasks.is_empty() {
        return Err("还没有任务，先用 `vibe-goal task-add` 至少添加一个任务".into());
    }
    st.lifecycle = L_APPROVED.into();
    push_history(&mut st, "approved", "");
    save_state(dir, &st)?;
    println!("计划已批准（approved），共 {} 个任务。", st.tasks.len());
    Ok(0)
}

fn cmd_start(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal，先 `vibe-goal plan <目标>`")?;
    let mut turns: Option<u64> = None;
    let mut tokens: Option<u64> = None;
    let mut minutes: Option<u64> = None;
    let mut force = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--turns" | "--max-iter" => {
                i += 1;
                turns = Some(parse_amount(rest.get(i).map(String::as_str).unwrap_or(""))?);
            }
            "--tokens" | "--token-budget" => {
                i += 1;
                tokens = Some(parse_tokens(rest.get(i).map(String::as_str).unwrap_or(""))?);
            }
            "--minutes" | "--time-budget" => {
                i += 1;
                minutes = Some(parse_minutes(
                    rest.get(i).map(String::as_str).unwrap_or(""),
                )?);
            }
            "--force" => force = true,
            _ => {}
        }
        i += 1;
    }
    // 全自动：draft 自动 approve；其它状态需 --force 才重启
    if st.lifecycle == L_DRAFT {
        if st.tasks.is_empty() {
            return Err("没有任务，先用 `vibe-goal task-add` 添加".into());
        }
        st.lifecycle = L_APPROVED.into();
        push_history(&mut st, "auto-approved", "");
    } else if st.lifecycle == L_APPROVED || force {
        // ok
    } else {
        return Err(format!(
            "当前 lifecycle={}；用 --force 重新开始",
            st.lifecycle
        ));
    }
    if st.tasks.is_empty() {
        return Err("没有任务，先用 `vibe-goal task-add` 添加".into());
    }
    // 标准体检门禁：验收标准没法判定，后面所有「证据齐了」都是自欺欺人，直接拒绝开工。
    let bad_criteria = criteria_audit(&st);
    if !bad_criteria.is_empty() {
        let lines: Vec<String> = bad_criteria
            .iter()
            .map(|(id, n, c, why)| format!("  {id}#{n}「{}」——{why}", truncate_title(c, 60)))
            .collect();
        return Err(format!(
            "标准体检未通过（{} 条验收标准无法判定做到没做到），先修好再 start：\n{}\n\n改法：`vibe-goal task-rm <id>` 后重新 `task-add`，把标准写成数字阈值/文件:行号/命令与输出。",
            bad_criteria.len(),
            lines.join("\n")
        ));
    }
    // 目标覆盖门禁：目标里写明了 3 条要求、却只拆了 1 个任务承接，后面必然「交付了但没做到」。
    // 只拦「完全没有任务承接」的要求；已有任务但还没证据属于任务执行阶段的事，不在这里拦。
    let cov = mission_coverage(&st);
    let orphan: Vec<&MissionCoverage> = cov.iter().filter(|c| !c.covered()).collect();
    if !orphan.is_empty() {
        let list: Vec<String> = orphan
            .iter()
            .map(|c| format!("  「{}」", truncate_title(&c.segment, 70)))
            .collect();
        return Err(format!(
            "目标覆盖未通过（{} 条要求没有任何任务承接），先补齐任务再 start：\n{}\n\n改法：`vibe-goal task-add --title ... --criteria ...` 为每条要求各补一个任务（或用一条任务在描述里写清怎么承接它），再 start。",
            orphan.len(),
            list.join("\n")
        ));
    }
    let now = now_secs();
    // 预算优先级：显式 --turns/--tokens/--minutes > plan 时从目标文本识别出的预算 > 不设上限。
    // 沿用识别值时保留 origin=prompt，让 status/报告能说清这个上限是从提示词来的。
    let explicit = turns.is_some() || tokens.is_some() || minutes.is_some();
    if explicit {
        // 逐轴覆盖：只改用户显式给出的轴，未给出的轴仍沿用 plan 识别值。
        if let Some(v) = turns {
            st.budget.turns_max = v;
        }
        if let Some(v) = tokens {
            st.budget.tokens_max = v;
        }
        if let Some(v) = minutes {
            st.budget.minutes_max = v;
        }
        if st.budget.origin.is_empty() {
            st.budget.origin = "flag".into();
        }
    } else if st.budget.turns_max > 0 || st.budget.tokens_max > 0 || st.budget.minutes_max > 0 {
        let note = format!(
            "沿用计划预算（来源：{}）turns≤{} tokens≤{} minutes≤{}",
            if st.budget.origin.is_empty() {
                "plan"
            } else {
                st.budget.origin.as_str()
            },
            st.budget.turns_max,
            st.budget.tokens_max,
            st.budget.minutes_max
        );
        push_history(&mut st, "budget-inherited", &note);
    } else {
        st.budget.origin.clear();
    }
    st.budget.turns_used = 0;
    st.budget.tokens_used = 0;
    st.budget.started_at = now;
    st.budget.paused_total_secs = 0;
    st.budget.paused_at = 0;
    st.tally_last_msg_id.clear();
    st.context_tokens = 0;
    st.context_peak_tokens = 0;
    st.deduped_records = 0;
    st.nudge_no_progress_count = 0;
    if let Ok(tmux_name) = std::env::var("VIBE_ANCHOR_SESSION") {
        if !tmux_name.trim().is_empty() {
            st.bound_tmux_session = tmux_name;
        }
    }
    st.lifecycle = L_PURSUING.into();
    st.started_at = Some(now);
    st.ended_at = None;
    st.ended_reason = None;
    // 重置所有任务为 pending；阶段回到首阶段 active
    for t in &mut st.tasks {
        t.status = "pending".into();
        t.block_reason.clear();
        t.validate_passes = 0;
        t.validate_fail_count = 0;
        t.validate_retry_after = 0;
        t.last_validate_error.clear();
        if !t.phases.is_empty() {
            for (k, p) in t.phases.iter_mut().enumerate() {
                p.status = if k == 0 {
                    "active".into()
                } else {
                    "pending".into()
                };
                p.note.clear();
                p.ts = now;
            }
        }
    }
    if !advance_cursor(&mut st) {
        return Err("没有 pending 任务".into());
    }
    // 记录 transcript 起始偏移，便于只统计开始后的 token
    let sid = current_session_id();
    if st.session_id.is_empty() {
        st.session_id = sid.clone();
    }
    if let Some(tp) = transcript_path_for(dir, &st.session_id) {
        st.transcript_path = tp.to_string_lossy().to_string();
        if let Ok(meta) = std::fs::metadata(&tp) {
            st.transcript_offset = meta.len();
        }
    } else if let Some(tp) = newest_transcript_for(dir) {
        // 没有 session_id（如非交互 shell 里跑 goal start）：用该项目目录最新的 transcript，
        // 并从当前文件末尾开始计数——避免把 start 之前的对话 token 算进本次预算。
        st.transcript_path = tp.to_string_lossy().to_string();
        if let Ok(meta) = std::fs::metadata(&tp) {
            st.transcript_offset = meta.len();
        }
    }
    push_history(&mut st, "started", "");
    save_state(dir, &st)?;
    println!(
        "goal 已开始（pursuing）：cursor={}\n预算：turns≤{} tokens≤{} minutes≤{}\nStop hook 会自动驱动每一轮；状态随时看 `vibe-goal status`。",
        st.cursor, st.budget.turns_max, st.budget.tokens_max, st.budget.minutes_max
    );
    // 任务质量检查：没有验收标准/validate 的任务很难保证交付质量，启动时明确提示
    let weak: Vec<String> = st
        .tasks
        .iter()
        .filter(|t| t.criteria.is_empty() || t.validate.is_empty())
        .map(|t| {
            let mut miss = Vec::new();
            if t.criteria.is_empty() {
                miss.push("无 criteria");
            }
            if t.validate.is_empty() {
                miss.push("无 validate");
            }
            format!("{}（{}）", t.id, miss.join("、"))
        })
        .collect();
    if !weak.is_empty() {
        println!(
            "⚠ 任务质量检查：{} 缺少验收标准或 validate 命令，交付质量难以保证；建议 `goal task-rm` 后重新 `task-add` 补齐。",
            weak.join("；")
        );
    }
    let ctx_now = if st.transcript_path.is_empty() {
        None
    } else {
        current_context_from_transcript(Path::new(&st.transcript_path))
    };
    let ctx_line = start_context_warning(ctx_now, rotate_context_threshold().min(1_000_000_000));
    if !ctx_line.is_empty() {
        println!("{ctx_line}");
    }
    println!(
        "\n⚡ 立即开工：现在就开始当前任务 {}（调研→方案→实现→编译→测试→自审→交付），不要只复述计划、不要问用户。\n当前任务：{} — {}\n质量要求：完整实现并实际跑通构建/测试；证据写清文件/命令/真实输出（禁止 done/ok/完成 这类敷衍词）；有 validate 的任务 achieve 前必须 validate 通过。\n省 token：不反复读大截图/图片，大输出只看尾部，先 grep 再精读；上下文超过 {} tokens 先落证据再 `vibe-goal rotate`。",
        st.cursor,
        st.cursor,
        active_task_index(&st)
            .map(|i| st.tasks[i].title.clone())
            .unwrap_or_default(),
        rotate_context_threshold().min(1_000_000_000)
    );
    println!(
        "提示：若当前会话的 Stop hook 续跑上限默认值过低，请用 vibe-claude 启动的会话（启动脚本已设置 {}={}）。",
        BLOCK_CAP_ENV, DEFAULT_BLOCK_CAP
    );
    Ok(0)
}

/// 该项目目录在 ~/.claude/projects/<slug>/ 下最新的 transcript（按 mtime）。
/// start 时还没拿到 session_id 的情况下用它来定预算基线。
/// 纯函数：从 transcript 文件尾部读出「最近一次请求的上下文 token 数」
/// （最后一个带 message.usage 的 assistant 记录的 input+cache_creation+cache_read）。
/// 只读文件尾部 ~2MB（避免为 100MB 的 transcript 全量解析）；找不到返回 None。
pub fn current_context_from_transcript(path: &Path) -> Option<u64> {
    let data = std::fs::read(path).ok()?;
    let tail_start = data.len().saturating_sub(2 * 1024 * 1024);
    let slice = &data[tail_start..];
    let mut last: Option<u64> = None;
    for chunk in slice.split_inclusive(|b| *b == b'\n') {
        let complete = chunk.last() == Some(&b'\n');
        if !complete {
            break;
        }
        let line = String::from_utf8_lossy(chunk);
        if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
            if v.get("type").and_then(|x| x.as_str()) == Some("assistant") {
                if let Some(u) = v.get("message").and_then(|m| m.get("usage")) {
                    let ctx = context_tokens_of(u);
                    if ctx > 0 {
                        last = Some(ctx);
                    }
                }
            }
        }
    }
    last
}

/// 纯函数：goal start 时的上下文体检文案。
/// context 超 rotate 阈值 → 醒目告警并建议先 rotate/新开会话；否则显示当前值。
pub fn start_context_warning(context: Option<u64>, threshold: u64) -> String {
    match context {
        None => String::new(),
        Some(c) if c >= threshold => format!(
            "⚠ 上下文体检：当前会话上下文约 {c} tokens，已超 rotate 阈值 {threshold} tokens——每轮 cache_read 会按这么大上下文反复计费；建议先 `vibe-goal rotate`（写 handoff + 换干净会话）或新开会话再 start。"
        ),
        Some(c) => {
            format!("上下文体检：当前会话上下文约 {c} tokens（rotate 阈值 {threshold}），正常。")
        }
    }
}

fn newest_transcript_for(dir: &Path) -> Option<PathBuf> {
    let slug = dir.to_string_lossy().replace('/', "-");
    let pd = PathBuf::from(home_dir())
        .join(".claude")
        .join("projects")
        .join(slug);
    let rd = std::fs::read_dir(&pd).ok()?;
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().map(|x| x == "jsonl").unwrap_or(false) {
            if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                if best.as_ref().map(|(t, _)| m > *t).unwrap_or(true) {
                    best = Some((m, p));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

fn transcript_path_for(dir: &Path, session_id: &str) -> Option<PathBuf> {
    if session_id.is_empty() {
        return None;
    }
    let slug = dir.to_string_lossy().replace('/', "-");
    let p = PathBuf::from(home_dir())
        .join(".claude")
        .join("projects")
        .join(slug)
        .join(format!("{session_id}.jsonl"));
    if p.exists() { Some(p) } else { None }
}

/// 从证据文本里抽出可能的文件路径（`src/foo.rs`、`a/b.py`、`./x/y` 等）。
/// 只做启发式：含 `/` 且带扩展名（或前缀 ./）的 token；去掉首尾标点。
pub fn extract_paths(note: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in
        note.split(|c: char| c.is_whitespace() || "，。、；：！？（）()「」【】`\"'".contains(c))
    {
        // 先去掉包裹标点（保留开头的 ./ 与结尾的 .ext）
        let mut t = raw.trim_matches(|c: char| ",;!?()[]{}<>".contains(c));
        // 去掉行号后缀 `path:123` / `path:12-34`
        if let Some((head, tail)) = t.rsplit_once(':') {
            if !tail.is_empty()
                && tail.chars().all(|c| c.is_ascii_digit() || c == '-')
                && head.contains('/')
            {
                t = head;
            }
        }
        t = t.trim_end_matches(|c: char| ",.;:!?".contains(c));
        let t = t.strip_prefix("./").unwrap_or(t);
        if t.is_empty() || !t.contains('/') || t.starts_with("http") || t.contains("://") {
            continue;
        }
        let last = t.rsplit('/').next().unwrap_or("");
        let has_ext = last.contains('.') && !last.starts_with('.') && last.len() > 2;
        let all_digits = t
            .chars()
            .all(|c| c.is_ascii_digit() || c == '/' || c == ':');
        if has_ext && !all_digits && !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    }
    out
}

/// 证据锚点检查：note 里提到的文件路径若都不存在（且文本不长到像在引用历史路径），给警告。
/// 只警告不拒绝：容忍「规划/已删除/外部路径」类证据。
pub fn missing_anchors(note: &str, dir: &Path) -> Vec<String> {
    extract_paths(note)
        .into_iter()
        .filter(|p| {
            let abs = PathBuf::from(p);
            let rel = dir.join(p);
            !abs.exists() && !rel.exists()
        })
        .collect()
}

fn cmd_evidence(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    if st.lifecycle != L_PURSUING {
        return Err(format!(
            "goal 当前 lifecycle={}（不是 pursuing），不会记录证据。若刚被你接管过，先 `vibe-goal resume`。",
            st.lifecycle
        ));
    }
    // 解析证据组：每次出现 --criterion N 就开始新的一组；组内的位置参数拼成说明。
    // 兼容旧写法：`evidence --criterion 1 "说明"` 是只有一组的特例；`evidence "说明"`（无 criterion）也照旧。
    let mut groups: Vec<(usize, Vec<String>)> = Vec::new();
    let mut cur_crit: Option<usize> = None;
    let mut cur_notes: Vec<String> = Vec::new();
    // 结构化锚点（作用于下一组）：--file 路径 --line 行号
    let mut cur_file = String::new();
    let mut cur_line: Option<usize> = None;
    let mut pending: Vec<(usize, String, String, Option<usize>)> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--criterion" | "--c" => {
                if cur_crit.is_some() || !cur_notes.is_empty() {
                    pending.push((
                        cur_crit.unwrap_or(0),
                        std::mem::take(&mut cur_notes).join(" "),
                        std::mem::take(&mut cur_file),
                        cur_line.take(),
                    ));
                }
                i += 1;
                cur_crit = Some(
                    rest.get(i)
                        .and_then(|s| s.trim_start_matches('#').parse().ok())
                        .unwrap_or(0),
                );
            }
            "--file" | "--line" => {
                let key = rest[i].clone();
                i += 1;
                match rest.get(i) {
                    Some(v) if key == "--file" => cur_file = v.clone(),
                    Some(v) if key == "--line" => cur_line = v.trim().parse().ok(),
                    _ => {}
                }
            }
            other => cur_notes.push(other.to_string()),
        }
        i += 1;
    }
    if cur_crit.is_some() || !cur_notes.is_empty() || !cur_file.is_empty() {
        pending.push((
            cur_crit.unwrap_or(0),
            cur_notes.join(" "),
            cur_file,
            cur_line,
        ));
    }
    // 把结构化锚点拼进说明（与 <evidence file= line=> 标签同一套规则）
    for (criterion, note, file, line) in pending {
        let note = note.trim().to_string();
        // 显式 --file/--line 才做「文件/行号必须存在」的硬校验；
        // 说明里自己写的 `path:N` 由 validate_evidence_entry 的宽松规则处理（容忍历史/规划路径）
        if !file.is_empty() {
            check_anchor_ref(&file, line, dir)?;
        }
        let anchor = if file.is_empty() {
            String::new()
        } else if let Some(n) = line {
            format!("{file}:{n}")
        } else {
            file.clone()
        };
        let note = if anchor.is_empty() {
            note
        } else if note.is_empty() {
            anchor.clone()
        } else if note.contains(&anchor) {
            note
        } else {
            format!("{anchor} — {note}")
        };
        groups.push((criterion, vec![note]));
    }
    if groups.is_empty() {
        return Err("用法：vibe-goal evidence --criterion N \"证据说明\" [--file 路径 --line 行号]（可一次传多组）".into());
    }
    let idx = active_task_index(&st).ok_or("没有正在执行的任务")?;
    // 先全量校验（原子语义：任何一组不合格则一条都不写入）
    let mut prepared: Vec<(usize, String)> = Vec::new();
    for (criterion, parts) in &groups {
        let note = parts.join(" ").trim().to_string();
        if note.is_empty() {
            return Err(
                "用法：vibe-goal evidence --criterion N \"证据说明\"（每组必须带说明）".into(),
            );
        }
        if *criterion > st.tasks[idx].criteria.len() && !st.tasks[idx].criteria.is_empty() {
            return Err(format!(
                "criterion {} 超出范围（1..={}）",
                criterion,
                st.tasks[idx].criteria.len()
            ));
        }
        // 同一次调用里前面已准备好的组也要参与查重（避免批量传入重复证据）
        let mut probe_task = st.tasks[idx].clone();
        for (pc, pn) in &prepared {
            probe_task.evidence.push(Evidence {
                ts: now_secs(),
                criterion: *pc,
                note: pn.clone(),
                auto: false,
            });
        }
        validate_evidence_entry(&probe_task, *criterion, &note, dir)?;
        prepared.push((*criterion, note));
    }
    let tid = st.tasks[idx].id.clone();
    let now = now_secs();
    for (criterion, note) in &prepared {
        st.tasks[idx].evidence.push(Evidence {
            ts: now,
            criterion: *criterion,
            note: note.clone(),
            auto: false,
        });
        push_history(&mut st, "evidence", &format!("{tid} c{criterion}: {note}"));
        println!("已记录证据（{}，criterion {}）：{}", tid, criterion, note);
        let miss = missing_anchors(note, dir);
        if !miss.is_empty() {
            println!(
                "⚠ 证据里提到的文件路径不存在（{}）；如果写错了请用正确路径重新记一条，或确认是规划/已删除路径。",
                miss.join(", ")
            );
        }
    }
    mark_progress(&mut st);
    save_state(dir, &st)?;
    Ok(0)
}

/// 任务证据门槛（纯函数化便于测试）：对每条验收标准取到的证据逐条校验质量/锚点，
/// 并保证全任务内证据不重复、每个 criterion 都有至少一条有效证据。
pub fn task_evidence_errors(t: &Task, dir: &Path) -> Vec<String> {
    let mut errs = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for e in &t.evidence {
        if e.criterion == 0 {
            continue;
        }
        if let Err(msg) = evidence_quality(&e.note) {
            errs.push(format!("c{}: {}", e.criterion, msg));
        }
        let fp = evidence_fingerprint(&e.note);
        if !fp.is_empty() {
            if let Some(prev) = seen.get(&fp) {
                errs.push(format!(
                    "c{} 证据与 c{} 重复：{}",
                    e.criterion,
                    prev,
                    e.note.chars().take(50).collect::<String>()
                ));
            } else {
                seen.insert(fp, e.criterion);
            }
        }
    }
    if !t.criteria.is_empty() {
        for n in 1..=t.criteria.len() {
            let ok =
                t.evidence.iter().filter(|e| e.criterion == n).any(|e| {
                    evidence_quality(&e.note).is_ok() && evidence_has_anchor(&e.note, dir)
                });
            if !ok {
                errs.push(format!("c{n} 没有通过质量/锚点/去重校验的有效证据"));
            }
        }
    }
    errs
}

/// 单条标准与证据的对应关系（交付前质询的结论档位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Quorum {
    /// 对应：证据覆盖了这条标准要求的行为/产物/验证方式
    Corresponds,
    /// 部分对应：有一半关键词命中，但仍缺行为或验证方式
    Partial,
    /// 不对应：证据属于别的标准，或只验证了形式
    NotCorresponds,
}

impl Quorum {
    pub fn label(self) -> &'static str {
        match self {
            Quorum::Corresponds => "对应",
            Quorum::Partial => "部分对应",
            Quorum::NotCorresponds => "不对应",
        }
    }
}

/// 一条标准的质询结果。
#[derive(Debug, Clone)]
pub struct QuorumVerdict {
    pub criterion: usize,
    pub text: String,
    pub verdict: Quorum,
    /// 该标准下命中的证据摘要（最相关的一条）
    pub best_evidence: String,
    /// 不对应/部分对应时，明确说缺什么
    pub missing: Vec<String>,
}

/// 中文停用词与通用动词：判断「这条证据讲的是不是这条标准」时剥掉，免得「实现/新增/输出」这类
/// 到处都有的词把两条不相干的标准连起来。
const QUORUM_STOPWORDS: &[&str] = &[
    "的", "了", "是", "和", "与", "或", "并", "且", "在", "对", "把", "被", "让", "使得", "一个",
    "一条", "每条", "单条", "新增", "增加", "实现", "完成", "输出", "功能", "任务", "代码", "验收",
    "标准", "时", "时若", "若", "即", "会", "能", "要", "可", "以", "上", "个", "条", "行", "字",
    "次", "份", "种", "里", "中",
];

/// 标准里的「硬标识符」：ASCII 标识符（函数名/字段名/命令）、反引号或引号里的内容、
/// `路径`、`路径:行号`。这些是「这条标准在说什么」的证据——命中它们比命中中文二元组更能证明
/// 证据讲的就是这条标准，因此质询优先按它们判定。
pub fn quorum_identifiers(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |w: &str| {
        let t = w.trim().trim_matches(|c: char| ",;!?()[]{}<>".contains(c));
        if t.chars().count() >= 3 {
            let low = t.to_lowercase();
            if !out.contains(&low) {
                out.push(low);
            }
        }
    };
    // 反引号/「」/“” 里的整段内容：整体 + 其中的 ASCII 片段
    let mut rest = text;
    while let Some(i) = rest.find(['`', '「', '“']) {
        let q = rest[i..].chars().next().unwrap_or('`');
        let close = match q {
            '`' => '`',
            '「' => '」',
            _ => '”',
        };
        let after = &rest[i + q.len_utf8()..];
        match after.find(close) {
            Some(j) => {
                let inner = &after[..j];
                push(inner);
                for w in
                    inner.split(|c: char| c.is_whitespace() || ",，。、；：:()（）".contains(c))
                {
                    if w.chars().any(|c| c.is_ascii_alphanumeric()) {
                        push(w);
                    }
                }
                rest = &after[j + close.len_utf8()..];
            }
            None => break,
        }
    }
    // 裸 ASCII 标识符（>=5 字符，避免 status/goal 这类常用词主导判定）
    let mut buf = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '/' || c == ':' {
            buf.push(c);
        } else {
            if buf.chars().filter(|c| c.is_ascii_alphanumeric()).count() >= 5 {
                push(&buf);
            }
            buf.clear();
        }
    }
    if buf.chars().filter(|c| c.is_ascii_alphanumeric()).count() >= 5 {
        push(&buf);
    }
    out
}

/// 把一段文本切成「有意义的关键词」：中文按二元组（避免分词），英文/标识符按词。
/// 这样 `criteria_quality` 与证据里 `criteria_quality` 能对上，而「实现」「输出」这类空词被剥掉。
pub fn quorum_terms(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut ascii_buf = String::new();
    let flush = |buf: &mut String, out: &mut Vec<String>| {
        if buf.chars().count() >= 3 {
            let w = buf.to_lowercase();
            if !QUORUM_STOPWORDS.contains(&w.as_str()) && !out.contains(&w) {
                out.push(w);
            }
        }
        buf.clear();
    };
    let mut han_buf: Vec<char> = Vec::new();
    let flush_han = |buf: &mut Vec<char>, out: &mut Vec<String>| {
        let chars: Vec<char> = buf.clone();
        if chars.len() >= 2 {
            // 二元组 + 三元组（长词更容易唯一命中）
            for w in chars.windows(2) {
                let s: String = w.iter().collect();
                if !QUORUM_STOPWORDS.contains(&s.as_str()) && !out.contains(&s) {
                    out.push(s);
                }
            }
            for w in chars.windows(3) {
                let s: String = w.iter().collect();
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
        buf.clear();
    };
    for c in text.chars() {
        let is_ascii_word = c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':';
        if is_ascii_word {
            flush_han(&mut han_buf, &mut out);
            ascii_buf.push(c);
        } else if c.is_alphabetic() {
            // 中文/日文等
            flush(&mut ascii_buf, &mut out);
            han_buf.push(c);
        } else {
            flush(&mut ascii_buf, &mut out);
            flush_han(&mut han_buf, &mut out);
        }
    }
    flush(&mut ascii_buf, &mut out);
    flush_han(&mut han_buf, &mut out);
    out
}

/// 质询：对一条标准，看它下面挂的证据到底「对上了没有」。
/// 判定用关键词命中率（标准关键词有多少出现在证据里）+ 是否覆盖了验证锚点：
/// - 命中 ≥ 1/2 且证据可复核 → 对应；
/// - 命中 > 0 但不足 1/2，或命中够但证据只是描述（无锚点）→ 部分对应；
/// - 命中 0（证据讲的是别的事）→ 不对应。
pub fn quorum_verdict(t: &Task, criterion: usize, dir: &Path) -> QuorumVerdict {
    let text = t.criteria.get(criterion - 1).cloned().unwrap_or_default();
    let terms = quorum_terms(&text);
    let evs: Vec<&Evidence> = t
        .evidence
        .iter()
        .filter(|e| e.criterion == criterion)
        .collect();
    let mut missing: Vec<String> = Vec::new();
    if evs.is_empty() {
        return QuorumVerdict {
            criterion,
            text,
            verdict: Quorum::NotCorresponds,
            best_evidence: String::new(),
            missing: vec!["这条标准没有任何证据".into()],
        };
    }
    // 标准本身写得抽象（质询提炼不出关键词）时无法做「对得上」判断：
    // 只要求有可复核证据（质量/锚点门禁已单独把关），不硬判「不对应」——否则会把
    // 质量已经达标的交付误拦。可判定标准走下面的关键词比对。
    if terms.is_empty() {
        let ev = evs
            .iter()
            .find(|e| evidence_has_anchor(&e.note, dir))
            .copied()
            .unwrap_or(evs[0]);
        let anchored = evidence_has_anchor(&ev.note, dir);
        if !anchored {
            missing.push(
                "证据没有可复核锚点（文件:行号 或 命令+输出），只验证了「做了」没验证「做到」"
                    .into(),
            );
        }
        return QuorumVerdict {
            criterion,
            text,
            verdict: if anchored {
                Quorum::Corresponds
            } else {
                Quorum::Partial
            },
            best_evidence: ev.note.chars().take(120).collect(),
            missing,
        };
    }
    // 判定优先看「硬标识符」（函数名/命令/路径/引号内容）：标准里点了名的东西在证据里出现，
    // 才说明这条证据讲的就是这条标准；中文二元组只作辅助（它们太容易被长句稀释）。
    let ids = quorum_identifiers(&text);
    let mut best: Option<(f64, usize, &Evidence, usize)> = None; // (score, id_hit, ev, term_hit)
    for e in &evs {
        let low = e.note.to_lowercase();
        let id_hit = ids.iter().filter(|w| low.contains(&w.as_str())).count();
        let term_hit = terms.iter().filter(|w| low.contains(&w.as_str())).count();
        let id_ratio = if ids.is_empty() {
            0.0
        } else {
            id_hit as f64 / ids.len() as f64
        };
        let term_ratio = term_hit as f64 / terms.len() as f64;
        // 有标识符就以标识符命中率为主（占 8 成权重），否则退回中文词命中率
        let score = if ids.is_empty() {
            term_ratio
        } else {
            id_ratio * 0.8 + term_ratio * 0.2
        };
        if best.map(|(s, _, _, _)| score > s).unwrap_or(true) {
            best = Some((score, id_hit, e, term_hit));
        }
    }
    let (score, id_hit, best_ev, term_hit) = best.unwrap();
    let anchored = evidence_has_anchor(&best_ev.note, dir);
    let verdict = if ids.is_empty() {
        if score >= 0.5 && anchored {
            Quorum::Corresponds
        } else if score > 0.0 {
            Quorum::Partial
        } else {
            Quorum::NotCorresponds
        }
    } else if id_hit > 0 && (score >= 0.5 || id_hit >= 2) && anchored {
        Quorum::Corresponds
    } else if id_hit > 0 || term_hit > 0 {
        Quorum::Partial
    } else {
        Quorum::NotCorresponds
    };
    let ratio = score;
    let _ = ratio;
    if !anchored {
        missing.push(
            "证据没有可复核锚点（文件:行号 或 命令+输出），只验证了「做了」没验证「做到」".into(),
        );
    }
    if ratio < 0.5 {
        // 指出标准里哪些关键要求没在证据里出现
        let low = best_ev.note.to_lowercase();
        let lost: Vec<String> = terms
            .iter()
            .filter(|w| !low.contains(&w.as_str()) && w.chars().count() >= 3)
            .take(4)
            .cloned()
            .collect();
        if !lost.is_empty() {
            missing.push(format!("证据里没有体现标准要求的「{}」", lost.join("、")));
        }
    }
    if verdict == Quorum::NotCorresponds {
        let others: Vec<String> = t
            .evidence
            .iter()
            .filter(|e| e.criterion != criterion && !e.auto)
            .map(|e| format!("c{}", e.criterion))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if !others.is_empty() {
            missing.push(format!(
                "挂在这条标准下的证据讲的是别的事（现有证据属于 {}），先把属于本标准的证据补进来",
                others.join("/")
            ));
        }
    }
    QuorumVerdict {
        criterion,
        text,
        verdict,
        best_evidence: best_ev.note.chars().take(120).collect(),
        missing,
    }
}

/// 整个任务的质询结果（每条标准一条）。
pub fn quorum_audit(t: &Task, dir: &Path) -> Vec<QuorumVerdict> {
    (1..=t.criteria.len())
        .map(|n| quorum_verdict(t, n, dir))
        .collect()
}

/// 质询摘要一段话（verify/achieve/finish 共用同一措辞）。
pub fn quorum_summary_line(t: &Task, dir: &Path) -> String {
    if t.criteria.is_empty() {
        return "质询：该任务没有显式验收标准".to_string();
    }
    let vs = quorum_audit(t, dir);
    let cor = vs
        .iter()
        .filter(|v| v.verdict == Quorum::Corresponds)
        .count();
    let part = vs.iter().filter(|v| v.verdict == Quorum::Partial).count();
    let no = vs
        .iter()
        .filter(|v| v.verdict == Quorum::NotCorresponds)
        .count();
    let bad: Vec<String> = vs
        .iter()
        .filter(|v| v.verdict != Quorum::Corresponds)
        .map(|v| format!("#{}（{}）", v.criterion, v.verdict.label()))
        .collect();
    if no == 0 && part == 0 {
        return format!(
            "质询：{} 条标准全部「对应」（{} 条证据都落到本标准要求的行为与验证上）",
            vs.len(),
            t.evidence.len()
        );
    }
    format!(
        "质询：{} 条标准里 {} 条对应、{} 条部分对应、{} 条不对应（{}）——逐条补证据后才能交付",
        vs.len(),
        cor,
        part,
        no,
        bad.join("、")
    )
}

/// 质询的待办明细（review 文件顶部与 achieve/finish 报错共用）。
pub fn quorum_todos(t: &Task, dir: &Path) -> Vec<String> {
    quorum_audit(t, dir)
        .into_iter()
        .filter(|v| v.verdict != Quorum::Corresponds)
        .map(|v| {
            let why = if v.missing.is_empty() {
                String::new()
            } else {
                format!("：{}", v.missing.join("；"))
            };
            format!(
                "{}#{} {}——{}{why}",
                t.id,
                v.criterion,
                truncate_title(&v.text, 60),
                v.verdict.label()
            )
        })
        .collect()
}

/// 交付质量语义主题表：(组代表词, 同组别名)。
/// 纯关键词法会把「质检」「校验」这类近义改写判成没关系，这里补一层「组内命中即算谈到同一主题」，
/// 让目标覆盖检查看的是「有没有任务在管这件事」，而不是「用词是否一字不差」。
const MISSION_KEY_GROUPS: &[(&str, &[&str])] = &[
    ("质量", &["质量", "敷衍", "打折", "做到", "达标"]),
    ("验收", &["验收", "标准", "可判定", "可验证"]),
    ("证据", &["证据", "可复核", "可定位", "锚点", "行号"]),
    ("门禁", &["门禁", "拦截", "拒绝", "不放行", "硬性"]),
    (
        "空转",
        &["空转", "没落地", "未落地", "覆盖", "承接", "没有做到"],
    ),
    ("提示", &["提示", "续跑", "skill", "help", "文档"]),
    ("回放", &["回放", "历史 goal", "历史目标", "误伤", "回归"]),
    // 下面几组来自历史 goal 的真实误伤：中文语序一改（「公开前完成密钥审计并修复」对
    // 「审计并修复公开前的敏感信息」），字面关键词与三元组就对不上，只能按主题判。
    (
        "审计",
        &[
            "审计", "密钥", "凭据", "私钥", "内网", "敏感", "泄露", "扫描",
        ],
    ),
    (
        "发布",
        &[
            "发布",
            "release",
            "可见性",
            "public",
            "匿名",
            "公开",
            "上线",
        ],
    ),
    (
        "开源",
        &[
            "开源",
            "元数据",
            "topics",
            "license",
            "readme",
            "description",
        ],
    ),
    (
        "日志",
        &["日志", "记录", "轮转", "磁盘", "log", "archive", "查看"],
    ),
    // 「把首屏改成一屏一件事」和「把主张做成会动的数据可视化」是两件不同的活，
    // 合成一个「视觉」组会让只改了首屏的任务把数据可视化那条整条吞掉，所以按 首屏 / 动效 拆开。
    (
        "首屏",
        &[
            "首屏",
            "层级",
            "一句话",
            "主张",
            "突出",
            "重点",
            "标题",
            "副标题",
        ],
    ),
    (
        "动效",
        &[
            "动效",
            "动画",
            "可视化",
            "图形",
            "对比",
            "大字号",
            "传单",
            "截图",
            "视觉",
        ],
    ),
    ("预算", &["预算", "token", "轮次", "早停", "利用率"]),
];

/// 主题组的区分度权重：门禁/空转/回放这类词只在特定目标里出现，命中就说明真在管这件事；
/// 验收/证据/提示是几乎每个目标都会写的通用词，只能算半个；
/// 「质量」只有在整条要求只剩它一个主题时才计权（否则单独命中说明不了什么）。
pub fn mission_group_weight(group: &str, only_quality: bool) -> f64 {
    match group {
        "质量" if only_quality => 0.5,
        "质量" => 0.0,
        "门禁" | "空转" | "回放" | "审计" | "发布" | "开源" | "日志" | "首屏" | "动效" | "预算" => {
            1.0
        }
        _ => 0.5,
    }
}

/// 这条要求是不是「只有质量一个主题」——用来给通用的「质量」主题计权。
fn mission_only_quality(groups: &[&'static str]) -> bool {
    !groups.is_empty() && groups.iter().all(|g| *g == "质量")
}

/// 一段文本命中了哪些语义主题（返回组代表词）。
pub fn mission_key_groups(text: &str) -> Vec<&'static str> {
    let low = text.to_lowercase();
    let mut out: Vec<&'static str> = Vec::new();
    for (name, aliases) in MISSION_KEY_GROUPS {
        if aliases.iter().any(|a| low.contains(a)) && !out.contains(name) {
            out.push(*name);
        }
    }
    out
}

/// 这句话在提要求吗？要求动词（需要/必须/把/新增/拦截……）出现任意一个就算。
fn mission_has_ask_verb(low: &str) -> bool {
    [
        "需要", "必须", "应该", "要求", "把", "让", "提高", "降低", "新增", "增加", "移除", "删除",
        "支持", "记录", "拦截", "拒绝", "覆盖", "输出", "实现", "加严", "统一", "改成", "改为",
        "不能", "禁止", "允许", "保证", "确保", "识别", "避免", "区分", "提前", "收窄",
    ]
    .iter()
    .any(|w| low.contains(w))
}

/// 这句话是不是纯「预算/节奏」约束（迭代 N 轮、N tokens、N 小时/分钟/天）。
fn mission_is_budget_fragment(t: &str) -> bool {
    let low = t.to_lowercase();
    if low.contains("token") || low.contains("turns") || low.contains("预算") {
        return true;
    }
    let budget_unit = ["轮", "个小时", "小时", "分钟", "天", "迭代"];
    let has_num = t.chars().any(|c| c.is_ascii_digit());
    has_num && budget_unit.iter().any(|u| low.contains(u))
}

/// 一句话（片段）是不是「现状描述」而不是「要求」。
/// 顺序很关键：先判疑问句/前提/现状开头（这些即便带要求动词也不算），再看有没有要求动词，
/// 没有要求动词又带抱怨词的也当背景。
fn mission_segment_is_background(t: &str) -> bool {
    let low = t.to_lowercase();
    if low.ends_with('吗') || low.ends_with('呢') || low.ends_with('?') || low.ends_with('？') {
        return true;
    }
    // 「怎么判断什么时候停」「怎么做到不空转」是在描述要解决的问题，不是可承接的交付要求；
    // 真正的要求通常是它后面那句（「把这套方法论写进提示层」）。
    for w in ["怎么判断", "如何判断", "怎么做到", "如何做到", "怎么办"] {
        if low.contains(w) {
            return true;
        }
    }
    // 预算/时间约束（「迭代 100 轮」「5m tokens」「4 小时」）是推进节奏，不是交付要求：
    // 拆任务不可能为「4 小时」单独建一条，把它们当要求必然误判成「没有任务承接」。
    if mission_is_budget_fragment(t) && !mission_has_ask_verb(&low) {
        return true;
    }
    if low.starts_with("而不是") || low.starts_with("不是") {
        return true;
    }
    for w in [
        "感觉",
        "但是",
        "因为",
        "目前",
        "现在",
        "现状",
        "问题是",
        "以前",
        "之前",
    ] {
        if low.starts_with(w) {
            return true;
        }
    }
    if t.contains("对于") && t.contains("来说") {
        return true;
    }
    // 带「前提」的状语：「在效果不打折的前提下」是约束条件，后面常拼着真正的目标，
    // 只要它后面还有内容，就整句不许当要求（也不能当背景吃掉后面的主句）。
    if let Some((head, tail)) = t.split_once("前提") {
        if head.chars().count() >= 6 && !tail.trim().is_empty() {
            return mission_segment_is_background(&mission_segment_clean(tail));
        }
    }
    // 要求动词：出现任意一个就说明这句话在提要求
    if mission_has_ask_verb(&low) {
        return false;
    }
    // 没有要求动词、又带抱怨/现状词的，是背景（例如「最终交付经常敷衍、没做到…」）
    [
        "经常",
        "总是",
        "老是",
        "有点",
        "比较",
        "甚至",
        "不够",
        "实际上",
        "最终交付",
        "没做到",
    ]
    .iter()
    .any(|w| t.contains(w))
}

/// 句子冒号前的主旨部分（整句开头到第一个冒号/逗号），去过首尾噪声；没有分隔符就是整句。
fn mission_sentence_head(sentence: &str) -> String {
    let cut = sentence
        .find(|c: char| matches!(c, '：' | ':' | '，' | ',' | '、'))
        .map(|i| &sentence[..i])
        .unwrap_or(sentence);
    mission_segment_clean(cut)
}

/// 句子冒号前的主旨（「显著提高交付质量：…」中的「显著提高交付质量」）；没有冒号返回 None。
fn mission_segment_topic(sentence: &str) -> Option<String> {
    let (head, _tail) = sentence
        .split_once('：')
        .or_else(|| sentence.split_once(':'))?;
    let h = mission_segment_clean(head);
    if h.chars().count() < MIN_REQ_LEN {
        return None;
    }
    Some(h)
}

/// 短片段的长度下限：低于它说明只是词/碎片，不构成一条能单独承接的要求。
const MIN_REQ_LEN: usize = 6;

/// 片段是不是「泛泛的总起句」，而不是可承接的明确要求。
///
/// 「继续迭代完善 vibe-goal 的自动化迭代能力」「继续完善我们的工具」这类句子只交代方向、不交代交付物，
/// 拆任务时不可能为它单独建一条任务——而真正的要求在它后面的冒号列表里。
/// 判据很窄：以「继续/进一步」开头，且**没有**验收/证据/门禁/审计/发布/日志/视觉/预算这些
/// 主题（一旦带上主题就说明真在提可落地的要求，不能丢）。
fn mission_segment_is_vague(t: &str) -> bool {
    let low = t.to_lowercase();
    let starts = low.starts_with("继续") || low.starts_with("进一步");
    if !starts {
        return false;
    }
    if t.contains('：') || t.contains(':') {
        return false;
    }
    let groups = mission_key_groups(t);
    let concrete = [
        "验收", "证据", "门禁", "审计", "发布", "开源", "日志", "首屏", "动效", "预算", "空转",
        "回放",
    ];
    !groups.iter().any(|g| concrete.contains(g))
}

/// 去掉片段首尾的空白/括号/引号/序号残留。
fn mission_segment_clean(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c: char| {
            c.is_whitespace()
                || "，,：:（）()「」『』\"'、-—".contains(c)
                || c.is_ascii_digit()
                || c == '.'
        })
        .trim()
        .to_string()
}

/// 目标覆盖：把 mission 切成「要求片段」，看每个片段有没有任务承接。
/// 切法分两层：
/// 1) 第一层按分号/句号/问号/感叹号/换行切句，再按「数字+./、/)/）」的序号切；
/// 2) 句子超过 40 字（一句话里塞了多条要求，常见于中文长句）时，第二层按冒号/逗号/顿号切子要求；
///    两层之间把过短的碎片并回前一句，避免把「A、B 两件事」切碎；
/// 3) 丢掉过短片段与背景/现状描述（「目前经常……」「感觉……」「……的前提下」这类不是要求）。
pub fn mission_segments(mission: &str) -> Vec<String> {
    const MIN_LEN: usize = 6;
    const LONG_LEN: usize = 40;

    fn split_chars<F: Fn(char) -> bool>(s: &str, is_sep: F) -> Vec<String> {
        let mut out = Vec::new();
        let mut buf = String::new();
        for c in s.chars() {
            if is_sep(c) {
                out.push(std::mem::take(&mut buf));
            } else {
                buf.push(c);
            }
        }
        out.push(buf);
        out
    }

    // 序号：`1. xxx` / `1、xxx` / `（1）xxx` —— 数字后紧跟的分隔符才算
    fn split_ordinal(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut buf = String::new();
        let mut prev_digit = false;
        for c in s.chars() {
            let is_ord_sep = matches!(c, '.' | '、' | ')' | '）');
            if prev_digit && is_ord_sep {
                out.push(std::mem::take(&mut buf));
                prev_digit = false;
                continue;
            }
            prev_digit = c.is_ascii_digit();
            buf.push(c);
        }
        out.push(buf);
        out
    }

    let mut out: Vec<String> = Vec::new();
    let add = |raw: String, out: &mut Vec<String>| {
        let t = mission_segment_clean(&raw);
        let n = t.chars().count();
        if n < MIN_LEN || mission_segment_is_background(&t) || mission_segment_is_vague(&t) {
            return;
        }
        if !out.iter().any(|x: &String| x == &t) {
            out.push(t);
        }
    };

    for sentence in split_chars(mission, |c| {
        matches!(c, '。' | '；' | ';' | '！' | '!' | '\n' | '？' | '?')
    }) {
        let long = sentence.trim().chars().count() > LONG_LEN;
        let parts: Vec<String> = if long {
            let mut v = Vec::new();
            // 先按序号切；再在每个序号段里按冒号/逗号/顿号切子句，短碎片与状语从句并进后一句。
            for ord in split_ordinal(&sentence) {
                let mut acc = String::new();
                for clause in split_chars(&ord, |c| matches!(c, '：' | ':' | '，' | ',' | '、'))
                {
                    // 冒号前的那句在主句处已经单独成条，重复切开会让「主旨句」在下一轮拼接时黏到做法句上，
                    // 变成一条既不是主旨、也不是做法的怪物片段；与整句开头相同的首子句直接跳过。
                    if mission_sentence_head(&sentence) == mission_segment_clean(&clause) {
                        continue;
                    }
                    if acc.is_empty() {
                        acc = clause;
                        continue;
                    }
                    let acc_t = mission_segment_clean(&acc);
                    if acc_t.chars().count() < MIN_LEN || mission_segment_is_background(&acc_t) {
                        // 状语从句/过短碎片不是独立要求：并进后面的子句一起判（空格分隔，主句仍可单独判定）
                        acc.push(' ');
                        acc.push_str(&clause);
                    } else {
                        v.push(std::mem::take(&mut acc));
                        acc = clause;
                    }
                }
                if !acc.trim().is_empty() {
                    v.push(acc);
                }
            }
            v
        } else {
            split_ordinal(&sentence)
        };
        for p in parts {
            // 序号/子句切出来的都是候选要求边界，互相补充但各自单独判定：
            // 不以整句为额外一条，否则报告里会多出一条和子要求重复的「要求」。
            add(p, &mut out);
        }
    }
    out
}

/// 一条要求的覆盖情况。
#[derive(Debug, Clone)]
pub struct MissionCoverage {
    pub segment: String,
    /// 承接这条要求的任务 ID（空 = 没有任务承接）
    pub tasks: Vec<String>,
    /// 承接任务里有多少条证据支撑（0 = 有任务但没证据）
    pub evidence_count: usize,
}

impl MissionCoverage {
    pub fn covered(&self) -> bool {
        !self.tasks.is_empty()
    }
}

/// 一个要求片段的关键词：标识符优先，其次中文三元组（比二元组更能区分要求）。
pub fn mission_keywords(seg: &str) -> (Vec<String>, Vec<String>) {
    let ids = quorum_identifiers(seg);
    let mut kws: Vec<String> = ids.clone();
    for w in quorum_terms(seg) {
        if w.chars().count() >= 3 && !kws.contains(&w) {
            kws.push(w);
        }
    }
    (ids, kws)
}

/// 一个任务（标题+描述+验收标准+全部证据）的文本，小写。
fn task_haystack(t: &Task) -> String {
    let mut hay = format!("{} {} {}", t.title, t.description, t.criteria.join(" ")).to_lowercase();
    for e in &t.evidence {
        hay.push(' ');
        hay.push_str(&e.note.to_lowercase());
    }
    hay
}

/// 这条要求被该任务承接吗？
///
/// 判定看的是「任务自己宣称在做什么」——标题 + 描述。验收标准与全部证据只在最后兜底，
/// 否则任何写了「cargo test 输出 3 passed」的任务都会承接任何带「命令/输出」字样的要求。
/// 四条通道，命中任意一条就算这个任务在管这件事：
/// 1) 硬标识符（函数名、`src/x.rs:12`、命令）出现在标题/描述里；
/// 2) 标题/描述的实词命中一半以上；
/// 3) 语义主题足够覆盖：要求只落在一个主题上时命中它就够，落在多个主题上时至少要过半数——
///    复合要求（审计 + 发布 + 开源）不能被只沾一点边的任务整条吞下；
/// 4) 标题描述没苗头时，才退到「正文（标准 + 证据）命中一半以上」。
pub fn mission_task_covers_from(
    task: &Task,
    _req: &str,
    child: Option<&str>,
    ids: &[String],
    kws: &[String],
    groups: &[&'static str],
) -> bool {
    let head = format!("{} {}", task.title, task.description).to_lowercase();
    let full = task_haystack(task);
    let ratio = |hay: &str| {
        if kws.is_empty() {
            0.0
        } else {
            kws.iter().filter(|w| hay.contains(w.as_str())).count() as f64 / kws.len() as f64
        }
    };
    let only_q = mission_only_quality(groups);
    let weight_sum =
        |gs: &[&'static str]| -> f64 { gs.iter().map(|g| mission_group_weight(*g, only_q)).sum() };
    // 主题覆盖：任务标题描述命中了的主题权重 / 要求自身的主题权重
    let group_ok = |gs: &[&'static str]| -> bool {
        if gs.is_empty() {
            return false;
        }
        let total = weight_sum(gs);
        if total <= 0.0 {
            return false;
        }
        let hit: f64 = mission_key_groups(&head)
            .into_iter()
            .filter(|g| gs.contains(g))
            .map(|g| mission_group_weight(g, only_q))
            .sum();
        // 严格过半：正好一半时（只命中「证据」或只命中「门禁」）不算承接，
        // 否则「交付前质询证据与标准是否对得上」会被只写了标准的任务吞掉。
        hit > 0.0 && hit * 2.0 > total
    };

    // 1) 硬标识符出现在标题/描述里 → 强承接
    if ids.iter().any(|w| head.contains(w.as_str())) {
        return true;
    }
    // 2) 标题/描述实词命中一半以上
    if ratio(&head) >= 0.5 {
        return true;
    }
    // 3) 语义主题覆盖要求，且子要求也能被同一个任务照顾到（复合要求里的一次点名不够）
    if group_ok(groups) {
        if let Some(c) = child {
            let cg = mission_key_groups(c);
            if !cg.is_empty() && !group_ok(&cg) {
                // 子要求是另一个主题，这个任务没管它——继续看别的任务
            } else {
                let (cids, ckws) = mission_keywords(c);
                if !ckws.is_empty() && ratio_for(&head, &ckws, &cids) < 0.34 {
                    // 子要求的关键词在标题里几乎不出现：说明这个任务只是沾了父句的主题
                } else {
                    return true;
                }
            }
        } else {
            return true;
        }
    }
    // 4) 标题描述没苗头时，才看正文（标准 + 证据）
    ratio(&full) >= 0.5
}

/// 关键词在标题里的命中率（标题已小写），标识符出现在标题里直接拉满。
fn ratio_for(head: &str, kws: &[String], ids: &[String]) -> f64 {
    if ids.iter().any(|w| head.contains(w.as_str())) {
        return 1.0;
    }
    if kws.is_empty() {
        return 0.0;
    }
    kws.iter().filter(|w| head.contains(w.as_str())).count() as f64 / kws.len() as f64
}

/// 兼容入口：不带子要求上下文时只按父句判。**
pub fn mission_task_covers(
    task: &Task,
    ids: &[String],
    kws: &[String],
    groups: &[&'static str],
) -> bool {
    mission_task_covers_from(task, "", None, ids, kws, groups)
}

/// 一条 requirement 句子里切出的子要求。只有长句（>40 字，一句话塞了多条要求）才细切，
/// 短句整句作为一条要求——否则「验收标准可判定，笼统条目拒绝」会被拆成两条各算一次覆盖。
pub fn mission_segment_parts(seg: &str) -> Vec<String> {
    if seg.trim().chars().count() <= 40 {
        let t = mission_segment_clean(seg);
        return if t.is_empty() { vec![] } else { vec![t] };
    }
    let mut out: Vec<String> = Vec::new();
    let mut acc = String::new();
    // 与整句开头相同的首子句（冒号前的主旨）跳过：它在父句层面已经单独成条。
    let sentence_head = mission_sentence_head(seg);
    let mut first = true;
    for p in {
        let mut v = Vec::new();
        let mut buf = String::new();
        for c in seg.chars() {
            if matches!(c, '：' | ':' | '，' | ',' | '、') {
                v.push(std::mem::take(&mut buf));
            } else {
                buf.push(c);
            }
        }
        v.push(buf);
        v
    } {
        let t = mission_segment_clean(&p);
        if first {
            first = false;
            if t == sentence_head {
                continue;
            }
        }
        if t.chars().count() < 6 {
            if acc.is_empty() {
                acc = t;
            } else {
                acc.push(' ');
                acc.push_str(&t);
            }
            continue;
        }
        if !acc.is_empty() {
            out.push(format!("{acc} {t}"));
            acc.clear();
        } else {
            out.push(t);
        }
    }
    if !acc.is_empty() {
        out.push(acc);
    }
    if out.is_empty() || out.iter().all(|x| x.chars().count() < 6) {
        let t = mission_segment_clean(seg);
        if !t.is_empty() {
            return vec![t];
        }
    }
    out.retain(|x| x.chars().count() >= 6);
    out
}

/// 在任务标题+描述+验收标准+证据里做关键词覆盖，找出哪些要求没有人承接。
///
/// 结构：目标 → 句子（按句号/分号/问号切）→ 子要求（长句再按冒号/逗号/顿号切）。
/// 每条子要求判定时同时看两样东西：它自己的关键词，和它所在句子的「主旨」——
/// 「把交付质量变成可验收的机制：A、B、C」里的「B：证据要可复核」如果单独看，
/// 会漏掉「机制」这层主旨，任务写的是「交付质量门禁」反而对不上，把做完了的目标判成空转。
/// 主旨本身也作为一条要求单列（它常常是整段目标真正的定性要求），但主旨的承接判定会考虑子句。
pub fn mission_coverage(st: &GoalState) -> Vec<MissionCoverage> {
    let mut out: Vec<MissionCoverage> = Vec::new();
    for seg in mission_segments(&st.mission) {
        let topic = mission_segment_topic(&seg);
        let subs = mission_segment_parts(&seg);
        if subs.is_empty() {
            if let Some(t) = &topic {
                out.push(coverage_of_requirement(st, t, None));
            }
            continue;
        }
        // 主旨与子句合起来的整句关键词：判定子要求时作为父级上下文
        let seg_ids_kws = mission_keywords(&seg);
        let seg_groups = mission_key_groups(&seg);
        for sub in &subs {
            let (ids, kws) = mission_keywords(sub);
            let groups = mission_key_groups(sub);
            let mut combined_kws = kws.clone();
            for w in &seg_ids_kws.1 {
                if !combined_kws.contains(w) {
                    combined_kws.push(w.clone());
                }
            }
            let mut combined_ids = ids.clone();
            for w in &seg_ids_kws.0 {
                if !combined_ids.contains(w) {
                    combined_ids.push(w.clone());
                }
            }
            let mut combined_groups = groups.clone();
            for g in &seg_groups {
                if !combined_groups.contains(g) {
                    combined_groups.push(g);
                }
            }
            if combined_kws.is_empty() && combined_groups.is_empty() {
                continue;
            }
            let own_ok = if kws.is_empty() && groups.is_empty() {
                true
            } else {
                st.tasks
                    .iter()
                    .any(|t| mission_task_covers_from(t, sub, None, &ids, &kws, &groups))
            };
            let parent_ok = st.tasks.iter().any(|t| {
                mission_task_covers_from(
                    t,
                    &seg,
                    Some(sub),
                    &combined_ids,
                    &combined_kws,
                    &combined_groups,
                )
            });
            if !own_ok && !parent_ok {
                out.push(coverage_of_requirement(st, sub, None));
                continue;
            }
            // 有任务承接：记下到底哪些任务（优先用精准命中的，没有就记父级命中的）
            let mut hit: Vec<String> = Vec::new();
            let mut ev = 0usize;
            for t in &st.tasks {
                let ok = mission_task_covers_from(t, sub, None, &ids, &kws, &groups)
                    || mission_task_covers_from(
                        t,
                        &seg,
                        Some(sub),
                        &combined_ids,
                        &combined_kws,
                        &combined_groups,
                    );
                if ok {
                    hit.push(t.id.clone());
                    ev += t
                        .evidence
                        .iter()
                        .filter(|e| {
                            let en = e.note.to_lowercase();
                            combined_kws.iter().any(|w| en.contains(w.as_str()))
                        })
                        .count();
                }
            }
            out.push(MissionCoverage {
                segment: sub.clone(),
                tasks: hit,
                evidence_count: ev,
            });
        }
        if let Some(t) = &topic {
            // 主旨句：整段（主旨 + 做法）任意任务能被承接就算有主责，避免主旨与做法拆开各判一半
            let mut cov = coverage_of_requirement(st, t, None);
            if !cov.covered() {
                cov = coverage_of_requirement_with_context(st, &seg, t);
            }
            out.push(cov);
        }
    }
    out
}

/// 一条要求单独判覆盖。
fn coverage_of_requirement(st: &GoalState, req: &str, child: Option<&str>) -> MissionCoverage {
    let (ids, kws) = mission_keywords(req);
    let groups = mission_key_groups(req);
    let mut tasks: Vec<String> = Vec::new();
    let mut ev_count = 0usize;
    for t in &st.tasks {
        if mission_task_covers_from(t, req, child, &ids, &kws, &groups) {
            tasks.push(t.id.clone());
            ev_count += t
                .evidence
                .iter()
                .filter(|e| {
                    let en = e.note.to_lowercase();
                    kws.iter().any(|w| en.contains(w.as_str()))
                })
                .count();
        }
    }
    MissionCoverage {
        segment: req.to_string(),
        tasks,
        evidence_count: ev_count,
    }
}

/// 主旨句在「整句上下文」下判覆盖：用整句（主旨 + 做法）的关键词去匹配任务，
/// 这样「把交付质量变成可验收的机制：A、B、C」不会因为任务只写了做法而判主旨没人管。
fn coverage_of_requirement_with_context(st: &GoalState, whole: &str, req: &str) -> MissionCoverage {
    let (ids, kws) = mission_keywords(whole);
    let groups = mission_key_groups(whole);
    let mut tasks: Vec<String> = Vec::new();
    let mut ev_count = 0usize;
    for t in &st.tasks {
        if mission_task_covers_from(t, whole, Some(req), &ids, &kws, &groups) {
            tasks.push(t.id.clone());
            ev_count += t
                .evidence
                .iter()
                .filter(|e| {
                    let en = e.note.to_lowercase();
                    kws.iter().any(|w| en.contains(w.as_str()))
                })
                .count();
        }
    }
    MissionCoverage {
        segment: req.to_string(),
        tasks,
        evidence_count: ev_count,
    }
}

/// 目标覆盖一句话（报告结论、verify、start 门禁共用同一措辞）。
pub fn mission_coverage_line(st: &GoalState) -> String {
    let cov = mission_coverage(st);
    if cov.is_empty() {
        return "目标覆盖：目标文本里没有可识别的明确要求（按句号/分号切分后都是背景描述），跳过覆盖检查".into();
    }
    let missing: Vec<&MissionCoverage> = cov.iter().filter(|c| !c.covered()).collect();
    if missing.is_empty() {
        let with_ev = cov.iter().filter(|c| c.evidence_count > 0).count();
        if with_ev == cov.len() {
            return format!(
                "目标覆盖：{} 条要求全部有任务承接，且都有证据支撑",
                cov.len()
            );
        }
        return format!(
            "目标覆盖：{} 条要求全部有任务承接，其中 {} 条已有证据支撑、其余待补证据",
            cov.len(),
            with_ev
        );
    }
    let list: Vec<String> = missing
        .iter()
        .map(|c| format!("「{}」——没有任务承接", truncate_title(&c.segment, 50)))
        .collect();
    format!(
        "目标覆盖：{} 条要求里 {} 条没有任务承接：{}",
        cov.len(),
        missing.len(),
        list.join("；")
    )
}

/// achieve / finish 共用的交付前质询门禁：Ok(()) 放行，Err(原因) 拒绝并列出「哪条标准、缺什么」。
/// 拒绝路径与放行路径都由 `quorum_gate_blocks_and_allows` 用例覆盖。
pub fn quorum_gate(t: &Task, dir: &Path, stage: &str) -> Result<(), String> {
    let todos = quorum_todos(t, dir);
    if todos.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{stage}：交付前质询未过（证据与标准对不上），任务 {} 不能完成：\n{}\n\n改法：`vibe-goal evidence --criterion N \"文件:行号 + 命令输出\"` 补一条真正验证这条标准的证据（讲清这条标准要求的行为是怎么做到、怎么验证的），再重试。",
        t.id,
        todos.join("\n")
    ))
}

fn task_achieved(st: &mut GoalState, idx: usize) -> bool {
    let t = &mut st.tasks[idx];
    t.auto_achieved = false;
    // 分级门控（strict）：有 regression 阶段时必须真的写过回归测试（阶段已 passed 且 note 非空），
    // 同时 strict 不允许用 skipped 糊弄任何阶段。
    if gate_for(t) == GateTier::Strict {
        if let Some(p) = t.phases.iter().find(|p| p.name == "regression") {
            if p.status_eff() != "passed" {
                return false;
            }
        }
        if t.phases.iter().any(|p| p.status_eff() == "skipped") {
            return false;
        }
    }
    // 验收门槛：有明确验收标准时，每条标准都必须有对应证据（criterion 1..=n）
    if !t.criteria.is_empty() {
        let covered = covered_criteria(t);
        let all: BTreeSet<usize> = (1..=t.criteria.len()).collect();
        if !all.is_subset(&covered) {
            return false;
        }
    }
    if t.evidence.is_empty() && !t.criteria.is_empty() {
        return false;
    }
    t.status = "achieved".into();
    t.block_reason.clear();
    true
}

fn cmd_achieve(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    sync_transcript_tokens(&mut st);
    let idx = if let Some(id) = arg_value(rest, "--task") {
        st.tasks
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| format!("没有任务 {id}"))?
    } else {
        active_task_index(&st).ok_or("没有正在执行的任务")?
    };
    // 质量门禁：有 validate 命令时，achieve 前同步跑一遍；失败直接拒绝。
    // （Stop hook 每轮也会跑，但 agent 手动 achieve 时不能绕过「测试是绿的」这一关）
    let validate = st.tasks[idx].validate.clone();
    if !validate.is_empty() {
        let (outcome, summary) = apply_validate_run(&mut st.tasks[idx], dir, &validate, now_secs());
        let passes = st.tasks[idx].validate_passes;
        let tid = st.tasks[idx].id.clone();
        match outcome {
            "recorded-c1" => push_history(
                &mut st,
                "validate-passed",
                &format!("{tid}（连续 {passes} 轮）自动记 c1：{summary}"),
            ),
            "failed" => {
                push_history(&mut st, "validate-failed", &format!("{tid}: {summary}"));
                let fc = st.tasks[idx].validate_fail_count;
                let backoff = validate_backoff_remaining(&st.tasks[idx], now_secs());
                save_state(dir, &st)?;
                return Err(format!(
                    "任务 {tid} 不能标记完成：validate（`{validate}`）未通过（连续失败 {fc} 次，hook 自动重试退避剩余 {backoff}s）。先修到它通过再 achieve。输出：{summary}"
                ));
            }
            _ => {}
        }
        save_state(dir, &st)?;
    }
    // validate 轮数门禁：有 validate 的任务，必须在 validate 连续通过 min_validate_rounds 轮后，
    // 才允许人工 achieve（避免「跑一次就点完成」绕过「连续 N 轮」的防抖；validate_passes 会随失败清零）。
    if let Some(msg) = validate_rounds_gate(&st.tasks[idx]) {
        let tid = st.tasks[idx].id.clone();
        save_state(dir, &st)?;
        return Err(format!("任务 {tid} 不能标记完成：{msg}"));
    }
    // 阶段门控：有 phases 的任务必须全部 passed/skipped 才能 achieve
    if !phases_done(&st.tasks[idx]) {
        let t = &st.tasks[idx];
        let cur = current_phase_index(t)
            .map(|i| t.phases[i].name.clone())
            .unwrap_or_default();
        return Err(format!(
            "任务 {} 不能标记完成：阶段还没走完（{}）。当前阶段：{} — {}；完成后 `vibe-goal phase next`。",
            t.id,
            render_phases_line(t),
            cur,
            phase_requirement(&cur)
        ));
    }
    let ev_errs = task_evidence_errors(&st.tasks[idx], dir);
    if !ev_errs.is_empty() {
        let tid = st.tasks[idx].id.clone();
        save_state(dir, &st)?;
        return Err(format!(
            "任务 {tid} 的证据未通过质量/去重门禁：{}",
            ev_errs.join("；")
        ));
    }
    // 交付前质询：「有证据」不等于「证据对得上这条标准」，存在不对应就拒绝完成
    if let Err(msg) = quorum_gate(&st.tasks[idx], dir, "achieve") {
        save_state(dir, &st)?;
        return Err(msg);
    }
    if !task_achieved(&mut st, idx) {
        let t = &st.tasks[idx];
        let missing: Vec<String> = t
            .criteria
            .iter()
            .enumerate()
            .filter(|(i, _)| !t.evidence.iter().any(|e| e.criterion == i + 1))
            .map(|(i, c)| format!("#{} {}", i + 1, c))
            .collect();
        let vnote = if !t.validate.is_empty() && t.validate_passes < t.min_validate_rounds_eff() {
            format!(
                "\n另外 validate（`{}`）只连续通过 {}/{} 轮：先跑通并保住它（每轮 Stop hook 会自动执行一次）。",
                t.validate,
                t.validate_passes,
                t.min_validate_rounds_eff()
            )
        } else {
            String::new()
        };
        let strict_note = if gate_for(t) == GateTier::Strict
            && (t.phases.iter().any(|p| p.status_eff() == "skipped")
                || t.phases
                    .iter()
                    .any(|p| p.name == "regression" && p.status_eff() != "passed"))
        {
            "\n另外该任务处于 strict 门控（kind/risk）：所有阶段必须真正 passed、不许 skipped，regression 阶段必须通过。".to_string()
        } else {
            String::new()
        };
        return Err(format!(
            "任务 {} 不能标记完成：还有验收标准没有证据：{}（用 `vibe-goal evidence --criterion N \"...\"` 补充）{}{}",
            t.id,
            if missing.is_empty() {
                "需要至少一条证据".to_string()
            } else {
                missing.join("；")
            },
            vnote,
            strict_note
        ));
    }
    let done_id = st.tasks[idx].id.clone();
    mark_progress(&mut st);
    push_history(&mut st, "task-achieved", &done_id);
    let next = advance_cursor(&mut st);
    if !next {
        // 全部任务完成 → achieved
        st.lifecycle = L_ACHIEVED.into();
        st.ended_at = Some(now_secs());
        st.ended_reason = Some("all tasks achieved".into());
        push_history(&mut st, "achieved", "");
        save_state(dir, &st)?;
        let now = now_secs();
        let rp = write_report(dir, &st, now).ok();
        // 达成时自动生成复盘（retro.md），沉淀经验
        let retro_path = goal_dir(dir).join("retro.md");
        let _ = write_atomic(&retro_path, &render_retro(&st, now));
        push_history(&mut st, "retro", &retro_path.display().to_string());
        let _ = save_state(dir, &st);
        print!("{}", achieved_output(&st, rp.as_deref(), &retro_path, now));
        return Ok(0);
    }
    save_state(dir, &st)?;
    println!(
        "任务 {} 已完成 ✓；下一个任务：{} — {}",
        done_id,
        st.cursor,
        st.tasks[active_task_index(&st).unwrap_or(0)].title
    );
    println!(
        "文档：结论若要进仓库，放 {} 并更新 docs/README.md 索引（过程性产物留在会话目录，禁止平铺 docs/ 根）",
        docs_suggested_path(&st, st.tasks.iter().find(|t| t.id == done_id), now_secs())
    );
    Ok(0)
}

/// 一站式收尾：`goal finish [--note 说明]`。
/// 一次调用完成：① validate 连续轮数不足时循环跑到达标（任一失败立即返回 Err）；
/// ② 剩余阶段自动通过（review 缺产物时自动生成 review-<task>.md；verify 仍要求 validate 达标；strict 不放松）；
/// ③ 证据校验通过后 achieve 并推进下一任务。目标：把每任务 5~8 次管理命令压成 1 次（少几轮大上下文计费）。
fn cmd_finish(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let note = {
        let mut parts: Vec<String> = Vec::new();
        let mut i = 0;
        let mut after_note = false;
        while i < rest.len() {
            if rest[i] == "--note" || rest[i] == "-n" {
                after_note = true;
                i += 1;
                continue;
            }
            if after_note || !rest[i].starts_with('-') {
                parts.push(rest[i].clone());
            }
            i += 1;
        }
        parts.join(" ")
    };
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    if st.lifecycle != L_PURSUING {
        return Err(format!(
            "goal 当前 lifecycle={}（不是 pursuing），不能 finish；先 `vibe-goal resume`。",
            st.lifecycle
        ));
    }
    sync_transcript_tokens(&mut st);
    let idx = active_task_index(&st).ok_or("没有正在执行的任务")?;
    let tid = st.tasks[idx].id.clone();
    let now = now_secs();

    // ① validate：循环跑到连续通过 min_validate_rounds_eff 轮；任何一次失败立刻停止并返回错误（不 achieve）
    let validate = st.tasks[idx].validate.clone();
    let need = st.tasks[idx].min_validate_rounds_eff();
    if !validate.is_empty() && !st.tasks[idx].criteria.is_empty() {
        let mut guard = 0u32;
        while st.tasks[idx].validate_passes < need {
            guard += 1;
            if guard > 16 {
                return Err(format!(
                    "finish：validate 连续通过轮数异常（>{guard}），已中止"
                ));
            }
            let (outcome, summary) =
                apply_validate_run(&mut st.tasks[idx], dir, &validate, now_secs());
            let passes_now = st.tasks[idx].validate_passes;
            match outcome {
                "recorded-c1" => push_history(
                    &mut st,
                    "validate-passed",
                    &format!("{tid}（连续 {passes_now} 轮）自动记 c1：{summary}"),
                ),
                "failed" => {
                    push_history(&mut st, "validate-failed", &format!("{tid}: {summary}"));
                    let fc = st.tasks[idx].validate_fail_count;
                    save_state(dir, &st)?;
                    return Err(format!(
                        "finish：validate（`{validate}`）未通过（连续失败 {fc} 次），未 achieve。先修好再 finish。输出：{summary}"
                    ));
                }
                _ => {}
            }
            // 每跑一轮都落盘，避免中途崩溃丢计数
            save_state(dir, &st)?;
        }
        println!(
            "validate 连续通过 {}/{} 轮 ✓",
            st.tasks[idx].validate_passes.min(need * 10),
            need
        );
    }

    // ② 剩余阶段自动通过（保持每阶段门控；review 缺产物时自动生成）
    let mut phase_done: Vec<String> = Vec::new();
    let mut auto_review = false;
    let mut guard = 0usize;
    while let Some(cur) = current_phase_index(&st.tasks[idx]) {
        guard += 1;
        if guard > 32 {
            return Err("finish：阶段推进次数异常（>32），已中止".into());
        }
        let cur_name = st.tasks[idx].phases[cur].name.clone();
        if cur_name == "review" {
            let rp = goal_dir(dir).join(format!("review-{tid}.md"));
            if review_state_for(dir, &st.tasks[idx], &tid) == ReviewState::Missing {
                let _ = std::fs::create_dir_all(goal_dir(dir));
                let cur_clone = st.tasks[idx].clone();
                let content = render_review(&st, &cur_clone, dir, &note, now);
                write_atomic(&rp, &content)?;
                auto_review = true;
                push_history(
                    &mut st,
                    "review",
                    &format!("{tid}: （auto）goal finish 自动生成审查产物"),
                );
            }
        }
        if let Some(msg) = phase_gate_check(&st.tasks[idx], &cur_name, &tid, dir, &note) {
            save_state(dir, &st)?;
            return Err(format!("finish：阶段 {cur_name} 门控未通过：{msg}"));
        }
        let note_final = if note.is_empty() {
            format!("passed（{}）", phase_requirement(&cur_name))
        } else {
            note.clone()
        };
        let next = phase_advance(&mut st.tasks[idx], &note_final, now);
        mark_progress(&mut st);
        push_history(
            &mut st,
            "phase-passed",
            &format!(
                "{tid} {cur_name} -> {}",
                next.clone().unwrap_or_else(|| "done".into())
            ),
        );
        phase_done.push(cur_name);
    }

    // ③ 证据与质量门禁
    let ev_errs = task_evidence_errors(&st.tasks[idx], dir);
    if !ev_errs.is_empty() {
        save_state(dir, &st)?;
        return Err(format!(
            "finish：阶段与 validate 已完成，但证据未通过质量/去重门禁：{}（用 `goal evidence --criterion N \"...\"` 补齐后再 finish）",
            ev_errs.join("；")
        ));
    }
    // 交付前质询：证据对不上标准就不能完成（避免「测试绿了 + 随便一条证据」过关）
    if let Err(msg) = quorum_gate(&st.tasks[idx], dir, "finish") {
        save_state(dir, &st)?;
        return Err(msg);
    }
    if !task_achieved(&mut st, idx) {
        let t = &st.tasks[idx];
        let missing: Vec<String> = t
            .criteria
            .iter()
            .enumerate()
            .filter(|(i, _)| !t.evidence.iter().any(|e| e.criterion == i + 1))
            .map(|(i, c)| format!("#{} {}", i + 1, c))
            .collect();
        save_state(dir, &st)?;
        return Err(format!(
            "finish：任务 {} 还不能完成，缺少验收标准证据：{}",
            t.id,
            if missing.is_empty() {
                "需要至少一条证据".to_string()
            } else {
                missing.join("；")
            }
        ));
    }
    let done_id = st.tasks[idx].id.clone();
    mark_progress(&mut st);
    push_history(&mut st, "task-achieved", &done_id);
    println!(
        "阶段全部通过（{}）{}；任务 {} 已完成 ✓",
        phase_done.join(" → "),
        if auto_review {
            "，review 产物已自动生成"
        } else {
            ""
        },
        done_id
    );
    let next = advance_cursor(&mut st);
    if !next {
        st.lifecycle = L_ACHIEVED.into();
        st.ended_at = Some(now_secs());
        st.ended_reason = Some("all tasks achieved".into());
        push_history(&mut st, "achieved", "");
        save_state(dir, &st)?;
        let now = now_secs();
        let rp = write_report(dir, &st, now).ok();
        let retro_path = goal_dir(dir).join("retro.md");
        let _ = write_atomic(&retro_path, &render_retro(&st, now));
        push_history(&mut st, "retro", &retro_path.display().to_string());
        let _ = save_state(dir, &st);
        print!("{}", achieved_output(&st, rp.as_deref(), &retro_path, now));
        return Ok(0);
    }
    save_state(dir, &st)?;
    println!(
        "下一个任务：{} — {}",
        st.cursor,
        st.tasks[active_task_index(&st).unwrap_or(0)].title
    );
    println!(
        "文档：结论若要进仓库，放 {} 并更新 docs/README.md 索引（过程性产物留在会话目录，禁止平铺 docs/ 根）",
        docs_suggested_path(&st, st.tasks.iter().find(|t| t.id == done_id), now)
    );
    Ok(0)
}

fn cmd_block(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    let reason = if rest.is_empty() {
        "blocked".to_string()
    } else {
        rest.join(" ")
    };
    let idx = active_task_index(&st).ok_or("没有正在执行的任务")?;
    let id = st.tasks[idx].id.clone();
    st.tasks[idx].status = "blocked".into();
    st.tasks[idx].block_reason = reason.clone();
    push_history(&mut st, "task-blocked", &format!("{id}: {reason}"));
    let next = advance_cursor(&mut st);
    if !next {
        st.lifecycle = L_UNMET.into();
        st.ended_at = Some(now_secs());
        st.ended_reason = Some(format!("blocked on {id}: {reason}"));
        push_history(&mut st, "unmet", &reason);
        save_state(dir, &st)?;
        println!(
            "任务 {} 已阻塞（{}），且没有剩余任务 → goal 结束（unmet）。",
            id, reason
        );
        return Ok(0);
    }
    save_state(dir, &st)?;
    println!(
        "任务 {} 已阻塞（{}）；下一个任务：{}",
        id, reason, st.cursor
    );
    Ok(0)
}

/// 人类接管：把该会话 pursuing 的 goal 暂停（避免 Stop hook 和人抢终端）。
/// 只作用于 `session_id` 对应的那份 state，同目录其他会话的 goal 不受影响。
/// 返回被暂停的 goal_id（本会话本来就没在跑则返回 None）。
pub fn pause_for_human_for(dir: &Path, session_id: &str, session: &str) -> Option<String> {
    // 锁内重读-改-写：人类接管暂停与 hook/命令并发时不能丢更新
    let lock = flock_goal_for(dir, session_id).ok()?;
    let mut st = load_state_for(dir, session_id)?;
    if st.lifecycle != L_PURSUING {
        return None;
    }
    st.lifecycle = L_PAUSED.into();
    st.budget.paused_at = now_secs();
    st.paused_by = "human-attached".into();
    let note = format!("human attach {session}");
    push_history(&mut st, "human-attached", &note);
    let gid = st.goal_id.clone();
    let _ = save_state_unlocked_for(dir, session_id, &st);
    drop(lock);
    Some(gid)
}

/// 兼容旧调用：暂停当前会话（由线程级 override / 环境变量决定）的 goal。
#[allow(dead_code)]
pub fn pause_for_human(dir: &Path, session: &str) -> Option<String> {
    pause_for_human_for(dir, &current_session_id(), session)
}

/// 最后一个客户端离开：若该会话的 goal 是「因为人类接管」而暂停的，自动恢复 pursuing。
pub fn resume_if_human_for(dir: &Path, session_id: &str) -> bool {
    let Ok(lock) = flock_goal_for(dir, session_id) else {
        return false;
    };
    let mut st = match load_state_for(dir, session_id) {
        Some(s) => s,
        None => return false,
    };
    if st.lifecycle != L_PAUSED || st.paused_by != "human-attached" {
        return false;
    }
    if st.budget.paused_at > 0 {
        st.budget.paused_total_secs += (now_secs() - st.budget.paused_at).max(0);
        st.budget.paused_at = 0;
    }
    st.lifecycle = L_PURSUING.into();
    st.paused_by.clear();
    push_history(&mut st, "human-released", "");
    let _ = save_state_unlocked_for(dir, session_id, &st);
    drop(lock);
    true
}

/// 兼容旧调用：恢复当前会话的 goal。
#[allow(dead_code)]
pub fn resume_if_human(dir: &Path) -> bool {
    resume_if_human_for(dir, &current_session_id())
}

/// rotate：上下文快满/会话卡死时，重建当前目录的托管会话，goal 原样继续。
/// 步骤：清空 transcript 基线 → kill 旧会话 → 同 key 重建（启动脚本带 --continue，
/// 会从磁盘上的对话历史恢复；goal 状态在 .vibe-anchor 里，不随会话丢失）。
fn cmd_rotate(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let session = arg_value(rest, "--session");
    let explicit_sid = current_session_id();
    let cfg = crate::config::Config::load()?;
    let tmux = crate::tmux::Tmux::from_config(&cfg);
    let dir_s = dir.to_string_lossy().to_string();
    let panes = tmux.list_panes();
    // 定位要 rotate 的 goal：
    // - 显式 --session-id（含环境变量）→ 只认该会话的 state；
    // - 否则若同目录有多个会话 goal：有 --session 时按该 tmux 会话绑定的 state 定位；
    //   没有 --session 时不猜（拒绝，避免把 A 的会话/会话状态配到 B 的 goal 上）；
    // - 同目录只有一个会话 goal（或未迁移旧 state）时按它定位（兼容旧行为）。
    let states = list_session_states(dir);
    let (sid, mut st) = if !explicit_sid.trim().is_empty() {
        let st = load_state_for(dir, &explicit_sid).ok_or_else(|| {
            format!(
                "会话 {} 在当前目录没有 goal（不会读写其他会话的 goal）",
                explicit_sid
            )
        })?;
        (explicit_sid, st)
    } else if let Some(name) = session.as_deref() {
        if let Some((s, st)) = states.iter().find(|(_, st)| st.bound_tmux_session == name) {
            (s.clone(), st.clone())
        } else if states.len() == 1 {
            (states[0].0.clone(), states[0].1.clone())
        } else if states.is_empty() {
            return Err("当前目录没有 goal".into());
        } else {
            let names: Vec<String> = states
                .iter()
                .map(|(s, st)| {
                    format!(
                        "{}（tmux={}）",
                        s,
                        if st.bound_tmux_session.is_empty() {
                            "未绑定"
                        } else {
                            &st.bound_tmux_session
                        }
                    )
                })
                .collect();
            return Err(format!(
                "当前目录有 {} 个会话的 goal：{}；请用 --session-id <id> 指定要 rotate 的会话（或用 --session 指定已绑定的 tmux 会话）",
                states.len(),
                names.join("、")
            ));
        }
    } else if states.len() == 1 {
        (states[0].0.clone(), states[0].1.clone())
    } else if states.is_empty() {
        return Err("当前目录没有 goal".into());
    } else {
        let names: Vec<String> = states
            .iter()
            .map(|(s, st)| {
                format!(
                    "{}（tmux={}）",
                    s,
                    if st.bound_tmux_session.is_empty() {
                        "未绑定"
                    } else {
                        &st.bound_tmux_session
                    }
                )
            })
            .collect();
        return Err(format!(
            "当前目录有 {} 个会话的 goal：{}；请用 --session-id <id> 指定要 rotate 的会话",
            states.len(),
            names.join("、")
        ));
    };
    if !matches!(st.lifecycle.as_str(), L_PURSUING | L_PAUSED) {
        return Err(format!("当前 lifecycle={}，不需要 rotate", st.lifecycle));
    }
    let target = if let Some(name) = session.as_deref() {
        // 指定了 --session：必须校验该会话确实属于目标目录（@va_dir），
        // 否则一个项目里敲的 rotate 会把另一个项目的会话 kill 重建掉（跨项目串台）。
        let p = panes
            .iter()
            .find(|p| p.session == name)
            .cloned()
            .ok_or(format!("找不到会话 {name}"))?;
        if !p.va_dir.is_empty() && dir_of(&p) != dir_s {
            return Err(format!(
                "会话 {name} 属于目录 {}，与当前 goal 目录 {dir_s} 不一致；拒绝 rotate（跨项目保护）",
                dir_of(&p)
            ));
        }
        // 多会话同目录：--session 选的会话必须就是该 goal 绑定的 tmux 会话（或旧 state 未绑定）。
        if !st.bound_tmux_session.is_empty() && st.bound_tmux_session != name {
            return Err(format!(
                "会话 {name} 与 goal（{sid}）绑定的会话 {} 不一致；拒绝把别会话重建掉（用 --session-id {sid} --session {} 或去掉 --session）",
                st.bound_tmux_session, st.bound_tmux_session
            ));
        }
        p
    } else {
        // 优先按 goal 绑定的 tmux 会话定位；没绑定（旧 state）时才退回归属本目录的首个托管会话。
        if !st.bound_tmux_session.is_empty() {
            panes
                .iter()
                .find(|p| p.session == st.bound_tmux_session)
                .cloned()
                .ok_or_else(|| {
                    format!(
                        "goal 绑定的会话 {} 不在 tmux 里；用 --session 指定其他托管会话。",
                        st.bound_tmux_session
                    )
                })?
        } else {
            panes
                .iter()
                .find(|p| dir_of(p) == dir_s && p.is_managed() && !p.pane_dead)
                .cloned()
                .ok_or(
                    "找不到该目录的托管会话；用 `vibe-anchor new` 先建一个，或 --session 指定。",
                )?
        }
    };
    if target.attached_count > 0 || target.va_mode == "hold" {
        crate::events::log_with(
            "goal.rotate_blocked",
            &target.session,
            &format!(
                "rotate 被拒：attached={} mode={}",
                target.attached_count, target.va_mode
            ),
            serde_json::json!({"attached": target.attached_count, "mode": target.va_mode}),
        );
        return Err(format!(
            "会话 {} 有客户端连接或处于人工接管（attached={} mode={}），拒绝 rotate。被拒不要重试（每次重试都白烧一轮上下文）：先继续当前任务，等分离/交还自动后再 rotate。",
            target.session, target.attached_count, target.va_mode
        ));
    }
    rotate_session_for(dir, &sid, &mut st, &target.session, &cfg)
}

/// fresh 重建的启动参数：去掉 --continue/-c/--resume，并加 `--va-fresh` 让
/// `launch::render_script` 不再自动补 `--continue`（该内部标记不会传给启动器）。
pub fn fresh_rebuild_args(rec_args: &[String]) -> Vec<String> {
    let mut args: Vec<String> = rec_args
        .iter()
        .filter(|a| *a != "--continue" && *a != "-c" && *a != "--resume")
        .cloned()
        .collect();
    if !args.iter().any(|a| a == "--va-fresh") {
        args.push("--va-fresh".into());
    }
    args
}

/// 按 registry 记录重建一个托管会话（kill 旧会话 → 同 key 重建）。
/// - `fresh=false`：启动脚本按默认规则（恢复模式开启时带 --continue 续跑旧历史）；
/// - `fresh=true`：不续跑旧历史（去掉 --continue/-c/--resume，加 `--va-fresh` 让
///   `launch::render_script` 也不自动加 --continue）——rotate 时用，换来一个干净的新上下文，
///   旧历史靠 handoff.md 交接，而不是复灌几十 MiB transcript。
/// rotate 与 watchdog --auto 共用。
fn rebuild_session(session: &str, cfg: &crate::config::Config) -> Result<(), String> {
    rebuild_session_mode(session, cfg, false)
}

/// 纯逻辑：判断是否允许重建/rotate 会话（不碰 tmux，便于单测）。
/// 返回 Some(拒绝原因) 表示不允许。`pane_dir` 为空视为无归属信息（放行）。
fn rebuild_guard_reason(
    session: &str,
    attached_count: u32,
    va_mode: &str,
    pane_dir: &str,
    goal_dir: &str,
) -> Option<String> {
    if !pane_dir.is_empty() && pane_dir != goal_dir {
        return Some(format!(
            "跨项目保护：会话 {session} 属于 {pane_dir}，不是当前 goal 目录 {goal_dir}，拒绝重建"
        ));
    }
    if attached_count > 0 || va_mode == "hold" {
        return Some(format!(
            "会话 {session} 有客户端连接或处于人工接管（attached={attached_count} mode={va_mode}），拒绝重建/rotate"
        ));
    }
    None
}

fn rebuild_session_mode(
    session: &str,
    cfg: &crate::config::Config,
    fresh: bool,
) -> Result<(), String> {
    use crate::tmux::Tmux;
    let tmux = Tmux::from_config(cfg);
    // 人类正在接管（hold）或终端还连着时，绝不 kill-session 重建——那会把正在用的人
    // 直接踢出终端，看起来就是「会话自己莫名退出」。用户先分离/交还自动后再来。
    if let Some(p) = tmux.find_session(session) {
        if p.attached_count > 0 || p.va_mode == "hold" {
            return Err(format!(
                "会话 {session} 有客户端连接或处于人工接管（attached={} mode={}），拒绝重建/rotate",
                p.attached_count, p.va_mode
            ));
        }
        // 以 tmux 的 @va_* 元数据为准（registry 可能是过期/并发覆盖后的旧记录，
        // 旧记录会带着错的目录/启动器把会话重建到错误项目去）。
        let mut rec = crate::store::Registry::load().get(session).cloned();
        if let Some(mut r) = rec.take() {
            if !p.va_dir.is_empty() {
                r.dir = p.va_dir.clone();
            }
            if !p.va_launcher.is_empty() {
                r.launcher = p.va_launcher.clone();
                r.command = if p.va_launcher_cmd.is_empty() {
                    p.va_launcher.clone()
                } else {
                    p.va_launcher_cmd.clone()
                };
            }
            r.mode = p.va_mode.clone();
            return rebuild_from_rec(session, cfg, fresh, r);
        }
        // tmux 有会话但 registry 没记录：从 @va_* 自愈一条再重建
        if !p.va_dir.is_empty() && !p.va_launcher.is_empty() {
            let rec = crate::store::SessionRec {
                session: session.to_string(),
                dir: p.va_dir.clone(),
                launcher: p.va_launcher.clone(),
                command: if p.va_launcher_cmd.is_empty() {
                    p.va_launcher.clone()
                } else {
                    p.va_launcher_cmd.clone()
                },
                args: vec![],
                mode: if p.va_mode.is_empty() {
                    "auto".into()
                } else {
                    p.va_mode.clone()
                },
                created_at: if p.va_created > 0 {
                    p.va_created
                } else {
                    p.created
                },
                last_activity: String::new(),
                last_attached_at: 0,
                active_secs: 0,
                last_sample_at: 0,
                last_state: String::new(),
            };
            return rebuild_from_rec(session, cfg, fresh, rec);
        }
    }
    let reg = crate::store::Registry::load();
    let rec = reg.get(session).cloned();
    if let Some(rec) = rec {
        return rebuild_from_rec(session, cfg, fresh, rec);
    }
    // 没有记录：不要无故 kill 一个活着的会话
    tmux.kill_session(session).ok();
    std::thread::sleep(std::time::Duration::from_millis(200));
    Ok(())
}

fn rebuild_from_rec(
    session: &str,
    cfg: &crate::config::Config,
    fresh: bool,
    rec: crate::store::SessionRec,
) -> Result<(), String> {
    use crate::tmux::Tmux;
    let tmux = Tmux::from_config(cfg);
    let was_hold = rec.mode == "hold";
    crate::events::log_with(
        "session.rebuild_kill",
        session,
        &format!(
            "kill_session for rebuild session={} fresh={} dir={}",
            session, fresh, rec.dir
        ),
        serde_json::json!({"fresh": fresh, "dir": rec.dir}),
    );
    tmux.kill_session(session).ok();
    std::thread::sleep(std::time::Duration::from_millis(200));
    {
        let launcher = cfg.resolve_launcher(&rec.command)?;
        let args = if fresh {
            fresh_rebuild_args(&rec.args)
        } else {
            rec.args.clone()
        };
        let stub = vec![
            ("PATH".to_string(), crate::launch::anchored_path()),
            ("LANG".to_string(), crate::launch::anchored_lang()),
            ("TERM".to_string(), "tmux-256color".into()),
        ];
        let script_path = crate::launch::run_script_path(&rec.session);
        let script = crate::launch::render_script(
            cfg,
            &rec.session,
            &rec.dir,
            &rec.launcher,
            &launcher.command,
            &args,
        );
        crate::launch::write_script(&script_path, &script)?;
        tmux_start_with_cfg(
            cfg,
            &rec.session,
            &rec.dir,
            cfg.tmux.cols.max(60),
            cfg.tmux.rows.max(20),
            &stub,
            &rec.launcher,
            &launcher.command,
            &args,
            was_hold,
            &script_path,
        )?;
    }
    Ok(())
}

fn rotate_session_for(
    dir: &Path,
    session_id: &str,
    st: &mut GoalState,
    session: &str,
    cfg: &crate::config::Config,
) -> Result<i32, String> {
    rotate_session_for_mode(dir, session_id, st, session, cfg, false)
}

/// `quiet=true` 时不打印（watchdog 的 stdout 要留给 JSON）。
fn rotate_session_for_mode(
    dir: &Path,
    session_id: &str,
    st: &mut GoalState,
    session: &str,
    cfg: &crate::config::Config,
    quiet: bool,
) -> Result<i32, String> {
    // 整段 rotate 锁住该会话 state：写 handoff/归档/清基线/重建间隙别的进程不能改 state。
    with_project_lock_for(dir, session_id, || {
        rotate_session_quiet_locked(dir, session_id, st, session, cfg, quiet)
    })
}

fn rotate_session_quiet_locked(
    dir: &Path,
    session_id: &str,
    st: &mut GoalState,
    session: &str,
    cfg: &crate::config::Config,
    quiet: bool,
) -> Result<i32, String> {
    let now = now_secs();
    // 0) 归档旧 transcript（保留现场备查；不会自动载入新会话）
    let archived = archive_transcript_for(dir, session_id, st, now);
    // 1) 写交接记录：目标/当前任务/验收标准/已有证据/下一步
    let handoff = write_handoff_for(dir, session_id, st, now)?;
    // 2) 清空 transcript 基线（新会话的 transcript 会是新文件）并标记交接待读
    st.transcript_path.clear();
    st.transcript_offset = 0;
    st.tally_last_msg_id.clear();
    st.context_tokens = 0;
    st.context_peak_tokens = 0;
    if st.bound_tmux_session.is_empty() {
        st.bound_tmux_session = session.to_string();
    }
    st.session_id.clear();
    st.consecutive_blocks = 0;
    st.handoff_pending = true;
    let note = format!(
        "rotate session {session}（handoff.md；旧 transcript {}；新会话不带 --continue）",
        archived
            .as_ref()
            .map(|p| p
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default())
            .unwrap_or_else(|| "无".into())
    );
    push_history(st, "rotate", &note);
    save_state_for(dir, session_id, st)?;
    // 3) 重建：kill 旧会话 → 同 key 重建，fresh 模式（不带 --continue，不复灌旧历史）
    //    重建前再校验一次归属：该会话的 @va_dir 必须就是本 goal 目录。
    {
        let tmux = crate::tmux::Tmux::from_config(cfg);
        if let Some(p) = tmux.find_session(session) {
            let want = dir.to_string_lossy().to_string();
            if !p.va_dir.is_empty() && dir_of(&p) != want {
                return Err(format!(
                    "rotate 拒绝：会话 {session} 属于 {}，不是当前 goal 目录 {want}",
                    dir_of(&p)
                ));
            }
        }
    }
    crate::events::log_with(
        "goal.rotate",
        session,
        &format!(
            "rotate goal dir={} handoff={}",
            dir.display(),
            handoff.display()
        ),
        serde_json::json!({"dir": dir.to_string_lossy()}),
    );
    rebuild_session_mode(session, cfg, true).map_err(|e| {
        crate::events::log_with("goal.rotate_failed", session, &e, serde_json::json!({}));
        format!("rotate 重建会话失败：{e}")
    })?;
    if !quiet {
        println!(
            "goal {} 已 rotate：会话 {session} 已用干净上下文重建（不带 --continue），交接记录：{}；旧 transcript 已归档，任务进度保留。",
            st.goal_id,
            handoff.display()
        );
    }
    Ok(0)
}

/// `vibe-anchor start` 调 `vibe-goal kickoff --dir D` 取「立即开工」指令：目录里有 pursuing 的 goal 就给一条。
/// 只发短指令（不开新轮次、不记 block），避免和 Stop hook 的续跑计数互相干扰。
pub fn kickoff_if_pursuing_for(dir: &Path, session_id: &str) -> Option<String> {
    let st = load_state_for(dir, session_id)?;
    if st.lifecycle != L_PURSUING || !st.stop_hook_driver {
        return None;
    }
    let t = active_task_index(&st).map(|i| &st.tasks[i])?;
    let handoff_path = format!(
        ".vibe-anchor/goal/sessions/{}/handoff.md",
        normalize_session_id(session_id)
    );
    let handoff = if st.handoff_pending {
        format!("先 Read `{handoff_path}`（rotate 交接记录），再")
    } else {
        String::new()
    };
    Some(format!(
        "【vibe-goal 立即开工】{handoff}开始干活。当前任务 {}：{}。直接读代码/改代码/跑命令，\
不要复述计划、不要询问、不要等确认。完成一条验收标准就 `vibe-goal evidence --criterion N \"…\"`，\
全部有证据后 `vibe-goal achieve`。{docs}",
        t.id,
        title_without_id(t),
        docs = DOCS_CONVENTION_SHORT.trim_end()
    ))
}

/// 兼容旧调用：为当前会话生成「立即开工」短指令。
#[allow(dead_code)]
pub fn kickoff_if_pursuing(dir: &Path) -> Option<String> {
    kickoff_if_pursuing_for(dir, &current_session_id())
}

/// watchdog 用的续跑提示（发进指定会话里，让 Claude 继续干活）。
pub fn watchdog_prompt_for(dir: &Path, session_id: &str) -> Option<String> {
    let st = load_state_for(dir, session_id)?;
    if st.lifecycle != L_PURSUING || !st.stop_hook_driver {
        return None;
    }
    Some(continuation_prompt_for(&st, now_secs()))
}

/// 兼容旧调用：为当前会话生成续跑提示。
#[allow(dead_code)]
pub fn watchdog_prompt(dir: &Path) -> Option<String> {
    watchdog_prompt_for(dir, &current_session_id())
}

/// 多会话同目录时的会话定位（watchdog / human-attach / human-detach / kickoff / rotate 共用）：
/// 先按显式 session_id 精确命中；再用 `--session`（tmux 会话名）匹配 state 的
/// `bound_tmux_session`，或用该 pane 进程的 `/proc` session_id（`proc_session_id`）匹配；
/// 都没有时仅在「唯一会话 + state 未绑定/与参数一致」的旧场景下回退，不再落到 default 目录
/// 误读别的会话。
fn locate_goal_session(
    dir: &Path,
    explicit_sid: &str,
    tmux_name: &str,
    proc_sid: &str,
) -> Result<String, String> {
    let states = list_session_states(dir);
    let pick_sid = |sid: &str| {
        states
            .iter()
            .find(|(s, _)| s == sid)
            .map(|(s, _)| s.clone())
    };
    let mut explicit_miss: Option<String> = None;
    if !explicit_sid.trim().is_empty() {
        // 直路径精确命中就直接用（绝不落到别的会话）；
        // rotate 后 state 目录仍挂旧 sid、但 tmux 会话绑定未变，miss 时再用 tmux/proc 兜底。
        let sid = normalize_session_id(explicit_sid);
        if let Some(s) = pick_sid(&sid) {
            return Ok(s);
        }
        explicit_miss = Some(format!(
            "会话 {explicit_sid} 在当前目录没有 goal（不会读写其他会话的 goal）"
        ));
    }
    if !tmux_name.is_empty() {
        let hits: Vec<&(String, GoalState)> = states
            .iter()
            .filter(|(_, st)| st.bound_tmux_session == tmux_name)
            .collect();
        if hits.len() == 1 {
            return Ok(hits[0].0.clone());
        }
        if hits.len() > 1 {
            // 同一个 tmux 会话绑定多条 goal（rotate/重绑竞态遗留）：取仍活跃或最近更新的那条。
            let max = hits.iter().max_by_key(|(_, st)| {
                (
                    st.lifecycle == L_PURSUING,
                    st.last_progress_at,
                    st.created_at,
                )
            });
            if let Some((s, _)) = max {
                return Ok(s.clone());
            }
        }
    }
    if !proc_sid.is_empty() {
        let sid = normalize_session_id(proc_sid);
        if let Some(s) = pick_sid(&sid) {
            return Ok(s);
        }
    }
    if let Some(e) = explicit_miss {
        // 有显式 session_id 且没命中任何会话（含 tmux/proc 兜底）：绝不回退到唯一会话。
        return Err(e);
    }
    if states.is_empty() {
        return Err("当前目录没有 goal".into());
    }
    if states.len() == 1 {
        let (sid, st) = &states[0];
        // 唯一会话时也不把「另一个已绑定 tmux 会话」的 goal 算给当前会话。
        if !tmux_name.is_empty()
            && !st.bound_tmux_session.is_empty()
            && st.bound_tmux_session != tmux_name
        {
            return Err(format!(
                "当前目录唯一的 goal 属于 tmux 会话 {}，不是 {}（不会跨会话操作）",
                st.bound_tmux_session, tmux_name
            ));
        }
        return Ok(sid.clone());
    }
    let names: Vec<String> = states
        .iter()
        .map(|(s, st)| {
            format!(
                "{}（tmux={}）",
                s,
                if st.bound_tmux_session.is_empty() {
                    "未绑定"
                } else {
                    &st.bound_tmux_session
                }
            )
        })
        .collect();
    Err(format!(
        "当前目录有 {} 个会话的 goal：{}；请用 --session-id <id> 或 --session <tmux会话> 指定目标会话",
        states.len(),
        names.join("、")
    ))
}

/// 一轮兜底：扫所有托管会话，找出 pursuing 的 goal 所在目录，按会话状态处理。
/// - dead pane → 找一个同样跑着该 goal 的存活兄弟会话，标记 handoff；没有就报告（由 `vibe-anchor ensure` 重建）
/// - idle 超阈值 → 投递续跑指令
/// - waiting（权限弹窗）→ needs-human，不代答
/// watchdog 对某些会话状态的统一处理（纯函数，便于单测）：
/// - `Retrying`（API 自动重试中）：不投递、不 rotate、不按 Esc——重试中的回合被打断只会更糟；
///   等 API 恢复它会自己继续；返回 `ok` 而不是 `nudged`，且不写 "interesting" 日志噪音。
/// - `Waiting`（权限确认弹窗）：`needs-human`，不代答。
pub fn watchdog_state_action(state: crate::status::State) -> Option<(&'static str, &'static str)> {
    use crate::status::State;
    match state {
        State::Retrying => Some(("ok", "retrying：API 自动重试中，不打扰（恢复后自动继续）")),
        State::Waiting => Some(("needs-human", "有确认弹窗，不自动回答")),
        _ => None,
    }
}

/// 同目录多会话：为每个 pursuing 的会话 goal 选它自己的 tmux pane 与目标会话名。
/// - goal 绑定了 bound_tmux_session → 直接用该 pane（不跨目录）；
/// - 未绑定（旧 state）→ 优先取该目录 registry 记录对应的 pane（proc_session_id 匹配该会话），
///   其次全局按 proc_session_id 匹配。
fn watchdog_resolve_target(
    rec_session: &str,
    dir_str: &str,
    sid: &str,
    g: &GoalState,
    panes: &[crate::tmux::PaneInfo],
) -> (Option<crate::tmux::PaneInfo>, String) {
    let bound = g.bound_tmux_session.clone();
    let pane: Option<&crate::tmux::PaneInfo> = if !bound.is_empty() {
        panes
            .iter()
            .find(|p| p.session == bound && (p.va_dir.is_empty() || same_dir(&p.va_dir, dir_str)))
    } else {
        panes
            .iter()
            .find(|p| {
                p.session == rec_session
                    && (p.va_dir.is_empty() || same_dir(&p.va_dir, dir_str))
                    && crate::util::proc_session_id(p.pane_pid)
                        .map(|ps| ps.is_empty() || ps == sid)
                        .unwrap_or(true)
            })
            .or_else(|| {
                panes.iter().find(|p| {
                    (p.va_dir.is_empty() || same_dir(&p.va_dir, dir_str))
                        && crate::util::proc_session_id(p.pane_pid)
                            .map(|ps| ps == sid)
                            .unwrap_or(false)
                })
            })
    };
    let target_name = if !bound.is_empty() {
        bound
    } else {
        pane.map(|p| p.session.clone())
            .unwrap_or_else(|| rec_session.to_string())
    };
    (pane.cloned(), target_name)
}

/// 列出目录下本次还需 watchdog 驱动的会话（按 (dir, session_id) 去重；不再按目录去重）。
/// 返回 (session_id, state, 该会话的 pane, 目标 tmux 会话名)。
fn watchdog_pending_sessions(
    dir_str: &str,
    rec_session: &str,
    panes: &[crate::tmux::PaneInfo],
    seen: &mut Vec<String>,
) -> Vec<(String, GoalState, Option<crate::tmux::PaneInfo>, String)> {
    let mut out = Vec::new();
    for (sid, g) in list_session_states(std::path::Path::new(dir_str)) {
        if g.lifecycle != L_PURSUING || !g.stop_hook_driver {
            continue;
        }
        let key = format!("{dir_str}\0{sid}");
        if seen.iter().any(|k| k == &key) {
            continue;
        }
        seen.push(key);
        let (pane, target_name) = watchdog_resolve_target(rec_session, dir_str, &sid, &g, panes);
        out.push((sid, g, pane, target_name));
    }
    out
}

fn cmd_watchdog(dir: &Path, rest: &[String]) -> Result<i32, String> {
    // 隔离边界：默认只处理当前项目（dir）自己；只有显式 --all（systemd 兜底 timer 专用）
    // 才扫描所有项目。手动敲 `goal watchdog` 绝不去读/写别的项目的 goal state。
    let all_projects = rest.iter().any(|a| a == "--all");
    let self_dir = dir.to_string_lossy().to_string();
    let stall = arg_value(rest, "--stall-secs")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(600);
    let auto = rest.iter().any(|a| a == "--auto");
    let verbose = rest.iter().any(|a| a == "--verbose");
    let loop_mode = rest.iter().any(|a| a == "--loop");
    let max_iters = if loop_mode {
        arg_value(rest, "--iterations")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0)
    } else {
        1
    };
    let cfg = crate::config::Config::load()?;
    let tmux = crate::tmux::Tmux::from_config(&cfg);
    let mut iter = 0u32;
    loop {
        iter += 1;
        let now = now_secs();
        let panes = tmux.list_panes();
        let reg = crate::store::Registry::load();
        let mut out: Vec<serde_json::Value> = Vec::new();
        let mut seen_dirs: Vec<String> = Vec::new();
        // 同一个目录可能有多条 registry 记录（历史遗留 / 多会话）：优先取活着的那个，
        // 全部已死才报 dead —— 否则死记录会把正在跑的兄弟会话挡掉。
        let mut recs: Vec<&crate::store::SessionRec> = reg
            .sessions
            .iter()
            .filter(|r| watchdog_record_in_scope(&r.dir, &self_dir, all_projects))
            .collect();
        // 同一目录可能有多条记录：优先选 tmux 里活着且 @va_dir 指向该目录的会话，
        // 其次选 registry 最新的；绝不拿一条过期/占位记录去 rebuild/nudge 别的项目。
        recs.sort_by_key(|r| {
            let pane = panes.iter().find(|p| p.session == r.session);
            let alive = pane.map(|p| !p.pane_dead).unwrap_or(false);
            let dir_ok = pane
                .map(|p| p.va_dir.is_empty() || p.va_dir == r.dir)
                .unwrap_or(false);
            let not_hold = pane.map(|p| p.va_mode != "hold").unwrap_or(false);
            watchdog_rec_rank(alive, dir_ok, not_hold, r.created_at)
        });
        for rec in recs {
            // 记录与 tmux 实际目录不一致（并发覆盖/重建残留）：整条记录跳过，不做跨项目操作。
            if let Some(p) = panes.iter().find(|p| p.session == rec.session)
                && !p.va_dir.is_empty()
                && !same_dir(&p.va_dir, &rec.dir)
            {
                continue;
            }
            let dir_p = std::path::Path::new(&rec.dir);
            // 同目录多会话：逐个会话 state 处理，按 (dir, session_id) 去重；不再按目录去重。
            let pending = watchdog_pending_sessions(&rec.dir, &rec.session, &panes, &mut seen_dirs);
            for (sid, g, pane_owned, target_name) in pending {
                let pane: Option<&crate::tmux::PaneInfo> = pane_owned.as_ref();
                // 预算硬检查：hook 断了没来得及结算时，watchdog 兜底把已耗尽预算的 goal 停掉。
                // 锁内重读最新 state 后再应用（用旧快照整份写会吞掉并发 evidence）。
                if let Some((axis, detail)) = budget_exhausted_detail(&g, now) {
                    let _ = update_state_for(dir_p, &sid, |g2| {
                        g2.lifecycle = L_BUDGET.into();
                        g2.ended_at = Some(now);
                        g2.ended_reason = Some(detail.clone());
                        push_history(g2, "budget-limited", &format!("watchdog: {axis}"));
                    });
                    out.push(serde_json::json!({
                    "goal": g.goal_id,
                    "dir": rec.dir,
                    "session": target_name,
                    "cursor": g.cursor,
                    "turns": format!("{}/{}", g.budget.turns_used, g.budget.turns_max),
                    "action": "budget-limited",
                    "note": format!("预算耗尽（{axis}），已自动停止自动续跑；可 goal extend 追加"),
                }));
                    continue;
                }
                let transcript_bytes = std::fs::metadata(&g.transcript_path)
                    .map(|m| m.len())
                    .unwrap_or(0);
                let need_rotate = rotate_needed(transcript_bytes, g.context_tokens);
                let (action, note) = match pane {
                    Some(p) if p.pane_dead => {
                        if auto {
                            // 不要自动重建一个人类正在 hold/attach 里的会话（会 kill-session
                            // 把正在用的人踢出来，看起来就像会话自己莫名退出）。
                            if p.attached_count > 0 || p.va_mode == "hold" {
                                (
                                    "needs-human",
                                    "会话已死但有人类接管/连接，不自动重建".to_string(),
                                )
                            } else if action_in_backoff(&g, now) {
                                (
                                    "ok",
                                    format!(
                                        "rebuild 失败重试退避中（失败 {} 次，剩余 {}s）：{}",
                                        g.action_fail_count,
                                        (g.action_retry_after - now).max(0),
                                        g.last_action_error
                                    ),
                                )
                            } else {
                                match rebuild_session(&target_name, &cfg) {
                                    Ok(_) => {
                                        let _ = update_state_for(dir_p, &sid, |s| {
                                            record_action_success(s)
                                        });
                                        (
                                            "rebuilt",
                                            "会话已死：已自动重建（同 key，--continue 续跑）"
                                                .to_string(),
                                        )
                                    }
                                    Err(e) => {
                                        let _ = update_state_for(dir_p, &sid, |s| {
                                            record_action_failure(s, &e, now);
                                        });
                                        ("dead", format!("会话已死且自动重建失败：{e}"))
                                    }
                                }
                            }
                        } else {
                            (
                                "dead",
                                "会话已死：请用 `vibe-anchor ensure` 重启；goal 状态保留"
                                    .to_string(),
                            )
                        }
                    }
                    Some(p) => {
                        let screen = tmux.capture(&target_name).unwrap_or_default();
                        let st = crate::status::classify(p, &screen);
                        let age = now - p.activity.max(p.va_hook_at);
                        // 优先处理「不要打扰」的状态：API 自动重试 / 确认弹窗。
                        // retrying 时打断只会丢掉正在重试的回合，继续灌消息也解决不了 503。
                        let pre = watchdog_state_action(st.state).map(|(a, n)| {
                            let note = if matches!(st.state, crate::status::State::Retrying)
                                && !st.detail.is_empty()
                            {
                                format!("{n}（{}）", st.detail)
                            } else {
                                n.to_string()
                            };
                            (a, note)
                        });
                        if let Some((action, note)) = pre {
                            (action, note)
                        } else if p.attached_count > 0 || p.va_mode == "hold" {
                            // 人类正接管（hold）或正连着终端：不自动 rotate 重建（会 kill 掉
                            // 用户正在聊的会话）、也不往终端里灌续跑指令抢输入。
                            ("ok", format!("{}（人工接管中，不打扰）", st.state.label()))
                        } else if matches!(st.state, crate::status::State::Idle)
                            && need_rotate
                            && auto
                        {
                            if action_in_backoff(&g, now) {
                                (
                                    "ok",
                                    format!(
                                        "rotate 失败重试退避中（失败 {} 次，剩余 {}s）：{}",
                                        g.action_fail_count,
                                        (g.action_retry_after - now).max(0),
                                        g.last_action_error
                                    ),
                                )
                            } else {
                                // 上下文超阈值且会话空闲：自动 rotate（换新会话继续同一 goal）
                                let mut g2 = g.clone();
                                match rotate_session_for_mode(
                                    dir_p,
                                    &sid,
                                    &mut g2,
                                    &target_name,
                                    &cfg,
                                    true,
                                ) {
                                    Ok(_) => {
                                        let _ = update_state_for(dir_p, &sid, |s| {
                                            record_action_success(s)
                                        });
                                        (
                                            "rotated",
                                            format!(
                                                "transcript {} MiB 超阈值且 idle {age}s：已自动 rotate",
                                                transcript_bytes / (1024 * 1024)
                                            ),
                                        )
                                    }
                                    Err(e) => {
                                        let _ = update_state_for(dir_p, &sid, |s| {
                                            record_action_failure(s, &e, now);
                                        });
                                        ("rotate-failed", format!("自动 rotate 失败：{e}"))
                                    }
                                }
                            }
                        } else if matches!(st.state, crate::status::State::Idle) && age >= stall {
                            if let Some(prompt) = watchdog_prompt_for(dir_p, &sid) {
                                // 去重/退避：同一 (kind,digest) 窗口内不重复投递；nudge 间隔随
                                // 停滞轮数拉长（turns_since_progress 越大，灌得越稀），避免刷屏。
                                let digest = delivery_digest(&prompt);
                                let eff_stall = stall.saturating_add(nudge_backoff_extra_secs(
                                    g.turns_since_progress,
                                ));
                                if !delivery_allowed(&g, "nudge", &digest, now) {
                                    (
                                        "ok",
                                        format!(
                                            "deduped：同一条续跑指令 {DELIVERY_DEDUP_SECS}s 内已投递过（idle {age}s），跳过"
                                        ),
                                    )
                                } else if nudge_limit_reached(
                                    g.nudge_no_progress_count,
                                    max_nudges(),
                                ) {
                                    // 连续 N 次 nudge 都没有进展：自动 pause 交给人，不再继续灌提示烧 token
                                    let cnt = g.nudge_no_progress_count;
                                    let limit = max_nudges();
                                    let _ = update_state_for(dir_p, &sid, |g3| {
                                        g3.lifecycle = L_PAUSED.into();
                                        g3.paused_by = "nudge-stalled".into();
                                        g3.budget.paused_at = now;
                                        push_history(
                                            g3,
                                            "auto-paused",
                                            &format!(
                                                "watchdog: 连续 {cnt} 次无进展 nudge（上限 {limit}），自动暂停"
                                            ),
                                        );
                                    });
                                    (
                                        "auto-paused",
                                        format!(
                                            "连续 {cnt} 次无进展 nudge（上限 {limit}），已自动暂停（paused_by=nudge-stalled）"
                                        ),
                                    )
                                } else if age < eff_stall {
                                    (
                                        "ok",
                                        format!(
                                            "idle {age}s < 退避阈值 {eff_stall}s（停滞 {} 轮），先不投递",
                                            g.turns_since_progress
                                        ),
                                    )
                                } else {
                                    let _ = tmux.send_text(&target_name, &prompt);
                                    std::thread::sleep(std::time::Duration::from_millis(150));
                                    let _ = tmux.send_enter(&target_name);
                                    let _ = update_state_for(dir_p, &sid, |g3| {
                                        record_delivery(g3, "nudge", &digest, now);
                                        g3.nudge_no_progress_count =
                                            g3.nudge_no_progress_count.saturating_add(1);
                                    });
                                    (
                                        "nudged",
                                        format!(
                                            "idle {age}s，已投递续跑指令（连续无进展 nudge {}/{}）",
                                            g.nudge_no_progress_count.saturating_add(1),
                                            max_nudges()
                                        ),
                                    )
                                }
                            } else {
                                ("idle", "没有可投递的目标".to_string())
                            }
                        } else {
                            ("ok", format!("{}（age {age}s）", st.state.label()))
                        }
                    }
                    None => {
                        if auto {
                            if action_in_backoff(&g, now) {
                                (
                                    "ok",
                                    format!(
                                        "missing 重建失败重试退避中（失败 {} 次，剩余 {}s）：{}",
                                        g.action_fail_count,
                                        (g.action_retry_after - now).max(0),
                                        g.last_action_error
                                    ),
                                )
                            } else {
                                match rebuild_session(&target_name, &cfg) {
                                    Ok(_) => {
                                        let _ = update_state_for(dir_p, &sid, |s| {
                                            record_action_success(s)
                                        });
                                        (
                                        "rebuilt",
                                        "tmux 里没有这个会话：已自动重建（同 key，--continue 续跑）"
                                            .to_string(),
                                    )
                                    }
                                    Err(e) => {
                                        let _ = update_state_for(dir_p, &sid, |s| {
                                            record_action_failure(s, &e, now);
                                        });
                                        ("missing", format!("会话缺失且自动重建失败：{e}"))
                                    }
                                }
                            }
                        } else {
                            (
                                "missing",
                                "tmux 里没有这个会话（ensure 会重建）".to_string(),
                            )
                        }
                    }
                };
                out.push(serde_json::json!({
                    "goal": g.goal_id,
                    "dir": rec.dir,
                    "session": target_name,
                    "session_id": sid,
                    "cursor": g.cursor,
                    "turns": format!("{}/{}", g.budget.turns_used, g.budget.turns_max),
                    "tokens": format!("{}/{}", g.budget.tokens_used, g.budget.tokens_max),
                    "action": action,
                    "note": note,
                }));
            }
        }
        let text = if out.is_empty() {
            serde_json::json!({"ok": true, "watchdog": "没有 pursuing 的 goal"}).to_string()
        } else {
            serde_json::to_string_pretty(&out).unwrap()
        };
        println!("{text}");
        // 日志：--auto（定时器）时追加到 ~/.local/state/vibe-goal/goal-watchdog.log
        if auto {
            append_watchdog_log(now, &out, verbose);
        }
        // 结构化事件：默认只记非 ok（避免每 2 分钟刷 ok）；--verbose 时全部记录
        for v in &out {
            let action = v.get("action").and_then(|a| a.as_str()).unwrap_or("");
            if !verbose && action == "ok" {
                continue;
            }
            crate::goallog::log(
                "watchdog",
                v.get("note").and_then(|x| x.as_str()).unwrap_or(""),
                serde_json::json!({
                    "dir": v.get("dir").and_then(|x| x.as_str()).unwrap_or(""),
                    "goal_id": v.get("goal").and_then(|x| x.as_str()).unwrap_or(""),
                    "session_id": v.get("session_id").and_then(|x| x.as_str()).unwrap_or(""),
                    "session": v.get("session").and_then(|x| x.as_str()).unwrap_or(""),
                    "cursor": v.get("cursor").and_then(|x| x.as_str()).unwrap_or(""),
                    "action": action,
                    "note": v.get("note").and_then(|x| x.as_str()).unwrap_or(""),
                    "auto": auto,
                }),
            );
        }
        if max_iters != 0 && iter >= max_iters {
            return Ok(0);
        }
        std::thread::sleep(std::time::Duration::from_secs(30));
    }
}

/// watchdog 日志：只记有动作的条目（rebuilt/rotated/nudged/needs-human/dead/missing/失败），
/// 避免每 2 分钟写一堆 ok 把日志刷爆。
fn append_watchdog_log(now: i64, out: &[serde_json::Value], verbose: bool) {
    use std::io::Write as _;
    let interesting: Vec<&serde_json::Value> = out
        .iter()
        .filter(|v| verbose || v.get("action").and_then(|a| a.as_str()) != Some("ok"))
        .collect();
    if interesting.is_empty() {
        return;
    }
    let lg = crate::config::Config::load()
        .map(|c| c.logging)
        .unwrap_or_default();
    let path = crate::goallog::watchdog_log_path();
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    // 先按 watchdog_log_mb / watchdog_log_keep 轮转
    crate::events::rotate_file(&path, lg.watchdog_max_bytes(), lg.watchdog_log_keep);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let ts = crate::util::fmt_time(now);
        for v in interesting {
            let _ = writeln!(
                f,
                "[{ts}] {} {} {} {} — {}",
                v.get("dir").and_then(|x| x.as_str()).unwrap_or(""),
                v.get("session").and_then(|x| x.as_str()).unwrap_or(""),
                v.get("action").and_then(|x| x.as_str()).unwrap_or(""),
                v.get("cursor").and_then(|x| x.as_str()).unwrap_or(""),
                v.get("note").and_then(|x| x.as_str()).unwrap_or("")
            );
        }
    }
    // 总上限清理（goal.log + watchdog 日志）
    crate::goallog::enforce_total_cap(&crate::goallog::goal_log_path(), &lg);
}

/// `goal phase [list|next [说明]|note <说明>|skip [原因]|reset]`：阶段门控。
fn cmd_phase(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    let idx = active_task_index(&st).ok_or("没有正在执行的任务")?;
    let tid = st.tasks[idx].id.clone();
    let sub = rest.first().map(String::as_str).unwrap_or("list");
    let now = now_secs();
    if st.tasks[idx].phases.is_empty() {
        // 老任务/无阶段任务：first `next` 可补一套标准阶段（方便中途接入门控）
        if sub == "next" || sub == "add" {
            let template = methodology_phases("standard").unwrap_or_default();
            for (k, name) in template.iter().enumerate() {
                st.tasks[idx].phases.push(Phase {
                    name: (*name).to_string(),
                    status: if k == 0 {
                        "active".into()
                    } else {
                        "pending".into()
                    },
                    note: String::new(),
                    ts: now,
                });
            }
            if st.tasks[idx].methodology.is_empty() {
                st.tasks[idx].methodology = "standard".into();
            }
            push_history(&mut st, "phases-added", &tid);
            save_state(dir, &st)?;
            println!(
                "已为 {tid} 添加标准阶段：{}",
                render_phases_line(&st.tasks[idx])
            );
            return Ok(0);
        }
        println!(
            "任务 {tid} 没有阶段（老任务/未指定 --phases/--methodology）。用 `goal phase next` 补一套标准阶段。"
        );
        return Ok(0);
    }
    match sub {
        "list" => {
            let t = &st.tasks[idx];
            println!(
                "任务 {tid}（{}）阶段：",
                if t.methodology.is_empty() {
                    "未命名"
                } else {
                    &t.methodology
                }
            );
            for (i, p) in t.phases.iter().enumerate() {
                let mark = match p.status_eff() {
                    "passed" => "✓",
                    "skipped" => "⤼",
                    "active" => "▶",
                    _ => "·",
                };
                println!(
                    "  {mark} {} {}  {}{}",
                    i + 1,
                    p.name,
                    p.status_eff(),
                    if p.note.is_empty() {
                        String::new()
                    } else {
                        format!("  — {}", p.note)
                    }
                );
            }
            if let Some(i) = current_phase_index(t) {
                println!(
                    "当前阶段 {}/{}：{} — {}",
                    i + 1,
                    t.phases.len(),
                    t.phases[i].name,
                    phase_requirement(&t.phases[i].name)
                );
            } else {
                println!("所有阶段已完成（可以 `goal achieve`）");
            }
            Ok(0)
        }
        "next" | "pass" => {
            let all_flag = rest.iter().any(|a| a == "--all");
            let note = rest
                .get(1..)
                .map(|r| {
                    r.iter()
                        .filter(|x| x.as_str() != "--all")
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            if current_phase_index(&st.tasks[idx]).is_none() {
                return Err(format!("任务 {tid} 所有阶段已完成，无需再 phase next"));
            }
            if all_flag {
                let mut done: Vec<String> = Vec::new();
                let mut auto_review = false;
                let mut guard = 0usize;
                while let Some(cur) = current_phase_index(&st.tasks[idx]) {
                    guard += 1;
                    if guard > 32 {
                        return Err("phase next --all 推进次数异常（>32），已中止".into());
                    }
                    let cur_name = st.tasks[idx].phases[cur].name.clone();
                    // review 阶段缺产物时自动生成（--all 一站式收尾，省掉额外一次 goal review 往返）
                    if cur_name == "review" {
                        let rp = goal_dir(dir).join(format!("review-{tid}.md"));
                        if review_state_for(dir, &st.tasks[idx], &tid) == ReviewState::Missing {
                            let _ = std::fs::create_dir_all(goal_dir(dir));
                            let cur_clone = st.tasks[idx].clone();
                            let content = render_review(&st, &cur_clone, dir, &note, now);
                            write_atomic(&rp, &content)?;
                            auto_review = true;
                            push_history(
                                &mut st,
                                "review",
                                &format!("{tid}: （auto）phase next --all 自动生成审查产物"),
                            );
                        }
                    }
                    if let Some(msg) = phase_gate_check(&st.tasks[idx], &cur_name, &tid, dir, &note)
                    {
                        return Err(format!("阶段 {cur_name} 门控未通过：{msg}"));
                    }
                    let note_final = if note.is_empty() {
                        format!("passed（{}）", phase_requirement(&cur_name))
                    } else {
                        note.clone()
                    };
                    let next = phase_advance(&mut st.tasks[idx], &note_final, now);
                    mark_progress(&mut st);
                    push_history(
                        &mut st,
                        "phase-passed",
                        &format!(
                            "{tid} {cur_name} -> {}",
                            next.clone().unwrap_or_else(|| "done".into())
                        ),
                    );
                    done.push(cur_name.clone());
                }
                save_state(dir, &st)?;
                println!(
                    "任务 {tid} 阶段全部通过 ✓（{}）；{}",
                    done.join(" → "),
                    if auto_review {
                        "review 产物已自动生成；"
                    } else {
                        ""
                    }
                );
                println!(
                    "全部阶段完成，可以 `vibe-goal achieve`（或 `vibe-goal finish` 一站式收尾）。"
                );
                return Ok(0);
            }
            let cur = current_phase_index(&st.tasks[idx]).ok_or("所有阶段已完成")?;
            let cur_name = st.tasks[idx].phases[cur].name.clone();
            let cur_req = phase_requirement(&cur_name);
            // 门控：review 阶段必须先有 review 产物（review-Tx.md）；tdd 首步要求 validate 至少跑过一次
            let gate_block = phase_gate_check(&st.tasks[idx], &cur_name, &st.cursor, dir, &note);
            if let Some(msg) = gate_block {
                return Err(msg);
            }
            let note_final = if note.is_empty() {
                format!("passed（{cur_req}）")
            } else {
                note
            };
            let next = phase_advance(&mut st.tasks[idx], &note_final, now);
            mark_progress(&mut st);
            push_history(
                &mut st,
                "phase-passed",
                &format!(
                    "{tid} {cur_name} -> {}",
                    next.clone().unwrap_or_else(|| "done".into())
                ),
            );
            save_state(dir, &st)?;
            match next {
                Some(n) => println!(
                    "阶段 {cur_name} 已通过 ✓；下一阶段：{n} — {}（`vibe-goal phase next` 通过）",
                    phase_requirement(&n)
                ),
                None => {
                    println!("阶段 {cur_name} 已通过 ✓；全部阶段完成，可以 `vibe-goal achieve`。")
                }
            }
            Ok(0)
        }
        "note" => {
            let note = rest.get(1..).map(|r| r.join(" ")).unwrap_or_default();
            if note.trim().is_empty() {
                return Err("用法：vibe-goal phase note <说明>".into());
            }
            let name = phase_note(&mut st.tasks[idx], &note, now)?;
            save_state(dir, &st)?;
            println!("阶段 {name} 已记备注：{note}");
            Ok(0)
        }
        "skip" => {
            let reason = rest.get(1..).map(|r| r.join(" ")).unwrap_or_default();
            if reason.trim().is_empty() {
                return Err("skip 必须写理由：`vibe-goal phase skip \"原因\"`".into());
            }
            let cur = current_phase_index(&st.tasks[idx]).ok_or("所有阶段已完成")?;
            let cur_name = st.tasks[idx].phases[cur].name.clone();
            // 不可跳过的阶段：review/verify（低风险 light 任务除外，见 T3）
            if !phase_may_skip(&st.tasks[idx], &cur_name) {
                let tier = gate_for(&st.tasks[idx]);
                return Err(format!(
                    "阶段 {cur_name} 不允许跳过（kind={} risk={} → gate={}）：{}",
                    task_kind(&st.tasks[idx]),
                    task_risk(&st.tasks[idx]),
                    tier.label(),
                    if tier == GateTier::Strict {
                        "strict 门控下所有阶段都必须真正通过"
                    } else {
                        "审查/验证是交付质量的底线（低风险任务可在 task-add 时用 --risk low / --kind docs 放宽）"
                    }
                ));
            }
            let next = phase_skip(&mut st.tasks[idx], &reason, now)?;
            mark_progress(&mut st);
            push_history(
                &mut st,
                "phase-skipped",
                &format!("{tid} {cur_name}: {reason}"),
            );
            save_state(dir, &st)?;
            match next {
                Some(n) => println!(
                    "阶段 {cur_name} 已跳过（{reason}）；下一阶段：{n} — {}",
                    phase_requirement(&n)
                ),
                None => println!("阶段 {cur_name} 已跳过；全部阶段完成（可以 `goal achieve`）。"),
            }
            Ok(0)
        }
        "reset" => {
            for (k, p) in st.tasks[idx].phases.iter_mut().enumerate() {
                p.status = if k == 0 {
                    "active".into()
                } else {
                    "pending".into()
                };
                p.note.clear();
                p.ts = now;
            }
            push_history(&mut st, "phase-reset", &tid);
            save_state(dir, &st)?;
            println!("阶段已重置：{}", render_phases_line(&st.tasks[idx]));
            Ok(0)
        }
        other => Err(format!(
            "未知 phase 子命令 `{other}`（可用：list | next [说明] | note <说明> | skip <原因> | reset）"
        )),
    }
}

/// 某阶段是否允许跳过：由 gate_for(task) 分级决定。
/// strict（high/fix/security）任何阶段都不得跳过；standard 只有 review/verify 不可跳；light 只有 verify 不可跳。
fn phase_may_skip(t: &Task, phase: &str) -> bool {
    gate_for(t).may_skip_phase(phase)
}

/// 阶段通过前的额外门控：
/// - `review`：必须有审查产物（会话目录下 `.vibe-anchor/goal/sessions/<session_id>/review-<task>.md`，由 `goal review` 生成），
///   或在 `phase next` 时给出非空说明（说明查了什么）；
/// - `verify`：该任务必须有 validate 且最近连续通过 ≥1 轮（没有 validate 的任务不设此门）。
fn phase_gate_check(
    t: &Task,
    phase: &str,
    task_id: &str,
    dir: &Path,
    note: &str,
) -> Option<String> {
    match phase {
        "review" => {
            let p = goal_dir(dir).join(format!("review-{task_id}.md"));
            let strict = gate_for(t) == GateTier::Strict;
            match review_state_for(dir, t, task_id) {
                ReviewState::Fresh => return None,
                ReviewState::Stale => {
                    return Some(format!(
                        "阶段 review 的审查产物已过期：review-{task_id}.md 生成之后代码又改过（改动指纹不一致）。\
先重新运行 `vibe-goal review --note \"...\"` 再 `goal phase next`。"
                    ));
                }
                ReviewState::Legacy => return None,
                ReviewState::Missing => {}
            }
            if !strict && !note.trim().is_empty() {
                return None;
            }
            if strict {
                return Some(format!(
                    "阶段 review（{}门控）必须先有审查产物：运行 `vibe-goal review` 生成 {} 后再 `goal phase next`。",
                    gate_for(t).label(),
                    p.display()
                ));
            }
            Some(format!(
                "阶段 review 还没有审查产物：先运行 `vibe-goal review`（生成 {} 与 git diff 摘要），或 `goal phase next \"查了哪些点\"` 写明审查说明，再通过。",
                p.display()
            ))
        }
        "verify" => {
            if !t.validate.is_empty() && t.validate_passes == 0 {
                Some(format!(
                    "阶段 verify：还没有观察到 validate（`{}`）通过。先跑通测试（每轮 Stop hook 会自动跑一次）再 `goal phase next`。",
                    t.validate
                ))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// 改动指纹：git 工作区状态的稳定摘要（diff + untracked 列表 + HEAD）。非 git 目录返回 None。
/// 用于 review 新鲜度校验：review 生成时的指纹与当前不一致 → 说明 generate 之后代码又改过，需要重审。
pub(crate) fn worktree_fingerprint(dir: &Path) -> Option<String> {
    let run = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    };
    if run(&["rev-parse", "--is-inside-work-tree"])
        .as_deref()
        .map(str::trim)
        != Some("true")
    {
        return None;
    }
    let mut buf = String::new();
    buf.push_str(&run(&["rev-parse", "HEAD"]).unwrap_or_default());
    buf.push_str(&run(&["diff"]).unwrap_or_default());
    buf.push_str(&run(&["diff", "--cached"]).unwrap_or_default());
    // 未跟踪文件也算改动；但 goal 自己的 .vibe-anchor 运行状态（review/retro/handoff 等）不算代码改动
    let untracked = run(&["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
    for l in untracked.lines() {
        if !l.starts_with(".vibe-anchor/") {
            buf.push_str(l);
            buf.push('\n');
        }
    }
    Some(format!("{:016x}", {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in buf.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }))
}

/// review 产物的状态：
/// - Missing：没有 review-<task>.md；
/// - Fresh：存在且指纹（或时间戳）与当前工作区一致；
/// - Stale(旧指纹 → 新指纹)：review 之后工作区又改过，需要重新 review；
/// - 非 git 仓库时退化为 mtime 比较（review 早于任务最近 evidence/phase 变更 → stale）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewState {
    Missing,
    Fresh,
    Stale,
    /// 非 git 仓库：无法取指纹，按 mtime 近似
    Legacy,
}

/// 从 review 文件内容里解析生成的指纹行 `- 改动指纹：<hex>`。
pub fn parse_review_fingerprint(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("- 改动指纹：") {
            let v = rest.trim();
            if !v.is_empty() && v != "无（非 git 仓库）" {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// 判断任务 review 产物是否新鲜（纯函数：传入 review 文件内容 + 当前指纹 / mtime 值）。
/// `review_mtime` 与 `last_change_ts` 只用于非 git 仓库退化判断。
pub fn review_freshness(
    review_text: Option<&str>,
    current_fp: Option<&str>,
    review_mtime: i64,
    last_change_ts: i64,
) -> ReviewState {
    let text = match review_text {
        Some(t) => t,
        None => return ReviewState::Missing,
    };
    if let (Some(fp), Some(cur)) = (parse_review_fingerprint(text), current_fp) {
        if fp == cur {
            return ReviewState::Fresh;
        }
        return ReviewState::Stale;
    }
    // 非 git 仓库 / 老 review 无指纹：按时间戳近似
    if last_change_ts > 0 && review_mtime > 0 && review_mtime + 1 < last_change_ts {
        return ReviewState::Stale;
    }
    ReviewState::Legacy
}

/// 任务最近一次变更时间：evidence/phase 变更的最大 ts。
pub fn task_last_change_ts(t: &Task) -> i64 {
    let mut m = 0i64;
    for e in &t.evidence {
        m = m.max(e.ts);
    }
    for p in &t.phases {
        m = m.max(p.ts);
    }
    m
}

/// 读 review-<task>.md 的当前状态（结合磁盘内容与工作区指纹）。
pub(crate) fn review_state_for(dir: &Path, t: &Task, task_id: &str) -> ReviewState {
    let p = goal_dir(dir).join(format!("review-{task_id}.md"));
    let text = match std::fs::read_to_string(&p) {
        Ok(x) => x,
        Err(_) => return ReviewState::Missing,
    };
    let mtime = std::fs::metadata(&p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let fp = worktree_fingerprint(dir);
    review_freshness(Some(&text), fp.as_deref(), mtime, task_last_change_ts(t))
}

/// 取 git diff 摘要（非 git 目录返回说明而不是报错）。
fn git_diff_summary(dir: &Path) -> String {
    let run = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    };
    let inside = run(&["rev-parse", "--is-inside-work-tree"]);
    if inside.as_deref() != Some("true") {
        return "（非 git 仓库或无提交历史，跳过 diff 摘要）".into();
    }
    let mut s = String::new();
    if let Some(branch) = run(&["rev-parse", "--abbrev-ref", "HEAD"]) {
        s.push_str(&format!("当前分支：{}\n", branch));
    }
    if let Some(stat) = run(&["diff", "--stat"]) {
        if stat.trim().is_empty() {
            s.push_str("git diff --stat：（工作区干净，无未提交改动）\n");
        } else {
            s.push_str(&format!("git diff --stat：\n```\n{}\n```\n", stat));
        }
    }
    if let Some(st) = run(&["status", "--short"]) {
        let lines: Vec<&str> = st.lines().take(40).collect();
        if lines.is_empty() {
            s.push_str("git status --short：（干净）\n");
        } else {
            s.push_str(&format!(
                "git status --short（前 40 行）：\n```\n{}\n```\n",
                lines.join("\n")
            ));
        }
    }
    if let Some(log) = run(&["log", "--oneline", "-5"]) {
        if !log.trim().is_empty() {
            s.push_str(&format!("最近提交：\n```\n{}\n```\n", log));
        }
    }
    s
}

/// 任务类型的中文说明（审查单/复盘里先写人话，英文枚举值放括号里）。
fn kind_cn(kind: &str) -> &'static str {
    match kind {
        "feat" => "功能开发",
        "fix" => "缺陷修复",
        "refactor" => "重构",
        "docs" => "文档",
        "chore" => "杂务",
        "test" => "测试",
        "perf" => "性能优化",
        "security" => "安全加固",
        _ => "其他",
    }
}

/// 风险等级的中文说明。
fn risk_cn(risk: &str) -> &'static str {
    match risk {
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        _ => "中",
    }
}

/// 门控等级的中文解释（与 GateTier 的语义保持一致）。
fn gate_explain(tier: GateTier) -> &'static str {
    match tier {
        GateTier::Strict => {
            "高风险或缺陷修复任务：所有阶段都必须真正通过、不允许跳过，审查不可跳过"
        }
        GateTier::Standard => "默认强度：按标准阶段流程推进，审查和验证阶段不可跳过",
        GateTier::Light => "轻量流程：低风险或文档类任务只走必要阶段，验证阶段不可跳过",
    }
}

/// 任务阶段是否全部走完（没有阶段视为已完成）。
fn phases_all_passed(t: &Task) -> bool {
    t.phases
        .iter()
        .all(|p| matches!(p.status_eff(), "passed" | "skipped"))
}

/// 方法论是否有效的判断（复盘用）：只能基于任务自己的完成情况给出 有效 / 无效 / 无明显差异。
fn methodology_verdict(t: &Task) -> &'static str {
    if t.status == "blocked" {
        return "无效";
    }
    let crit_ok = covered_criteria(t).len() >= t.criteria.len();
    let val_ok = t.validate.is_empty() || t.validate_passes >= t.min_validate_rounds_eff();
    if t.status == "achieved" && crit_ok && val_ok && phases_all_passed(t) {
        "有效"
    } else {
        "无明显差异"
    }
}

/// 审查清单（正确性/边界/回归/测试/证据），与任务验收标准绑定。
pub fn render_review(st: &GoalState, t: &Task, dir: &Path, note: &str, now: i64) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "# 审查记录：{}（{}）\n\n",
        task_label(t),
        crate::util::fmt_time(now)
    ));
    // 结论置顶：先给审查结论，再给现状（用完整中文句子说明任务性质与门控），最后才是清单与证据。
    out.push_str("## 结论\n\n");
    if !note.trim().is_empty() {
        out.push_str(&format!("审查结论：{}\n\n", note.trim()));
        // needs-change 明确写进文件，方便复核时一眼看到「结论要求改」
        if note.to_lowercase().contains("needs-change") || note.contains("需要改") {
            out.push_str("本次结论是 **needs-change（需要改）**：按下方「质询待办」补齐后再重新 review。\n\n");
        }
    } else {
        out.push_str("审查结论：（待填：approve / needs-change + 说明）\n\n");
    }
    // 质询待办置顶：不对应/部分对应的标题目录最先出现，避免埋在长文里被忽略
    let todos = quorum_todos(t, dir);
    if !todos.is_empty() {
        out.push_str("## 质询待办（先补这些再交付）\n\n");
        for td in &todos {
            out.push_str(&format!("- {td}\n"));
        }
        out.push('\n');
    }
    out.push_str("## 现状\n\n");
    {
        let kind = task_kind(t);
        let risk = task_risk(t);
        let gate = gate_for(t);
        out.push_str(&format!(
            "这是一个{}（{}）任务，风险等级为「{}（{}）」，因此门控等级是{}（{}）：{}。\n",
            kind_cn(&kind),
            kind,
            risk_cn(&risk),
            risk,
            gate_cn(gate),
            gate.label(),
            gate_explain(gate)
        ));
        if t.methodology.is_empty() {
            out.push_str("任务没有指定方法论，按默认流程执行。\n");
        } else {
            let desc = methodology_desc(&t.methodology);
            if desc.is_empty() {
                out.push_str(&format!(
                    "任务采用的方法是{}（{}）。\n",
                    methodology_cn(&t.methodology),
                    t.methodology
                ));
            } else {
                out.push_str(&format!(
                    "任务采用的方法是{}（{}）：{}。\n",
                    methodology_cn(&t.methodology),
                    t.methodology,
                    desc
                ));
            }
        }
        match current_phase_index(t) {
            Some(i) => out.push_str(&format!(
                "当前进行到「{}」阶段（{}，第 {}/{} 个），任务状态是{}（{}）。\n",
                phase_cn(&t.phases[i].name),
                t.phases[i].name,
                i + 1,
                t.phases.len(),
                task_status_cn(&t.status),
                t.status
            )),
            None => out.push_str(&format!(
                "任务没有设置阶段流程，任务状态是{}（{}）。\n",
                task_status_cn(&t.status),
                t.status
            )),
        }
        out.push_str(&format!(
            "记录生成时间：{}。\n\n",
            crate::util::fmt_time(now)
        ));
    }
    out.push_str("## 改动摘要（git）\n\n");
    match worktree_fingerprint(dir) {
        Some(fp) => out.push_str(&format!("- 改动指纹：{fp}\n\n")),
        None => out.push_str("- 改动指纹：无（非 git 仓库）\n\n"),
    }
    out.push_str(&git_diff_summary(dir));
    out.push('\n');
    out.push_str("## 审查清单（逐项核对后勾选）\n\n");
    out.push_str("- [ ] 正确性：每条验收标准都有对应的代码/行为改动，不是只改了测试或文档\n");
    out.push_str("- [ ] 边界与错误处理：空输入/多候选/失败/超时等边界已覆盖\n");
    out.push_str("- [ ] 回归：跑全量测试（不是只跑新测试），相邻功能/调用方没被破坏\n");
    out.push_str("- [ ] 测试覆盖：新增或修改的行为有对应测试；修 bug 带回归测试\n");
    out.push_str("- [ ] 证据对应：每条验收标准的证据能落到文件:行号/命令/真实输出\n");
    out.push_str("- [ ] 无遗留：没有 TODO / 调试输出 / 未验证的「应该可以」\n");
    out.push_str("- [ ] 风险：高风险改动有回滚点/说明；安全项（密钥/注入/越权）已检查\n\n");
    out.push_str("## 标准-证据对照表（质询结论）\n\n");
    if t.criteria.is_empty() {
        out.push_str("（无显式标准，质询不适用）\n\n");
    } else {
        let vs = quorum_audit(t, dir);
        out.push_str("| # | 验收标准 | 质询结论 | 对应证据摘要 |\n");
        out.push_str("|---|----------|----------|--------------|\n");
        for v in &vs {
            let ev = if v.best_evidence.is_empty() {
                "（无）".to_string()
            } else {
                v.best_evidence.replace('|', "\\|")
            };
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                v.criterion,
                truncate_title(&v.text, 60).replace('|', "\\|"),
                v.verdict.label(),
                ev
            ));
        }
        for v in vs.iter().filter(|v| !v.missing.is_empty()) {
            out.push_str(&format!(
                "- #{} 缺什么：{}\n",
                v.criterion,
                v.missing.join("；")
            ));
        }
        out.push('\n');
    }

    out.push_str("## 验收标准与当前证据\n\n");
    if t.criteria.is_empty() {
        out.push_str("（无显式标准）\n");
    } else {
        for (i, c) in t.criteria.iter().enumerate() {
            let n = i + 1;
            let evs: Vec<&str> = t
                .evidence
                .iter()
                .filter(|e| e.criterion == n)
                .map(|e| e.note.as_str())
                .collect();
            out.push_str(&format!(
                "- [{}] #{} {}\n",
                if evs.is_empty() { " " } else { "x" },
                n,
                c
            ));
            let uniq = dedup_evidence_notes(evs.iter().copied());
            let skipped = evs.len() - uniq.len();
            for e in uniq {
                push_evidence_item(&mut out, "  - 证据：", e, 300, "    ", "（空）");
            }
            if skipped > 0 {
                out.push_str(&format!("  - （另有 {skipped} 条重复证据已省略）\n"));
            }
        }
    }
    let covered = covered_criteria(t).len();
    let total = t.criteria.len();
    out.push_str("\n## 审查参考\n\n");
    out.push_str(&format!(
        "当前状态：{total} 条验收标准里有 {covered} 条已经有证据，证据共 {} 条，validate 连续通过 {} 轮。\n",
        t.evidence.len(),
        t.validate_passes
    ));
    out.push_str(
        "需要人工确认的是：上方审查清单的勾选项目前都还没有勾，是否通过以审查结论为准；高风险改动请对照清单确认回滚点。\n",
    );
    out.push_str("\n> 审查发现问题时不要 approve；修完再重新 `goal review`。\n");
    let path = docs_suggested_path(st, Some(t), now);
    out.push_str(&docs_placement_lines(true, &path));
    let _ = st;
    out
}

/// `goal review [--note <结论>]`：生成 review-<task>.md（git diff 摘要 + 审查清单 + 标准证据）。
fn cmd_review(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    let idx = active_task_index(&st).ok_or("没有正在执行的任务")?;
    let tid = st.tasks[idx].id.clone();
    let note = arg_value(rest, "--note")
        .or_else(|| arg_value(rest, "-n"))
        .unwrap_or_default();
    let now = now_secs();
    let text = render_review(&st, &st.tasks[idx], dir, &note, now);
    let p = goal_dir(dir).join(format!("review-{tid}.md"));
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 goal 目录失败：{e}"))?;
    }
    write_atomic(&p, &text).map_err(|e| format!("写审查记录失败：{e}"))?;
    if !note.trim().is_empty() {
        push_history(&mut st, "review", &format!("{tid}: {}", note.trim()));
        save_state(dir, &st)?;
    }
    mark_progress(&mut st);
    save_state(dir, &st)?;
    println!("审查记录已生成：{}", p.display());
    if !note.trim().is_empty() {
        println!("审查结论：{}", note.trim());
    } else {
        println!("提示：可用 `goal review --note \"approve：重点查了 X/Y\"` 记录结论。");
    }
    Ok(0)
}

/// 复盘「做了什么」里每个任务的一句话结果说明（不是证据流水账）。
fn retro_done_line(t: &Task) -> String {
    let desc = one_line_text(&t.description, 100);
    let desc = desc.trim_end_matches(['。', '.', '；', ';']).to_string();
    let what = if desc.is_empty() {
        format!("- {}：已完成，可以直接交付使用。", task_label(t))
    } else {
        format!("- {}：已完成，结果是{desc}。", task_label(t))
    };
    let cov = if t.criteria.is_empty() {
        "没有显式验收标准".to_string()
    } else {
        format!(
            "{}/{} 条验收标准有证据",
            covered_criteria(t).len(),
            t.criteria.len()
        )
    };
    let val = if t.validate.is_empty() {
        "没有设置 validate".to_string()
    } else {
        format!(
            "validate 连续通过 {}/{} 轮",
            t.validate_passes,
            t.min_validate_rounds_eff()
        )
    };
    let how = if t.auto_achieved {
        "自动验收"
    } else {
        "人工确认完成"
    };
    format!("{what}（{cov}，{val}，{how}）\n")
}

/// 复盘（retro）：
/// - 结论：先给一句话结论（状态、完成数、预算、有没有卡点）
/// - 预算利用率：先给判断句，再给三轴数字
/// - 做了什么：每个已完成任务一句结果说明（不是证据流水账）
/// - 卡在哪：阻塞 / validate 失败 / 自动暂停 / 上下文溢出的记录
/// - 下次如何避免：针对卡点的改进建议
/// - 方法论是否有效：明确判断「有效 / 无效 / 无明显差异」并说明依据
pub fn render_retro(st: &GoalState, now: i64) -> String {
    let mut out = String::new();
    out.push_str(&format!("# vibe-goal 复盘（retro）：{}\n\n", st.goal_id));
    out.push_str(&format!("- 目标：{}\n", one_line_text(&st.mission, 160)));
    out.push_str(&format!("- 状态：{}\n", lifecycle_cn(&st.lifecycle)));
    let turns_max = if st.budget.turns_max == 0 {
        "∞".to_string()
    } else {
        st.budget.turns_max.to_string()
    };
    out.push_str(&format!(
        "- 耗时：{:.1} 分钟；轮次：{}/{}\n\n",
        elapsed_secs(st, now) as f64 / 60.0,
        st.budget.turns_used,
        turns_max
    ));
    let done: Vec<&Task> = st.tasks.iter().filter(|t| t.status == "achieved").collect();
    let blocked: Vec<&Task> = st.tasks.iter().filter(|t| t.status == "blocked").collect();
    let fail_cnt = st
        .history
        .iter()
        .filter(|h| h.event == "validate-failed")
        .count();
    let rotate_cnt = st.history.iter().filter(|h| h.event == "rotate").count();
    let stall_cnt = st
        .history
        .iter()
        .filter(|h| h.event == "auto-paused")
        .count();
    let had_fail = fail_cnt > 0;
    let had_rotate = rotate_cnt > 0;
    let had_stall = stall_cnt > 0;

    // 结论：先说这件事整体怎么样，再展开细节。
    out.push_str("## 结论\n\n");
    {
        let mut c = format!(
            "目标「{}」目前处于「{}」状态，{} 个任务里完成了 {} 个，耗时 {:.1} 分钟、用了 {}/{} 轮。",
            one_line_text(&st.mission, 60),
            lifecycle_cn(&st.lifecycle),
            st.tasks.len(),
            done.len(),
            elapsed_secs(st, now) as f64 / 60.0,
            st.budget.turns_used,
            turns_max
        );
        if !blocked.is_empty() {
            c.push_str(&format!(
                "有 {} 个任务被阻塞（{}），需要先解决阻塞。",
                blocked.len(),
                blocked
                    .iter()
                    .map(|t| task_label(t))
                    .collect::<Vec<_>>()
                    .join("、")
            ));
        } else if had_fail || had_rotate || had_stall {
            let mut parts: Vec<String> = Vec::new();
            if had_fail {
                parts.push(format!("validate 失败 {fail_cnt} 次"));
            }
            if had_rotate {
                parts.push(format!("上下文溢出 rotate {rotate_cnt} 次"));
            }
            if had_stall {
                parts.push(format!("长时间无进展自动暂停 {stall_cnt} 次"));
            }
            c.push_str(&format!(
                "过程中{}，需要回看这些卡点，具体见下面「卡在哪」。",
                parts.join("、")
            ));
        } else {
            c.push_str("整个过程没有阻塞、validate 失败或停顿记录，流程顺畅。");
        }
        out.push_str(&c);
        out.push_str("\n\n");
    }

    // 预算利用率：结论先行，数字明细在后。
    {
        let (_, lines, verdict) = budget_efficiency_lines(st, now);
        out.push_str("## 预算利用率\n\n");
        out.push_str(&verdict);
        out.push_str("\n\n");
        for l in &lines {
            out.push_str(l);
            out.push('\n');
        }
        out.push('\n');
    }

    out.push_str("## 做了什么\n\n");
    if done.is_empty() {
        out.push_str("（还没有完成的任务）\n");
    } else {
        for t in &done {
            out.push_str(&retro_done_line(t));
        }
    }
    out.push_str("\n## 卡在哪\n\n");
    let mut facts: Vec<String> = Vec::new();
    for t in &st.tasks {
        if t.status == "blocked" {
            facts.push(format!(
                "- 任务阻塞：{}，原因是{}",
                task_label(t),
                t.block_reason
            ));
        }
    }
    for h in &st.history {
        match h.event.as_str() {
            "validate-failed" => facts.push(format!(
                "- validate 失败过：{}（{}）",
                h.note,
                crate::util::fmt_time(h.ts)
            )),
            "auto-paused" => facts.push(format!("- 长时间无进展，自动暂停：{}", h.note)),
            "rotate" => facts.push(format!("- 上下文溢出触发 rotate：{}", h.note)),
            "task-blocked" | "task-blocked(tag)" => facts.push(format!("- 任务阻塞：{}", h.note)),
            _ => {}
        }
    }
    let mut seen_facts = std::collections::HashSet::new();
    facts.retain(|f| seen_facts.insert(f.clone()));
    if facts.is_empty() {
        out.push_str("（没有阻塞或失败记录）\n");
    } else {
        for s in facts.iter().take(20) {
            out.push_str(s);
            out.push('\n');
        }
    }
    if !blocked.is_empty() {
        out.push_str(
            "\n有任务被阻塞：先按上面写的原因复现阻塞；若原因还只是猜测，先查证再解阻。\n",
        );
    }
    out.push_str("\n## 下次如何避免\n\n");
    let mut tips: Vec<String> = Vec::new();
    if had_fail {
        tips.push(
            "validate 失败不要连着重跑：先读失败输出、最小复现，再改；改完跑全量确认无回归。"
                .to_string(),
        );
    }
    if had_rotate {
        tips.push(
            "任务拆得再小一点，单个任务完成即落证据或收尾；长任务中途先写 handoff 关键结论，减少上下文依赖。"
                .to_string(),
        );
    }
    if had_stall {
        tips.push(
            "连续几轮无进展就换方案或缩小范围：读源码、写最小复现，必要时 `goal block` 明确卡点，别空转。"
                .to_string(),
        );
    }
    if !blocked.is_empty() {
        tips.push("阻塞任务先单独查清原因并解决，再继续推进剩下的任务。".to_string());
    }
    if tips.is_empty() {
        tips.push(
            "流程顺畅：保持「调研→方案→（测试先行）→实现→审查→验证→回顾」的节奏，继续给小任务配验收标准和 validate。"
                .to_string(),
        );
        tips.push(
            "可考虑把重复出现的人工步骤固化成 methodology 模板或 validate 命令。".to_string(),
        );
    }
    for t in &tips {
        out.push_str(&format!("- {}\n", t));
    }
    out.push_str("\n## 方法论是否有效\n\n");
    let with_method: Vec<&Task> = st
        .tasks
        .iter()
        .filter(|t| !t.methodology.is_empty())
        .collect();
    if with_method.is_empty() {
        out.push_str("判断：本 goal 没有指定方法论，无法比较效果，记为「无明显差异」。下次可给任务加 `--methodology tdd|debug|refactor|review`，让阶段门控自动引导。\n");
    } else {
        let verdicts: Vec<(&Task, &str)> = with_method
            .iter()
            .map(|t| (*t, methodology_verdict(t)))
            .collect();
        let count = |want: &str| verdicts.iter().filter(|(_, v)| *v == want).count();
        let (eff, inval, neutral) = (count("有效"), count("无效"), count("无明显差异"));
        let head = if eff == verdicts.len() {
            format!(
                "总体判断：方法论有效（{} 个已指定方法论的任务全部有效）。",
                eff
            )
        } else if inval > 0 {
            format!(
                "总体判断：该方法论部分无效（{} 个任务里 {} 个有效、{} 个无效、{} 个无明显差异）。",
                verdicts.len(),
                eff,
                inval,
                neutral
            )
        } else if eff > 0 && neutral > 0 {
            format!(
                "总体判断：方法论对已收尾的任务有效，对还没收尾的任务暂时看不出差别（{} 个任务里 {} 个有效、{} 个暂无法判断）。",
                verdicts.len(),
                eff,
                neutral
            )
        } else {
            format!(
                "总体判断：方法论目前看不出明显效果，记为「无明显差异」（{}）。",
                verdicts
                    .iter()
                    .map(|(t, v)| {
                        format!(
                            "{} 用{}（{}）{v}",
                            t.id,
                            methodology_cn(&t.methodology),
                            t.methodology
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("；")
            )
        };
        out.push_str(&format!("{head}\n"));
        for t in with_method.iter().take(10) {
            let v = methodology_verdict(t);
            let phases = render_phases_line_cn(t);
            let cov = covered_criteria(t).len();
            let tot = t.criteria.len();
            let need = t.min_validate_rounds_eff();
            let method = format!("{}（{}）", methodology_cn(&t.methodology), t.methodology);
            let reason = match v {
                "有效" => format!(
                    "这个任务走完了全部阶段（{}），{cov}/{tot} 条验收标准有证据，validate 连续通过 {}/{need} 轮，任务已达成。",
                    phases, t.validate_passes
                ),
                "无效" => format!(
                    "这个任务处于阻塞状态，没能靠这套流程推动它完成（阶段 {}，证据 {} 条）。",
                    if phases.is_empty() {
                        "无".into()
                    } else {
                        phases
                    },
                    t.evidence.len()
                ),
                _ => format!(
                    "这个任务还没收尾（状态{}，阶段 {}，{cov}/{tot} 条验收标准有证据，validate 连续通过 {}/{need} 轮），暂时看不出方法论是否有效。",
                    task_status_cn(&t.status),
                    if phases.is_empty() {
                        "无".into()
                    } else {
                        phases
                    },
                    t.validate_passes
                ),
            };
            out.push_str(&format!(
                "- {} 用{method}（{}门控）：{}。{}\n",
                t.id,
                gate_cn(gate_for(t)),
                v,
                reason
            ));
        }
    }
    out.push_str("\n## 过程统计\n\n");
    let mut cnt: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for h in &st.history {
        *cnt.entry(h.event.as_str()).or_insert(0) += 1;
    }
    if cnt.is_empty() {
        out.push_str("（无 history）\n");
    } else {
        for (k, v) in cnt.iter().take(30) {
            out.push_str(&format!("- {}：{v}\n", event_cn(k)));
        }
    }
    let path = docs_suggested_path(st, None, now);
    out.push_str(&docs_placement_lines(false, &path));
    out
}

/// 单个验收检查项（goal verify 与 report 的「验收自检」共用）。
#[derive(Debug, Clone)]
pub struct CheckItem {
    pub name: String,
    pub pass: bool,
    pub detail: String,
}

/// 不依赖磁盘的验收自检（report 渲染用）：阶段 / 证据 / validate / strict 门控 / 审查阶段是否已过。
pub fn static_verify_checks(st: &GoalState, idx: usize) -> Vec<CheckItem> {
    let t = &st.tasks[idx];
    let mut items = Vec::new();
    let push = |items: &mut Vec<CheckItem>, name: &str, pass: bool, detail: String| {
        items.push(CheckItem {
            name: name.to_string(),
            pass,
            detail,
        });
    };
    push(
        &mut items,
        "阶段",
        phases_done(t),
        if t.phases.is_empty() {
            "无阶段".into()
        } else {
            render_phases_line(t)
        },
    );
    let missing: Vec<usize> = (1..=t.criteria.len())
        .filter(|n| !t.evidence.iter().any(|e| e.criterion == *n))
        .collect();
    let has_ev = t.criteria.is_empty()
        || (missing.is_empty() && t.evidence.iter().any(|e| e.criterion >= 1));
    push(
        &mut items,
        "证据",
        has_ev,
        if t.criteria.is_empty() {
            "无标准".into()
        } else if missing.is_empty() {
            format!("{}/{}", t.criteria.len(), t.criteria.len())
        } else {
            format!("缺 {:?}", missing)
        },
    );
    if t.validate.is_empty() {
        push(&mut items, "validate", false, "无 validate".into());
    } else if let Some(msg) = validate_rounds_gate(t) {
        push(&mut items, "validate", false, msg);
    } else {
        push(
            &mut items,
            "validate",
            true,
            format!("{}/{} 轮", t.validate_passes, t.min_validate_rounds_eff()),
        );
    }
    if t.phases.iter().any(|p| p.name == "review") {
        let passed = t.phases.iter().any(|p| p.name == "review" && p.satisfied());
        push(&mut items, "审查", passed, "review 阶段已过".into());
    }
    if gate_for(t) == GateTier::Strict {
        let skipped = t.phases.iter().any(|p| p.status_eff() == "skipped");
        let reg_bad = t
            .phases
            .iter()
            .any(|p| p.name == "regression" && p.status_eff() != "passed");
        push(
            &mut items,
            "strict",
            !skipped && !reg_bad,
            "阶段全过+regression".into(),
        );
    }
    items
}

/// 对指定任务（或当前 cursor 任务）做一次验收自检：不改任何状态，只汇总 PASS/FAIL。
pub fn verify_checks(st: &GoalState, idx: usize, dir: &Path) -> Vec<CheckItem> {
    let t = &st.tasks[idx];
    let mut items = Vec::new();
    let push = |items: &mut Vec<CheckItem>, name: &str, pass: bool, detail: String| {
        items.push(CheckItem {
            name: name.to_string(),
            pass,
            detail,
        });
    };
    // 1) 阶段
    if t.phases.is_empty() {
        push(&mut items, "阶段", true, "无阶段（未指定方法论）".into());
    } else {
        let cur = current_phase_index(t);
        push(
            &mut items,
            "阶段",
            phases_done(t),
            if phases_done(t) {
                format!("全部完成：{}", render_phases_line(t))
            } else {
                format!(
                    "未完成：{}（当前 {}）",
                    render_phases_line(t),
                    cur.map(|i| t.phases[i].name.clone()).unwrap_or_default()
                )
            },
        );
    }
    // 2) 验收标准证据
    if t.criteria.is_empty() {
        push(
            &mut items,
            "验收证据",
            false,
            "没有验收标准（无法核对）".into(),
        );
    } else {
        let missing: Vec<usize> = (1..=t.criteria.len())
            .filter(|n| !t.evidence.iter().any(|e| e.criterion == *n))
            .collect();
        let bad: Vec<String> = t
            .evidence
            .iter()
            .filter(|e| e.criterion >= 1)
            .filter_map(|e| evidence_quality(&e.note).err())
            .collect();
        let pass =
            missing.is_empty() && t.evidence.iter().any(|e| e.criterion >= 1) && bad.is_empty();
        let detail = if pass {
            format!(
                "{}/{} 条标准都有证据（共 {} 条，质量校验通过）",
                t.criteria.len(),
                t.criteria.len(),
                t.evidence.len()
            )
        } else {
            let mut parts = Vec::new();
            if !missing.is_empty() {
                parts.push(format!("缺少证据的标准：{:?}", missing));
            }
            if t.evidence.iter().all(|e| e.criterion == 0) {
                parts.push("没有任何 criterion≥1 的证据".into());
            }
            if !bad.is_empty() {
                parts.push(format!("{} 条证据质量不合格：{}", bad.len(), bad[0]));
            }
            parts.join("；")
        };
        push(&mut items, "验收证据", pass, detail);
        let qerrs = task_evidence_errors(t, dir);
        let qbad = t
            .evidence
            .iter()
            .filter(|e| e.criterion >= 1 && evidence_quality(&e.note).is_err())
            .count();
        let dup = t
            .evidence
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                t.evidence.iter().enumerate().any(|(j, o)| {
                    j != *i
                        && e.criterion >= 1
                        && evidence_fingerprint(&o.note) == evidence_fingerprint(&e.note)
                        && !evidence_fingerprint(&e.note).is_empty()
                })
            })
            .count();
        push(
            &mut items,
            "证据质量/去重",
            qerrs.is_empty(),
            if qerrs.is_empty() {
                format!("{} 条证据锚点/质量/去重均通过", t.evidence.len())
            } else {
                format!(
                    "质量不合格 {} 条，疑似重复 {} 条：{}",
                    qbad,
                    dup,
                    qerrs.join("；")
                )
            },
        );
    }
    // 3) validate 轮数
    if t.validate.is_empty() {
        push(&mut items, "validate", false, "没有 validate 命令".into());
    } else if let Some(msg) = validate_rounds_gate(t) {
        push(&mut items, "validate", false, msg);
    } else {
        push(
            &mut items,
            "validate",
            true,
            format!(
                "`{}` 连续通过 {}/{} 轮{}",
                t.validate,
                t.validate_passes,
                t.min_validate_rounds_eff(),
                if t.validate_fail_count > 0 {
                    format!(
                        "（失败重试 {} 次，退避剩余 {}s）",
                        t.validate_fail_count,
                        validate_backoff_remaining(t, now_secs())
                    )
                } else {
                    String::new()
                }
            ),
        );
    }
    // 4) 审查产物（有 review 阶段或有 review 文件的任务才查）
    let review_phase = t.phases.iter().any(|p| p.name == "review");
    if review_phase {
        let rs = review_state_for(dir, t, &t.id);
        let (pass, detail) = match rs {
            ReviewState::Fresh => (true, "review 产物存在且新鲜".to_string()),
            ReviewState::Missing => (
                false,
                "缺少 review-<task>.md（跑 `goal review`）".to_string(),
            ),
            ReviewState::Stale => (
                false,
                "review 产物已过期（review 后工作区又改过，需重新 review）".to_string(),
            ),
            ReviewState::Legacy => (
                true,
                "review 产物存在（非 git 目录，无法比对指纹）".to_string(),
            ),
        };
        push(&mut items, "审查产物", pass, detail);
    }
    // 5) 分级门控（strict）
    if gate_for(t) == GateTier::Strict {
        let skipped: Vec<String> = t
            .phases
            .iter()
            .filter(|p| p.status_eff() == "skipped")
            .map(|p| p.name.clone())
            .collect();
        let reg_bad = t
            .phases
            .iter()
            .any(|p| p.name == "regression" && p.status_eff() != "passed");
        let pass = skipped.is_empty() && !reg_bad;
        push(
            &mut items,
            "strict 门控",
            pass,
            if pass {
                "所有阶段 passed，regression 已通过".into()
            } else if !skipped.is_empty() {
                format!("strict 不允许跳过阶段：{:?}", skipped)
            } else {
                "regression 阶段未通过".into()
            },
        );
    }
    items
}

/// 运行审计（goal audit）：预算利用率、任务耗时/证据/validate/分级、停滞/失败/rotate 次数。
#[derive(Debug, Clone, serde::Serialize)]
pub struct GoalAudit {
    pub goal_id: String,
    pub lifecycle: String,
    pub generated_at: i64,
    pub turns: AxisAudit,
    pub tokens: AxisAudit,
    pub minutes: AxisAudit,
    pub tasks: Vec<TaskAudit>,
    pub counts: std::collections::BTreeMap<String, usize>,
    pub auto_achieved_tasks: Vec<String>,
    pub human_achieved_tasks: Vec<String>,
    pub evidence_total: usize,
    pub validate_failed_total: usize,
    pub rotate_total: usize,
    pub stall_warn_total: usize,
    /// 质量摘要：证据合格率（小数点百分比 0-100）
    pub evidence_quality_pct: u64,
    pub action_fail_count: u32,
    /// 重复证据条数（跨 criterion/同 criterion 指纹重复）
    pub duplicate_evidence_total: usize,
    /// 有效验收覆盖：达到质量/锚点校验的 criterion 数 / 总 criteria 数
    pub valid_criteria_covered: usize,
    pub criteria_total: usize,
    /// 自动记录证据数 / 人工证据数
    pub auto_evidence: usize,
    pub human_evidence: usize,
    /// 无产出轮次（turns_used - 自上次进展后的实质动作轮无法精确算，这里给进展率）
    pub turns_since_progress: u32,
    /// token 效率：每条证据平均花费 token（tokens_used / 证据条数；0 证据为 0）
    pub tokens_per_evidence: u64,
    /// token 效率：每个已完成任务平均花费 token
    pub tokens_per_task: u64,
    /// 上下文峰值 token 数（本次 goal / rotate 以来）
    pub context_peak_tokens: u64,
    /// 最近一次请求的上下文 token 数
    pub context_tokens: u64,
    /// 被去重的重复 assistant 记录条数（token 计量修正）
    pub deduped_records: u64,
    /// 全部任务的模型往返总数 / 工具调用总数（已记到任务头上的部分）
    pub model_calls_total: u64,
    pub tool_calls_total: u64,
    /// 平均每往返上下文 token 数（总上下文累计 / 总往返数；token 成本的主要乘数）
    pub avg_context_per_call: u64,
    /// 平均每往返工具调用数（>1 说明一轮里批量做了多件事，越低越费 token）
    pub tools_per_call: f64,
}

/// 单个任务的「每往返平均上下文」（没有往返记录为 0）。
pub(crate) fn avg_context_per_call(t: &Task) -> u64 {
    if t.model_calls == 0 {
        0
    } else {
        t.context_sum_tokens / t.model_calls
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AxisAudit {
    pub used: u64,
    pub max: u64,
    pub pct: Option<u64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TaskAudit {
    pub id: String,
    pub title: String,
    pub status: String,
    pub kind: String,
    pub risk: String,
    pub gate: String,
    pub methodology: String,
    pub phases_passed: usize,
    pub phases_total: usize,
    pub evidence: usize,
    pub validate_passes: u32,
    pub min_validate_rounds: u32,
    pub validate_fail_count: u32,
    pub auto_achieved: bool,
    pub block_reason: String,
    /// 模型往返次数 / 工具调用次数 / 每往返平均上下文（token 成本 ≈ 往返 × 上下文）
    pub model_calls: u64,
    pub tool_calls: u64,
    pub avg_context_per_call: u64,
}

pub fn build_audit(st: &GoalState, now: i64) -> GoalAudit {
    let b = &st.budget;
    let (pt, pk, pm) = budget_pct(st, now);
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for h in &st.history {
        *counts.entry(h.event.clone()).or_insert(0) += 1;
    }
    let tasks: Vec<TaskAudit> = st
        .tasks
        .iter()
        .map(|t| TaskAudit {
            id: t.id.clone(),
            title: t.title.chars().take(40).collect(),
            status: t.status.clone(),
            kind: task_kind(t),
            risk: task_risk(t),
            gate: gate_for(t).label().to_string(),
            methodology: if t.methodology.is_empty() {
                "—".into()
            } else {
                t.methodology.clone()
            },
            phases_passed: t.phases.iter().filter(|p| p.satisfied()).count(),
            phases_total: t.phases.len(),
            evidence: t.evidence.len(),
            validate_passes: t.validate_passes,
            min_validate_rounds: t.min_validate_rounds_eff(),
            validate_fail_count: t.validate_fail_count,
            auto_achieved: t.auto_achieved,
            block_reason: t.block_reason.clone(),
            model_calls: t.model_calls,
            tool_calls: t.tool_calls,
            avg_context_per_call: avg_context_per_call(t),
        })
        .collect();
    let auto_ah: Vec<String> = st
        .tasks
        .iter()
        .filter(|t| t.status == "achieved" && t.auto_achieved)
        .map(|t| t.id.clone())
        .collect();
    let human_ah: Vec<String> = st
        .tasks
        .iter()
        .filter(|t| t.status == "achieved" && !t.auto_achieved)
        .map(|t| t.id.clone())
        .collect();
    let evidence_total = st.tasks.iter().map(|t| t.evidence.len()).sum();
    let validate_failed_total = counts.get("validate-failed").copied().unwrap_or(0);
    let rotate_total = counts.get("rotate").copied().unwrap_or(0);
    let stall_warn_total = st.turns_since_progress as usize;
    // 质量摘要：按 evidence_quality(纯格式) 统计合格率（锚点级需 dir，由 verify 精查）
    let mut q_ok = 0usize;
    let mut dup_total = 0usize;
    let mut auto_ev = 0usize;
    let mut human_ev = 0usize;
    let mut valid_cov = 0usize;
    let mut crit_total = 0usize;
    for t in &st.tasks {
        crit_total += t.criteria.len();
        let mut fps: std::collections::HashSet<String> = std::collections::HashSet::new();
        for e in &t.evidence {
            if evidence_quality(&e.note).is_ok() {
                q_ok += 1;
            }
            if e.auto {
                auto_ev += 1;
            } else {
                human_ev += 1;
            }
            let fp = evidence_fingerprint(&e.note);
            if !fp.is_empty() && !fps.insert(fp) {
                dup_total += 1;
            }
        }
        for n in 1..=t.criteria.len() {
            if t.evidence
                .iter()
                .any(|e| e.criterion == n && evidence_quality(&e.note).is_ok())
            {
                valid_cov += 1;
            }
        }
    }
    let evidence_quality_pct = if evidence_total == 0 {
        100
    } else {
        (q_ok as u64 * 100) / evidence_total as u64
    };
    let achieved_tasks = st.tasks.iter().filter(|t| t.status == "achieved").count();
    let tokens_per_evidence = if evidence_total == 0 {
        0
    } else {
        b.tokens_used / evidence_total as u64
    };
    let tokens_per_task = if achieved_tasks == 0 {
        0
    } else {
        b.tokens_used / achieved_tasks as u64
    };
    let model_calls_total: u64 = st.tasks.iter().map(|t| t.model_calls).sum();
    let tool_calls_total: u64 = st.tasks.iter().map(|t| t.tool_calls).sum();
    let context_sum_total: u64 = st.tasks.iter().map(|t| t.context_sum_tokens).sum();
    let avg_context_per_call = if model_calls_total == 0 {
        0
    } else {
        context_sum_total / model_calls_total
    };
    let tools_per_call = if model_calls_total == 0 {
        0.0
    } else {
        tool_calls_total as f64 / model_calls_total as f64
    };
    GoalAudit {
        tokens_per_evidence,
        tokens_per_task,
        model_calls_total,
        tool_calls_total,
        avg_context_per_call,
        tools_per_call,
        context_peak_tokens: st.context_peak_tokens,
        context_tokens: st.context_tokens,
        deduped_records: st.deduped_records,
        action_fail_count: st.action_fail_count,
        evidence_quality_pct,
        duplicate_evidence_total: dup_total,
        valid_criteria_covered: valid_cov,
        criteria_total: crit_total,
        auto_evidence: auto_ev,
        human_evidence: human_ev,
        turns_since_progress: st.turns_since_progress,
        goal_id: st.goal_id.clone(),
        lifecycle: st.lifecycle.clone(),
        generated_at: now,
        turns: AxisAudit {
            used: b.turns_used,
            max: b.turns_max,
            pct: pt,
        },
        tokens: AxisAudit {
            used: b.tokens_used,
            max: b.tokens_max,
            pct: pk,
        },
        minutes: AxisAudit {
            used: elapsed_secs(st, now).max(0) as u64 / 60,
            max: b.minutes_max,
            pct: pm,
        },
        tasks,
        counts,
        auto_achieved_tasks: auto_ah,
        human_achieved_tasks: human_ah,
        evidence_total,
        validate_failed_total,
        rotate_total,
        stall_warn_total,
    }
}

pub fn render_audit(a: &GoalAudit) -> String {
    let axis = |name: &str, x: &AxisAudit| -> String {
        format!(
            "{name}：{}/{}（{}）",
            x.used,
            if x.max == 0 {
                "∞".to_string()
            } else {
                x.max.to_string()
            },
            x.pct
                .map(|p| format!("{p}%"))
                .unwrap_or_else(|| "不限".into())
        )
    };
    let mut out = String::new();
    out.push_str(&format!(
        "goal audit：{}（{}）\n",
        a.goal_id,
        lifecycle_cn(&a.lifecycle)
    ));
    out.push_str(&format!(
        "  {}\n  {}\n  {}\n",
        axis("轮次", &a.turns),
        axis("token 数", &a.tokens),
        axis("时长", &a.minutes)
    ));
    let list = |v: &[String]| -> String {
        if v.is_empty() {
            "无".to_string()
        } else {
            v.join("、")
        }
    };
    out.push_str(&format!(
        "  统计：记录证据 {} 条；validate 失败 {} 次；上下文轮换 {} 次；连续无进展 {} 轮；自动验收任务：{}；人工确认完成任务：{}\n",
        a.evidence_total, a.validate_failed_total, a.rotate_total, a.stall_warn_total,
        list(&a.auto_achieved_tasks), list(&a.human_achieved_tasks),
    ));
    out.push_str(&format!(
        "  质量摘要：证据合格率 {}%（{} 条，自动记录 {} 条、人工填写 {} 条）；重复证据 {} 条；有效验收覆盖 {}/{}；距上次进展停滞 {} 轮\n",
        a.evidence_quality_pct, a.evidence_total, a.auto_evidence, a.human_evidence,
        a.duplicate_evidence_total, a.valid_criteria_covered, a.criteria_total, a.turns_since_progress
    ));
    out.push_str(&format!(
        "  效率：每证据 {} tokens；每完成任务 {} tokens；上下文 {} / 峰值 {} tokens；已去重 {} 条重复记录\n",
        a.tokens_per_evidence, a.tokens_per_task, a.context_tokens, a.context_peak_tokens, a.deduped_records
    ));
    // token 归因：成本 ≈ 往返次数 × 每往返上下文；每往返工具数越低，说明越常「一件事一次往返」
    out.push_str(&format!(
        "  token 归因：模型往返 {} 次；工具调用 {} 次；每往返工具 {:.2} 个；每往返平均上下文 {} tokens\n",
        a.model_calls_total, a.tool_calls_total, a.tools_per_call, a.avg_context_per_call
    ));
    if a.model_calls_total > 0 && a.tools_per_call < 1.5 {
        out.push_str(&format!(
            "  提示：每往返只做 {:.2} 个工具调用（远低于 1 轮多次批量），每次往返都要重新付一遍 {} tokens 的上下文；把互不依赖的查证/编辑合并到同一轮可显著降 token。\n",
            a.tools_per_call, a.avg_context_per_call
        ));
    }
    out.push_str("任务：\n");
    for t in &a.tasks {
        let who = if t.auto_achieved {
            "自动验收"
        } else if t.status == "achieved" {
            "人工确认完成"
        } else {
            ""
        };
        out.push_str(&format!(
            "  - {} {} [{}] {} 阶段 {}/{} 证据 {} validate {}/{}{} {}\n",
            t.id,
            strip_task_id_prefix(&t.id, &t.title),
            task_status_cn(&t.status),
            {
                let m = if t.methodology.is_empty() || t.methodology == "—" {
                    "未指定方法论".to_string()
                } else {
                    format!("{}（{}）", methodology_cn(&t.methodology), t.methodology)
                };
                format!(
                    "{}/{}（{}门控）；{m}",
                    kind_cn(&t.kind),
                    risk_cn(&t.risk),
                    gate_label_cn(&t.gate)
                )
            },
            t.phases_passed,
            t.phases_total,
            t.evidence,
            t.validate_passes,
            t.min_validate_rounds,
            if t.validate_fail_count > 0 {
                format!("({} 次失败)", t.validate_fail_count)
            } else {
                String::new()
            },
            who
        ));
        if t.model_calls > 0 {
            out.push_str(&format!(
                "      往返 {} 次；工具调用 {} 次；每往返工具 {:.2} 个；每往返平均上下文 {} tokens\n",
                t.model_calls,
                t.tool_calls,
                t.tool_calls as f64 / t.model_calls as f64,
                t.avg_context_per_call
            ));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// insights：机器级运行分析（聚合本机所有 goal state + watchdog 日志）
// ---------------------------------------------------------------------------

/// 单条 watchdog 日志解析结果（纯函数：`【时间】 目录 会话 动作 任务 — 说明`）。
pub(crate) fn parse_watchdog_line(line: &str) -> Option<(String, String, String)> {
    let line = line.trim();
    let rest = line.strip_prefix('[')?;
    let (_, rest) = rest.split_once("] ")?;
    let mut it = rest.split_whitespace();
    let _dir = it.next()?;
    let session = it.next()?.to_string();
    let action = it.next()?.to_string();
    Some((session, action, rest.to_string()))
}

/// 单个 goal state 的摘要（纯函数：给定 state 结构；文件扫描在外层）。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct InsightGoal {
    pub name: String,
    pub dir: String,
    pub lifecycle: String,
    pub turns_used: u64,
    pub tokens_used: u64,
    pub tasks: usize,
    pub achieved_tasks: usize,
    pub evidence: usize,
    pub criteria: usize,
    pub max_note_chars: usize,
    pub avg_note_chars: usize,
    pub context_tokens: u64,
    pub context_peak_tokens: u64,
    pub deduped_records: u64,
    /// 该 goal 的模型往返总数 / 工具调用总数 / 每往返平均上下文（token 归因）
    pub model_calls: u64,
    pub tool_calls: u64,
    pub avg_context_per_call: u64,
    pub nudge_no_progress_count: u32,
    pub bound_tmux_session: String,
    pub stale_days: f64,
}

/// 单条最慢 cmd 记录（cmd / outcome / 耗时）。
#[derive(Debug, Clone, Default, serde::Serialize, PartialEq)]
pub struct InsightSlowCmd {
    pub cmd: String,
    pub outcome: String,
    pub duration_ms: u64,
}

/// 错误文本计数条目（`errors_top`）。
#[derive(Debug, Clone, Default, serde::Serialize, PartialEq)]
pub struct InsightErrorCount {
    pub error: String,
    pub count: usize,
}

/// 最近一条 cmd 失败记录（`recent_errors`）。
#[derive(Debug, Clone, Default, serde::Serialize, PartialEq)]
pub struct InsightRecentError {
    pub ts: i64,
    pub time: String,
    pub cmd: String,
    pub outcome: String,
    pub duration_ms: u64,
    pub error: String,
}

/// goal.log 操作日志统计（事件分布 / cmd 成败 / 成功率 / 最慢命令 / 错误 Top / 最近失败）。
#[derive(Debug, Clone, Default, serde::Serialize, PartialEq)]
pub struct LogObservability {
    pub log_events: std::collections::BTreeMap<String, usize>,
    pub cmd_outcomes: std::collections::BTreeMap<String, usize>,
    /// cmd 成功率：ok / 全部 cmd 事件，范围 0.0~1.0；无 cmd 事件时为 0.0
    pub cmd_success_rate: f64,
    pub slowest_cmds: Vec<InsightSlowCmd>,
    pub errors_top: Vec<InsightErrorCount>,
    /// 最近若干条（最多 5 条）cmd 失败，按时间升序（最旧在前、最新在后）
    pub recent_errors: Vec<InsightRecentError>,
}

/// 机器级洞察结果。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Insights {
    pub generated_at: i64,
    pub goal_count: usize,
    pub lifecycles: std::collections::BTreeMap<String, usize>,
    pub total_tokens: u64,
    pub token_top: Vec<InsightGoal>,
    pub nudge_actions: std::collections::BTreeMap<String, usize>,
    pub nudged_sessions_top: Vec<(String, usize)>,
    pub rotated_sessions_top: Vec<(String, usize)>,
    pub evidence: usize,
    pub criteria: usize,
    pub max_note_chars: usize,
    pub avg_note_chars: usize,
    pub goals_without_token_stats: usize,
    pub stale_pursuing: Vec<InsightGoal>,
    pub suggestions: Vec<String>,
    /// token 归因聚合：模型往返总数 / 工具调用总数 / 每往返平均上下文 / 每往返工具数
    pub model_calls_total: u64,
    pub tool_calls_total: u64,
    pub avg_context_per_call: u64,
    pub tools_per_call: f64,
    /// 每往返平均上下文最高的 goal（前 N 条，来自 token_top 之外的全量排序）
    pub context_heavy_top: Vec<InsightGoal>,
    /// goal.log 操作日志统计（由 `build_log_observability` 填充；`build_insights` 保持原签名不变，默认空）
    pub log_events: std::collections::BTreeMap<String, usize>,
    pub cmd_outcomes: std::collections::BTreeMap<String, usize>,
    pub cmd_success_rate: f64,
    pub slowest_cmds: Vec<InsightSlowCmd>,
    pub errors_top: Vec<InsightErrorCount>,
    pub recent_errors: Vec<InsightRecentError>,
}

fn insight_from_state(dir: &Path, st: &GoalState, now: i64) -> InsightGoal {
    let name = dir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ev_notes: Vec<&str> = st
        .tasks
        .iter()
        .flat_map(|t| t.evidence.iter())
        .filter(|e| !e.note.is_empty())
        .map(|e| e.note.as_str())
        .collect();
    let note_chars: Vec<usize> = ev_notes.iter().map(|n| n.chars().count()).collect();
    let max_note = note_chars.iter().copied().max().unwrap_or(0);
    let avg_note = if note_chars.is_empty() {
        0
    } else {
        note_chars.iter().sum::<usize>() / note_chars.len()
    };
    let last_ev = st
        .tasks
        .iter()
        .flat_map(|t| t.evidence.iter())
        .map(|e| e.ts)
        .max()
        .unwrap_or(0)
        .max(st.last_progress_at);
    let stale_days = if last_ev > 0 && now > last_ev {
        (now - last_ev) as f64 / 86400.0
    } else {
        0.0
    };
    let model_calls: u64 = st.tasks.iter().map(|t| t.model_calls).sum();
    let tool_calls: u64 = st.tasks.iter().map(|t| t.tool_calls).sum();
    let context_sum: u64 = st.tasks.iter().map(|t| t.context_sum_tokens).sum();
    InsightGoal {
        name,
        dir: dir.to_string_lossy().to_string(),
        lifecycle: st.lifecycle.clone(),
        turns_used: st.budget.turns_used,
        tokens_used: st.budget.tokens_used,
        tasks: st.tasks.len(),
        achieved_tasks: st.tasks.iter().filter(|t| t.status == "achieved").count(),
        evidence: ev_notes.len(),
        criteria: st.tasks.iter().map(|t| t.criteria.len()).sum(),
        max_note_chars: max_note,
        avg_note_chars: avg_note,
        context_tokens: st.context_tokens,
        context_peak_tokens: st.context_peak_tokens,
        deduped_records: st.deduped_records,
        model_calls,
        tool_calls,
        avg_context_per_call: if model_calls == 0 {
            0
        } else {
            context_sum / model_calls
        },
        nudge_no_progress_count: st.nudge_no_progress_count,
        bound_tmux_session: st.bound_tmux_session.clone(),
        stale_days,
    }
}

/// 纯聚合（测试友好）：把扫描到的 (dir, GoalState) 与 watchdog 日志行合成 Insights。
pub(crate) fn build_insights(
    states: &[(PathBuf, GoalState)],
    watchdog_lines: &[String],
    now: i64,
    top: usize,
) -> Insights {
    let mut out = Insights {
        generated_at: now,
        goal_count: states.len(),
        ..Default::default()
    };
    let mut goals: Vec<InsightGoal> = Vec::new();
    for (dir, st) in states {
        *out.lifecycles.entry(st.lifecycle.clone()).or_insert(0) += 1;
        let g = insight_from_state(dir, st, now);
        out.total_tokens = out.total_tokens.saturating_add(st.budget.tokens_used);
        out.evidence += g.evidence;
        out.criteria += g.criteria;
        out.max_note_chars = out.max_note_chars.max(g.max_note_chars);
        if st.budget.turns_used == 0 && st.budget.tokens_used == 0 {
            out.goals_without_token_stats += 1;
        }
        out.model_calls_total += g.model_calls;
        out.tool_calls_total += g.tool_calls;
        if st.lifecycle == "pursuing" && g.stale_days >= 1.0 {
            out.stale_pursuing.push(g.clone());
        }
        goals.push(g);
    }
    out.avg_context_per_call = if out.model_calls_total == 0 {
        0
    } else {
        let sum: u64 = goals
            .iter()
            .map(|g| g.avg_context_per_call * g.model_calls)
            .sum();
        sum / out.model_calls_total
    };
    out.tools_per_call = if out.model_calls_total == 0 {
        0.0
    } else {
        out.tool_calls_total as f64 / out.model_calls_total as f64
    };
    out.avg_note_chars = if out.evidence == 0 {
        0
    } else {
        let sum: usize = goals.iter().map(|g| g.avg_note_chars * g.evidence).sum();
        sum / out.evidence
    };
    // 上下文最重的 goal：每往返平均上下文最高的前 N（token 成本的主要乘数）
    let mut heavy: Vec<InsightGoal> = goals
        .iter()
        .filter(|g| g.model_calls > 0)
        .cloned()
        .collect();
    heavy.sort_by(|a, b| {
        b.avg_context_per_call
            .cmp(&a.avg_context_per_call)
            .then_with(|| a.name.cmp(&b.name))
    });
    out.context_heavy_top = heavy.into_iter().take(top).collect();
    goals.sort_by(|a, b| {
        b.tokens_used
            .cmp(&a.tokens_used)
            .then_with(|| a.name.cmp(&b.name))
    });
    out.token_top = goals.into_iter().take(top).collect();
    out.stale_pursuing.sort_by(|a, b| {
        b.stale_days
            .partial_cmp(&a.stale_days)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    // watchdog 日志统计
    let mut nudged: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut rotated: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for line in watchdog_lines {
        if let Some((session, action, _)) = parse_watchdog_line(line) {
            *out.nudge_actions.entry(action.clone()).or_insert(0) += 1;
            match action.as_str() {
                "nudged" => *nudged.entry(session).or_insert(0) += 1,
                "rotated" => *rotated.entry(session).or_insert(0) += 1,
                _ => {}
            }
        }
    }
    let mut nv: Vec<(String, usize)> = nudged.into_iter().collect();
    nv.sort_by(|a, b| b.1.cmp(&a.1));
    out.nudged_sessions_top = nv.into_iter().take(top).collect();
    let mut rv: Vec<(String, usize)> = rotated.into_iter().collect();
    rv.sort_by(|a, b| b.1.cmp(&a.1));
    out.rotated_sessions_top = rv.into_iter().take(top).collect();
    // 建议（按数据驱动的阈值）
    if !out.nudged_sessions_top.is_empty() && out.nudged_sessions_top[0].1 >= 10 {
        out.suggestions.push(format!(
            "watchdog nudge 热点：{} 被 nudged {} 次（共 {} 次）——检查该会话是否卡在确认弹窗/阻塞，或调小 GOAL_MAX_NUDGES（默认 3 次后自动 pause）",
            out.nudged_sessions_top[0].0, out.nudged_sessions_top[0].1, out.nudge_actions.get("nudged").copied().unwrap_or(0)
        ));
    }
    if !out.rotated_sessions_top.is_empty() && out.rotated_sessions_top[0].1 >= 3 {
        out.suggestions.push(format!(
            "反复 rotate：{} 已 rotate {} 次——确认 rotate 后 bound_tmux_session 绑定生效（旧大会话不应抢绑定），否则新会话上下文会立刻又超阈值",
            out.rotated_sessions_top[0].0, out.rotated_sessions_top[0].1
        ));
    }
    if out.max_note_chars > 1000 || out.avg_note_chars > 300 {
        out.suggestions.push(format!(
            "证据过长：最长 {} 字、平均 {} 字——续跑提示已按 120 字截断摘要，建议证据写「文件:行号+命令+关键输出」不要贴大段原文",
            out.max_note_chars, out.avg_note_chars
        ));
    }
    if out.goals_without_token_stats > 0 {
        out.suggestions.push(format!(
            "{} 个 goal 的 tokens_used=0（未经过 Stop hook 或未盘点 transcript）——status/achieve/audit 现会自动 sync_transcript_tokens 补算",
            out.goals_without_token_stats
        ));
    }
    if out.model_calls_total > 0 && out.tools_per_call < 1.5 {
        out.suggestions.push(format!(
            "token 主要成本是「往返次数 × 每往返上下文」：当前平均每往返只有 {:.2} 个工具调用、每往返平均上下文 {} tokens——把互不依赖的查证/编辑合并到同一轮，减少往返比压缩提示更省 token",
            out.tools_per_call, out.avg_context_per_call
        ));
    }
    if !out.context_heavy_top.is_empty()
        && out.avg_context_per_call > 0
        && out.context_heavy_top[0].avg_context_per_call >= out.avg_context_per_call * 2
    {
        let g = &out.context_heavy_top[0];
        out.suggestions.push(format!(
            "上下文最重：{}（{}）每往返平均上下文 {} tokens，是全机均值 {} 的 {:.1} 倍——该 goal 可能反复整篇读大文件或长时间不 rotate",
            g.name, g.dir, g.avg_context_per_call, out.avg_context_per_call,
            g.avg_context_per_call as f64 / out.avg_context_per_call as f64
        ));
    }
    if !out.stale_pursuing.is_empty() {
        out.suggestions.push(format!(
            "{} 个 pursuing goal 超过 1 天无证据进展（最久 {:.1} 天）——确认对应会话/人工接管状态，或 `goal pause` 避免继续消耗",
            out.stale_pursuing.len(), out.stale_pursuing[0].stale_days
        ));
    }
    out
}

/// 纯聚合 goal.log 行（跨 `.1..N` 分片与主文件、旧→新）：事件分布、cmd 成败计数、
/// 成功率、最慢命令、错误 Top、最近 cmd 失败。坏行 / 非 JSON 行静默跳过。
pub(crate) fn build_log_observability(goal_lines: &[String], top: usize) -> LogObservability {
    use std::collections::BTreeMap;
    let mut out = LogObservability::default();
    let mut errors: BTreeMap<String, usize> = BTreeMap::new();
    let mut slow: Vec<InsightSlowCmd> = Vec::new();
    let mut cmd_total: usize = 0;
    let mut cmd_ok: usize = 0;
    let mut recents: Vec<InsightRecentError> = Vec::new();
    for line in goal_lines {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        if !v.is_object() {
            continue;
        }
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
        let ev = s("event");
        if ev.is_empty() {
            continue;
        }
        *out.log_events.entry(ev.to_string()).or_insert(0) += 1;
        let outcome = s("outcome");
        let err = s("error");
        let dur = v.get("duration_ms").and_then(|x| x.as_u64()).unwrap_or(0);
        if ev == "cmd" {
            cmd_total += 1;
            if !outcome.is_empty() {
                *out.cmd_outcomes.entry(outcome.to_string()).or_insert(0) += 1;
            }
            if outcome == "ok" {
                cmd_ok += 1;
            }
            let cmd = s("cmd");
            if cmd.is_empty() && outcome.is_empty() && dur == 0 {
                // 空壳 cmd 行（缺 cmd/outcome/duration 的脏数据）不计入耗时排行
            } else {
                slow.push(InsightSlowCmd {
                    cmd: cmd.to_string(),
                    outcome: outcome.to_string(),
                    duration_ms: dur,
                });
            }
            if !err.is_empty() || (!outcome.is_empty() && outcome != "ok") {
                let ts = v.get("ts").and_then(|x| x.as_i64()).unwrap_or(0);
                let time = v
                    .get("time")
                    .and_then(|x| x.as_str())
                    .filter(|t| !t.is_empty())
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| crate::util::fmt_time(ts));
                recents.push(InsightRecentError {
                    ts,
                    time,
                    cmd: cmd.to_string(),
                    outcome: outcome.to_string(),
                    duration_ms: dur,
                    error: err.to_string(),
                });
            }
        }
        if !err.is_empty() {
            *errors.entry(err.to_string()).or_insert(0) += 1;
        }
    }
    out.cmd_success_rate = if cmd_total == 0 {
        0.0
    } else {
        cmd_ok as f64 / cmd_total as f64
    };
    slow.sort_by(|a, b| {
        b.duration_ms
            .cmp(&a.duration_ms)
            .then_with(|| a.cmd.cmp(&b.cmd))
            .then_with(|| a.outcome.cmp(&b.outcome))
    });
    slow.truncate(top);
    out.slowest_cmds = slow;
    let mut err_pairs: Vec<(String, usize)> = errors.into_iter().collect();
    err_pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    err_pairs.truncate(top);
    out.errors_top = err_pairs
        .into_iter()
        .map(|(error, count)| InsightErrorCount { error, count })
        .collect();
    recents.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.cmd.cmp(&b.cmd)));
    let start = recents.len().saturating_sub(5);
    out.recent_errors = recents.split_off(start);
    out
}

/// 把 goal.log 操作日志统计并入 Insights（保持 `build_insights` 原签名与纯函数不变）。
pub(crate) fn attach_log_observability(ins: &mut Insights, obs: LogObservability) {
    ins.log_events = obs.log_events;
    ins.cmd_outcomes = obs.cmd_outcomes;
    ins.cmd_success_rate = obs.cmd_success_rate;
    ins.slowest_cmds = obs.slowest_cmds;
    ins.errors_top = obs.errors_top;
    ins.recent_errors = obs.recent_errors;
}

fn render_insights(ins: &Insights) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "vibe-goal insights（{} 个 goal）\n",
        ins.goal_count
    ));
    out.push_str("生命周期：");
    out.push_str(
        &ins.lifecycles
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(" · "),
    );
    out.push('\n');
    out.push_str(&format!(
        "token 合计：{}；证据 {} 条 / 标准 {} 条；证据平均 {} 字 / 最长 {} 字；无 token 统计 {} 个\n",
        ins.total_tokens, ins.evidence, ins.criteria, ins.avg_note_chars, ins.max_note_chars, ins.goals_without_token_stats
    ));
    out.push_str(&format!(
        "token 归因：模型往返 {} 次；工具调用 {} 次；每往返工具 {:.2} 个；每往返平均上下文 {} tokens\n",
        ins.model_calls_total, ins.tool_calls_total, ins.tools_per_call, ins.avg_context_per_call
    ));
    if !ins.context_heavy_top.is_empty() {
        out.push_str("每往返上下文最重：\n");
        for g in &ins.context_heavy_top {
            out.push_str(&format!(
                "  {:>8} tok/往返  calls={:<5} tools/call={:.2}  {:<10} {}（{}）\n",
                g.avg_context_per_call,
                g.model_calls,
                if g.model_calls == 0 {
                    0.0
                } else {
                    g.tool_calls as f64 / g.model_calls as f64
                },
                g.lifecycle,
                g.name,
                g.dir
            ));
        }
    }
    out.push_str("token 消耗 TOP：\n");
    for g in &ins.token_top {
        out.push_str(&format!(
            "  {:>12} tok  turns={:<3} tasks={}/{} ev={:<3} peak_ctx={:<7} dedup={:<4} {:<10} {}（{}）\n",
            g.tokens_used, g.turns_used, g.achieved_tasks, g.tasks, g.evidence, g.context_peak_tokens, g.deduped_records, g.lifecycle, g.name, g.dir
        ));
    }
    if !ins.nudge_actions.is_empty() {
        out.push_str("watchdog 动作：");
        out.push_str(
            &ins.nudge_actions
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" · "),
        );
        out.push('\n');
        if !ins.nudged_sessions_top.is_empty() {
            out.push_str("nudge 热点：");
            out.push_str(
                &ins.nudged_sessions_top
                    .iter()
                    .map(|(s, n)| format!("{s}×{n}"))
                    .collect::<Vec<_>>()
                    .join(" · "),
            );
            out.push('\n');
        }
        if !ins.rotated_sessions_top.is_empty() {
            out.push_str("rotate 热点：");
            out.push_str(
                &ins.rotated_sessions_top
                    .iter()
                    .map(|(s, n)| format!("{s}×{n}"))
                    .collect::<Vec<_>>()
                    .join(" · "),
            );
            out.push('\n');
        }
    }
    if !ins.stale_pursuing.is_empty() {
        out.push_str("长期停滞 pursuing：\n");
        for g in &ins.stale_pursuing {
            out.push_str(&format!(
                "  {:.1} 天  tasks={}/{}  {}（{}）\n",
                g.stale_days, g.achieved_tasks, g.tasks, g.name, g.dir
            ));
        }
    }
    // 操作日志统计（goal.log）：事件分布、cmd 成功率、最慢命令、错误 Top、最近失败
    if ins.log_events.is_empty() {
        out.push_str("操作日志统计（goal.log）：0 条\n");
    } else {
        out.push_str("操作日志统计（goal.log）：\n");
        out.push_str("  事件分布：");
        out.push_str(
            &ins.log_events
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" · "),
        );
        out.push('\n');
        let cmd_total: usize = ins.cmd_outcomes.values().sum();
        if cmd_total > 0 {
            out.push_str(&format!(
                "  cmd 成功率：{:.1}%（{}）\n",
                ins.cmd_success_rate * 100.0,
                ins.cmd_outcomes
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(" · ")
            ));
        } else {
            out.push_str("  cmd 成功率：-（无 cmd 事件）\n");
        }
        if !ins.slowest_cmds.is_empty() {
            out.push_str("  最慢命令：");
            out.push_str(
                &ins.slowest_cmds
                    .iter()
                    .map(|c| format!("{} {} {}ms", c.cmd, c.outcome, c.duration_ms))
                    .collect::<Vec<_>>()
                    .join("；"),
            );
            out.push('\n');
        }
        if !ins.errors_top.is_empty() {
            out.push_str("  错误 Top：\n");
            for (i, e) in ins.errors_top.iter().enumerate() {
                out.push_str(&format!("    {}. {} ×{}\n", i + 1, e.error, e.count));
            }
        }
        if !ins.recent_errors.is_empty() {
            out.push_str("  最近失败：\n");
            for r in &ins.recent_errors {
                out.push_str(&format!(
                    "    {} {} {} {}ms — {}\n",
                    r.time, r.cmd, r.outcome, r.duration_ms, r.error
                ));
            }
        }
    }
    if !ins.suggestions.is_empty() {
        out.push_str("建议：\n");
        for (i, s) in ins.suggestions.iter().enumerate() {
            out.push_str(&format!("  {}. {}\n", i + 1, s));
        }
    }
    out
}

/// 扫描范围内所有 goal state（registry 里托管目录 + cwd），只读，不写任何目录。
fn scan_goal_states(cwd: &Path) -> Vec<(PathBuf, GoalState)> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    {
        let reg = crate::store::Registry::load();
        for rec in &reg.sessions {
            if !rec.dir.is_empty() {
                let p = PathBuf::from(&rec.dir);
                if !dirs.contains(&p) {
                    dirs.push(p);
                }
            }
        }
    }
    if !dirs.contains(&cwd.to_path_buf()) {
        dirs.push(cwd.to_path_buf());
    }
    let mut out = Vec::new();
    for d in dirs {
        // 同目录多会话：逐个会话展开，避免 insights 漏掉非 default 会话的 goal。
        for (_sid, st) in list_session_states(&d) {
            out.push((d.clone(), st));
        }
    }
    out
}

fn cmd_insights(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let json = rest.iter().any(|a| a == "--json");
    let top = arg_value(rest, "--top")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(10);
    let now = now_secs();
    let states = scan_goal_states(dir);
    let log_path = crate::goallog::watchdog_log_path();
    // 兼容轮转后的 watchdog 日志：从最旧分片到当前主文件全部读入
    let wd_lines: Vec<String> = crate::events::read_all_lines(&log_path);
    let mut ins = build_insights(&states, &wd_lines, now, top);
    // 操作日志统计：goal.log 跨 `.1..N` 分片与主文件全部读入（坏行/非 JSON 行在纯函数里跳过）
    let goal_lines = crate::events::read_all_lines(&crate::goallog::goal_log_path());
    let obs = build_log_observability(&goal_lines, top);
    attach_log_observability(&mut ins, obs);
    if json {
        println!("{}", serde_json::to_string_pretty(&ins).unwrap());
    } else {
        print!("{}", render_insights(&ins));
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// logs：查看结构化操作/运行日志（goal.log / goal-watchdog.log）与磁盘占用、清理归档
// ---------------------------------------------------------------------------

/// 人类可读字节数（1024 进制，保留 1 位小数）。
fn fmt_bytes_human(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64;
    let mut unit = "KiB";
    for u in ["KiB", "MiB", "GiB", "TiB"] {
        v /= 1024.0;
        unit = u;
        if v < 1024.0 {
            break;
        }
    }
    format!("{v:.1} {unit}")
}

/// 取全部出现的 `--key value` / `--key=value` 值（支持重复参数与逗号分隔多值）。
fn arg_values_all(rest: &[String], key: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < rest.len() {
        if rest[i] == key {
            if let Some(v) = rest.get(i + 1) {
                out.push(v.clone());
                i += 2;
                continue;
            }
        } else if let Some(v) = rest[i].strip_prefix(&format!("{key}=")) {
            out.push(v.to_string());
        }
        i += 1;
    }
    let mut flat = Vec::new();
    for v in out {
        for part in v.split(',') {
            let p = part.trim();
            if !p.is_empty() {
                flat.push(p.to_string());
            }
        }
    }
    flat
}

/// 看门狗文本日志行里的目录（`[时间] 目录 会话 动作 任务 — 说明` 的第二列）。
fn watchdog_line_dir(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix('[')?;
    let (_, rest) = rest.split_once("] ")?;
    rest.split_whitespace().next()
}

/// 看门狗文本日志行里的 tmux 会话名（第三列）。
fn watchdog_line_session(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix('[')?;
    let (_, rest) = rest.split_once("] ")?;
    rest.split_whitespace().nth(1)
}

/// 当前操作范围内的项目目录：默认只有当前项目；`--all` 时加上 registry 登记的全部项目目录。
fn project_dirs_scope(cwd: &Path, all: bool) -> Vec<PathBuf> {
    let resolved = resolve_project_dir(cwd);
    let mut dirs = vec![resolved];
    if !all {
        return dirs;
    }
    let reg = crate::store::Registry::load();
    for rec in &reg.sessions {
        if rec.dir.is_empty() {
            continue;
        }
        if !dirs
            .iter()
            .any(|d| same_dir(&d.to_string_lossy(), rec.dir.as_str()))
        {
            dirs.push(PathBuf::from(&rec.dir));
        }
    }
    dirs
}

/// 项目下所有归档目录：各会话的 `.vibe-anchor/goal/sessions/<sid>/archive/` 与旧版根 `archive/`。
fn archive_dirs_for_project(project: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let root = root_goal_dir(project);
    let legacy = root.join("archive");
    if legacy.is_dir() {
        out.push(legacy);
    }
    let sroot = root.join("sessions");
    if let Ok(rd) = std::fs::read_dir(&sroot) {
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for s in dirs {
            let ad = s.join("archive");
            if ad.is_dir() {
                out.push(ad);
            }
        }
    }
    out
}

/// 单个归档目录的文件份数与总字节。
fn dir_file_stats(ad: &Path) -> (usize, u64) {
    let mut n = 0usize;
    let mut bytes = 0u64;
    if let Ok(rd) = std::fs::read_dir(ad) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file()
                && let Ok(m) = std::fs::metadata(&p)
            {
                n += 1;
                bytes = bytes.saturating_add(m.len());
            }
        }
    }
    (n, bytes)
}

/// 把一条 goal.log 事件格式化为面向人的可读单行摘要（cmd/history/validate/hook/watchdog/archive 各有格式）。
fn log_entry_line(v: &serde_json::Value) -> String {
    let ts = v.get("ts").and_then(|x| x.as_i64()).unwrap_or(0);
    let time = v
        .get("time")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| crate::util::fmt_time(ts));
    let role = v.get("role").and_then(|x| x.as_str()).unwrap_or("?");
    let ev = v.get("event").and_then(|x| x.as_str()).unwrap_or("?");
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
    let detail = s("detail").replace('\n', " ");
    let body = match ev {
        "cmd" => {
            // 命令名：优先 sub 字段（与 cmd 同值），旧记录没有 sub 时回退到 cmd
            let cmd_name = {
                let sub = s("sub");
                if sub.is_empty() { s("cmd") } else { sub }
            };
            let mut b = format!(
                "{} {} {}ms",
                cmd_name,
                s("outcome"),
                v.get("duration_ms").and_then(|x| x.as_u64()).unwrap_or(0)
            );
            // 退出码：只展示数值（JSON 数字；字符串数字也兼容），缺失或非数字不显示
            let exit_code = v.get("exit_code").and_then(|x| {
                x.as_i64()
                    .or_else(|| x.as_str().and_then(|t| t.trim().parse::<i64>().ok()))
            });
            if let Some(code) = exit_code {
                b.push_str(&format!(" exit={code}"));
            }
            let g = s("goal_id");
            if !g.is_empty() {
                b.push_str(&format!(" goal={g}"));
            }
            let sid = s("session_id");
            if !sid.is_empty() {
                b.push_str(&format!(" session={sid}"));
            }
            if let Some(e) = v.get("error").and_then(|x| x.as_str()) {
                if !e.is_empty() {
                    b.push_str(&format!(" 错误：{e}"));
                }
            }
            let argv = s("argv_sanitized");
            if !argv.is_empty() {
                b.push_str(&format!(" argv=[{argv}]"));
            }
            b
        }
        "history" => {
            let mut b = s("history_event").to_string();
            if !detail.is_empty() {
                b.push_str(&format!(" — {detail}"));
            }
            let g = s("goal_id");
            if !g.is_empty() {
                b.push_str(&format!(" goal={g}"));
            }
            let c = s("cursor");
            if !c.is_empty() {
                b.push_str(&format!(" cursor={c}"));
            }
            b
        }
        "validate" => {
            let outcome = s("outcome");
            // validate 的 timeout 是可读的「超时」；其余 outcome 原样展示（passed/failed）
            let outcome_disp = if outcome == "timeout" {
                "timeout（超时）"
            } else {
                outcome
            };
            let mut b = format!(
                "{} {}ms cmd=[{}]",
                outcome_disp,
                v.get("duration_ms").and_then(|x| x.as_u64()).unwrap_or(0),
                s("cmd")
            );
            if !detail.is_empty() {
                b.push_str(&format!(" — {detail}"));
            }
            let g = s("goal_id");
            if !g.is_empty() {
                b.push_str(&format!(" goal={g}"));
            }
            let sid = s("session_id");
            if !sid.is_empty() {
                b.push_str(&format!(" session={sid}"));
            }
            let c = s("cursor");
            if !c.is_empty() {
                b.push_str(&format!(" cursor={c}"));
            }
            b
        }
        "hook" => {
            let mut b = format!("decision={}", s("decision"));
            if !detail.is_empty() {
                b.push_str(&format!(" — {detail}"));
            }
            let g = s("goal_id");
            if !g.is_empty() {
                b.push_str(&format!(" goal={g}"));
            }
            let c = s("cursor");
            if !c.is_empty() {
                b.push_str(&format!(" cursor={c}"));
            }
            if let Some(tu) = v.get("turns_used").and_then(|x| x.as_u64()) {
                let tm = v.get("turns_max").and_then(|x| x.as_u64()).unwrap_or(0);
                b.push_str(&format!(" turns={tu}/{tm}"));
            }
            b
        }
        "watchdog" => {
            let mut b = s("action").to_string();
            let sess = s("session");
            if !sess.is_empty() {
                b.push_str(&format!(" session={sess}"));
            }
            let g = s("goal_id");
            if !g.is_empty() {
                b.push_str(&format!(" goal={g}"));
            }
            let c = s("cursor");
            if !c.is_empty() {
                b.push_str(&format!(" cursor={c}"));
            }
            if !detail.is_empty() {
                b.push_str(&format!(" — {detail}"));
            }
            b
        }
        "archive" => {
            let mut b = detail.clone();
            if s("op") == "prune" {
                b = format!("prune — {b}");
            }
            if b.is_empty() {
                b = "归档记录".into();
            }
            b
        }
        _ => {
            if detail.is_empty() {
                s("cmd").to_string()
            } else {
                detail.clone()
            }
        }
    };
    format!("{time} [{ev} {role}] {body}")
}

/// 相对时长（如 `10m` / `2h` / `1d` / `30s`）：解析成秒数；不是相对时长返回 None。
fn parse_relative_duration(raw: &str) -> Option<i64> {
    let s = raw.trim();
    let (num, unit) = s.split_at(s.len().saturating_sub(1));
    if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: i64 = num.parse().ok()?;
    let mult = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return None,
    };
    Some(n * mult)
}

/// 解析 `logs` 的时间过滤参数：epoch 秒 / `YYYY-MM-DD`（本地时区；作为 --until 时取当天 23:59:59，
/// 否则取 00:00:00）/ `YYYY-MM-DD HH:MM[:SS]`（也接受 `T` 分隔）/ 相对时长（`10m`、`2h`、`1d`，
/// 相对 `now` 往前推）。解析失败返回面向用户的错误。
fn parse_time_arg(raw: &str, now: i64, end_of_day: bool) -> Result<i64, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("时间参数不能为空".into());
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        return s
            .parse::<i64>()
            .map_err(|_| format!("时间参数无法解析：{raw}"));
    }
    if let Some(secs) = parse_relative_duration(s) {
        return Ok(now - secs);
    }
    let err = || {
        format!(
            "时间参数无法解析：{raw}（支持 epoch 秒、YYYY-MM-DD、YYYY-MM-DD HH:MM[:SS]、10m/2h/1d）"
        )
    };
    let (date_part, time_part) = match s.split_once(|c| c == ' ' || c == 'T') {
        Some((d, t)) => (d, Some(t.trim())),
        None => (s, None),
    };
    let mut dp = date_part.split('-');
    let (Some(y), Some(mo), Some(d), None) = (dp.next(), dp.next(), dp.next(), dp.next()) else {
        return Err(err());
    };
    if y.len() != 4 || mo.len() != 2 || d.len() != 2 {
        return Err(err());
    }
    let (Ok(year), Ok(month), Ok(day)) = (y.parse::<i32>(), mo.parse::<u32>(), d.parse::<u32>())
    else {
        return Err(err());
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(err());
    }
    let (hh, mm, ss) = match time_part {
        None => {
            if end_of_day {
                (23, 59, 59)
            } else {
                (0, 0, 0)
            }
        }
        Some(tp) => {
            let mut it = tp.split(':');
            let (Some(h), Some(mi), ss_opt, None) = (it.next(), it.next(), it.next(), it.next())
            else {
                return Err(err());
            };
            if h.is_empty() || h.len() > 2 || mi.len() != 2 || ss_opt.is_some_and(|x| x.len() != 2)
            {
                return Err(err());
            }
            let Ok(hh) = h.parse::<u32>() else {
                return Err(err());
            };
            let Ok(mm) = mi.parse::<u32>() else {
                return Err(err());
            };
            let ss = match ss_opt {
                Some(x) => x.parse::<u32>().map_err(|_| err())?,
                None => 0,
            };
            if hh > 23 || mm > 59 || ss > 59 {
                return Err(err());
            }
            (hh as i32, mm as i32, ss as i32)
        }
    };
    // 用 libc mktime 按本地时区换算成 epoch（与 fmt_time 的 localtime_r 对称）
    mktime_local(year, month as i32, day as i32, hh, mm, ss).ok_or_else(err)
}

/// 本地时间 → epoch 秒（libc mktime；tm_isdst=-1 让 libc 自动判断夏令时）。
fn mktime_local(year: i32, month: i32, day: i32, hour: i32, min: i32, sec: i32) -> Option<i64> {
    let mut tm: crate::util::libc_tm = unsafe { std::mem::zeroed() };
    tm.tm_year = year - 1900;
    tm.tm_mon = month - 1;
    tm.tm_mday = day;
    tm.tm_hour = hour;
    tm.tm_min = min;
    tm.tm_sec = sec;
    tm.tm_isdst = -1;
    let t = unsafe { crate::util::mktime(&mut tm) };
    if t == -1 { None } else { Some(t as i64) }
}

/// 把 events.log 的 JSON 对象格式化为可读单行摘要（`logs --events` 用）。
fn event_log_entry_line(v: &serde_json::Value) -> String {
    let ts = v.get("ts").and_then(|x| x.as_i64()).unwrap_or(0);
    let time = v
        .get("time")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| crate::util::fmt_time(ts));
    let role = v.get("role").and_then(|x| x.as_str()).unwrap_or("?");
    let ev = v.get("event").and_then(|x| x.as_str()).unwrap_or("?");
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
    let mut body = String::new();
    let sess = s("session");
    if !sess.is_empty() {
        body.push_str(&format!("session={sess} "));
    }
    let detail = s("detail").replace('\n', " ");
    if !detail.is_empty() {
        body.push_str(&detail);
    }
    // 额外结构化字段（如 attached/mode/dir/result 等）按 key=value 追加
    let known = [
        "ts",
        "time",
        "pid",
        "ppid",
        "role",
        "caller_session",
        "argv",
        "event",
        "session",
        "detail",
    ];
    if let Some(obj) = v.as_object() {
        for (k, val) in obj {
            if known.contains(&k.as_str()) {
                continue;
            }
            let vs = match val {
                serde_json::Value::String(x) => x.clone(),
                other => other.to_string(),
            };
            body.push_str(&format!(" {k}={vs}"));
        }
    }
    format!("{time} [{ev} {role}] {}", body.trim())
}

const LOGS_USAGE: &str = "\
用法：vibe-goal logs [选项]

查看 vibe-goal 结构化日志（~/.local/state/vibe-goal/goal.log，JSON Lines，含轮转分片 goal.log.1..N）。
默认只显示当前项目的记录、最近 50 条。

选项：
  --tail N             只显示最近 N 条（0 = 全部；默认 50）
  --all                不按当前项目过滤（显示所有项目）
  --event <名称>       按事件类型过滤（cmd/history/validate/hook/watchdog/archive，逗号可多选）
  --outcome <结果>     按结果过滤（ok/err/passed/failed/timeout，逗号可多选）
  --goal <GOAL_ID>     按 goal ID 过滤
  --session <会话>     按 session_id / tmux 会话名过滤
  --cmd <子命令>       只看 cmd 事件里指定子命令（如 start、finish）
  --grep <关键词>      按关键词过滤（不区分大小写，匹配 detail/error/argv 等字符串字段）
  --since <时间>       只看该时间之后的记录（epoch 秒 / YYYY-MM-DD / YYYY-MM-DD HH:MM[:SS] / 10m、2h、1d）
  --until <时间>       只看该时间之前的记录（同上；YYYY-MM-DD 截止到当天 23:59:59）
  --json               输出原始 JSON 行（不做可读格式化）
  --events             查看 events.log（与 vibe-anchor 共享的会话级事件，含轮转分片）
  --watchdog           查看 goal-watchdog.log 文本（含轮转分片 .1..N）
  --summary [--json]   汇总匹配的日志：各事件次数、cmd 成功率与耗时、错误 Top、时间范围
  --stats [--json]     查看各日志/归档的磁盘占用与 [logging] 上限（含 stats_extra）
  --prune [--all]      立即清理归档（当前项目；加 --all 则所有项目），打印释放量
  --dir <路径>         指定项目目录（默认当前目录）
  -h, --help           显示本帮助

可读输出字段（非 --json 时）：
  cmd 行：     <时间> [cmd <角色>] <sub（与 cmd 同值；旧记录无 sub 时回退 cmd）> <outcome> <耗时>ms
               [exit=<退出码>] [goal=<GOAL_ID>] [session=<会话>] [错误：<error>] [argv=[<脱敏参数>]]
               —— exit_code 仅数值（或数字字符串）时显示为 exit=N；JSON 里同时有 cmd 与 sub。
  validate 行：<时间> [validate <角色>] <outcome（timeout 显示为 timeout（超时））> <耗时>ms
               cmd=[<命令>] [— <summary>] [goal=<GOAL_ID>] [session=<会话>] [cursor=<任务>]
               —— JSON 里的 goal_id/session_id/cursor 由当前上下文或 goal state 填充，取不到留空。

配置：~/.config/vibe-anchor/config.toml 的 [logging] 段（goal_log_mb/goal_log_keep、
events_log_mb/events_log_keep、watchdog_log_mb/watchdog_log_keep、archive_keep、
archive_max_mb、max_total_mb）。
";

fn cmd_logs(dir: &Path, rest: &[String]) -> Result<i32, String> {
    if rest.iter().any(|a| a == "-h" || a == "--help") {
        print!("{LOGS_USAGE}");
        return Ok(0);
    }
    // 参数白名单校验（未知参数直接报错，避免拼错时静默忽略）
    let value_flags = [
        "--tail",
        "--event",
        "--outcome",
        "--goal",
        "--session",
        "--cmd",
        "--grep",
        "--since",
        "--until",
        "--dir",
    ];
    let bool_flags = [
        "--all",
        "--json",
        "--watchdog",
        "--events",
        "--summary",
        "--stats",
        "--prune",
        "--help",
        "-h",
    ];
    let mut i = 0usize;
    while i < rest.len() {
        let a = &rest[i];
        if bool_flags.contains(&a.as_str()) {
            i += 1;
            continue;
        }
        if value_flags.contains(&a.as_str()) {
            if rest.get(i + 1).is_none() {
                return Err(format!("{a} 需要跟一个值"));
            }
            i += 2;
            continue;
        }
        if value_flags.iter().any(|f| a.starts_with(&format!("{f}="))) {
            i += 1;
            continue;
        }
        if a.starts_with('-') {
            return Err(format!("logs 未知参数：{a}\n\n{LOGS_USAGE}"));
        }
        return Err(format!("logs 不接受位置参数：{a}\n\n{LOGS_USAGE}"));
    }
    let all = rest.iter().any(|a| a == "--all");
    let json = rest.iter().any(|a| a == "--json");
    let watchdog = rest.iter().any(|a| a == "--watchdog");
    let show_events = rest.iter().any(|a| a == "--events");
    let summary = rest.iter().any(|a| a == "--summary");
    let stats = rest.iter().any(|a| a == "--stats");
    let prune = rest.iter().any(|a| a == "--prune");
    let tail: usize = match arg_value(rest, "--tail") {
        Some(v) => v
            .parse::<usize>()
            .map_err(|_| format!("--tail 需要非负整数：{v}"))?,
        None => 50,
    };
    let now = crate::util::now_secs();
    let since: Option<i64> = match arg_value(rest, "--since") {
        Some(v) => Some(parse_time_arg(&v, now, false).map_err(|e| format!("--since {e}"))?),
        None => None,
    };
    let until: Option<i64> = match arg_value(rest, "--until") {
        Some(v) => Some(parse_time_arg(&v, now, true).map_err(|e| format!("--until {e}"))?),
        None => None,
    };
    if let (Some(a), Some(b)) = (since, until)
        && a > b
    {
        return Err(format!("时间窗口无效：--since {a} 大于 --until {b}"));
    }
    let base_dir = match arg_value(rest, "--dir") {
        Some(d) => PathBuf::from(d),
        None => dir.to_path_buf(),
    };
    let project = resolve_project_dir(&base_dir);
    let self_dir = project.to_string_lossy().to_string();

    if prune {
        return cmd_logs_prune(&project, all, json);
    }
    if stats {
        return cmd_logs_stats(&project, all, json);
    }
    let events_filter = arg_values_all(rest, "--event");
    let outcomes_filter = arg_values_all(rest, "--outcome");
    let goals = arg_values_all(rest, "--goal");
    let sessions = arg_values_all(rest, "--session");
    let cmds = arg_values_all(rest, "--cmd");
    let greps = arg_values_all(rest, "--grep");
    let ts_in_window = |ts: i64| -> bool {
        if ts <= 0 {
            // 缺 ts / 非数字的旧记录：只在没设时间窗口时保留
            return since.is_none() && until.is_none();
        }
        since.is_none_or(|a| ts >= a) && until.is_none_or(|b| ts <= b)
    };
    // 递归收集 JSON 值里所有字符串（含嵌套对象/数组），供 --grep 做不区分大小写子串匹配
    fn json_has_str(v: &serde_json::Value, needle_lower: &str) -> bool {
        match v {
            serde_json::Value::String(s) => s.to_lowercase().contains(needle_lower),
            serde_json::Value::Array(arr) => arr.iter().any(|x| json_has_str(x, needle_lower)),
            serde_json::Value::Object(map) => map.values().any(|x| json_has_str(x, needle_lower)),
            _ => false,
        }
    }

    if show_events {
        let ev_path = crate::events::events_path();
        let ev_files: Vec<serde_json::Value> = crate::events::log_files_old_to_new(&ev_path)
            .iter()
            .map(|p| {
                serde_json::json!({
                    "path": p.to_string_lossy(),
                    "bytes": std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                })
            })
            .collect();
        let raw = crate::events::read_all_lines(&ev_path);
        let mut matched: Vec<(serde_json::Value, String)> = Vec::new();
        for line in raw {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
            if !events_filter.is_empty() && !events_filter.iter().any(|f| f == s("event")) {
                continue;
            }
            if !sessions.is_empty() {
                let hit = [s("session"), s("caller_session")]
                    .iter()
                    .any(|x| !x.is_empty() && sessions.iter().any(|f| f == x));
                if !hit {
                    continue;
                }
            }
            if !greps.is_empty() && !greps.iter().any(|g| json_has_str(&v, &g.to_lowercase())) {
                continue;
            }
            if !ts_in_window(v.get("ts").and_then(|x| x.as_i64()).unwrap_or(0)) {
                continue;
            }
            matched.push((v, line));
        }
        let slice = if tail == 0 || matched.len() <= tail {
            &matched[..]
        } else {
            &matched[matched.len() - tail..]
        };
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "path": ev_path.to_string_lossy(),
                    "files": ev_files,
                    "lines": slice.iter().map(|(_, l)| l.clone()).collect::<Vec<_>>(),
                }))
                .unwrap()
            );
        } else {
            if slice.is_empty() {
                println!("（没有匹配的事件日志：{}）", ev_path.display());
                return Ok(0);
            }
            println!(
                "vibe-anchor 事件日志（显示最近 {} 条，共匹配 {} 条；源：{}）",
                slice.len(),
                matched.len(),
                ev_path.display()
            );
            for (v, _) in slice {
                println!("{}", event_log_entry_line(v));
            }
        }
        return Ok(0);
    }

    if watchdog {
        let wd_path = crate::goallog::watchdog_log_path();
        let wd_files: Vec<serde_json::Value> = crate::events::log_files_old_to_new(&wd_path)
            .iter()
            .map(|p| {
                serde_json::json!({
                    "path": p.to_string_lossy(),
                    "bytes": std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                })
            })
            .collect();
        let raw = crate::events::read_all_lines(&wd_path);
        let mut matched: Vec<String> = Vec::new();
        for l in raw {
            if !all {
                let ok = watchdog_line_dir(&l)
                    .map(|d| same_dir(d, &self_dir))
                    .unwrap_or(false);
                if !ok {
                    continue;
                }
            }
            if !sessions.is_empty() {
                let sess = watchdog_line_session(&l).unwrap_or("");
                if !sessions.iter().any(|f| f == sess) {
                    continue;
                }
            }
            matched.push(l);
        }
        let slice: &[String] = if tail == 0 || matched.len() <= tail {
            &matched
        } else {
            &matched[matched.len() - tail..]
        };
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "path": wd_path.to_string_lossy(),
                    "files": wd_files,
                    "lines": slice,
                }))
                .unwrap()
            );
        } else {
            if slice.is_empty() {
                println!("（没有匹配的看门狗日志：{}）", wd_path.display());
            }
            for l in slice {
                println!("{l}");
            }
        }
        return Ok(0);
    }

    let log_path = crate::goallog::goal_log_path();
    let raw = crate::events::read_all_lines(&log_path);
    let mut matched: Vec<(serde_json::Value, String)> = Vec::new();
    for line in raw {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue; // 坏行/非 JSON 行容错跳过
        };
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
        if !all && !same_dir(s("dir"), &self_dir) {
            continue;
        }
        if !events_filter.is_empty() && !events_filter.iter().any(|f| f == s("event")) {
            continue;
        }
        if !goals.is_empty() && !goals.iter().any(|f| f == s("goal_id")) {
            continue;
        }
        if !sessions.is_empty() {
            let hit = [s("session_id"), s("session"), s("caller_session")]
                .iter()
                .any(|x| !x.is_empty() && sessions.iter().any(|f| f == x));
            if !hit {
                continue;
            }
        }
        if !cmds.is_empty() {
            if s("event") != "cmd" || !cmds.iter().any(|f| f == s("cmd")) {
                continue;
            }
        }
        if !outcomes_filter.is_empty() && !outcomes_filter.iter().any(|f| f == s("outcome")) {
            continue;
        }
        if !ts_in_window(v.get("ts").and_then(|x| x.as_i64()).unwrap_or(0)) {
            continue;
        }
        if !greps.is_empty() && !greps.iter().any(|g| json_has_str(&v, &g.to_lowercase())) {
            continue;
        }
        matched.push((v, line));
    }
    let slice = if tail == 0 || matched.len() <= tail {
        &matched[..]
    } else {
        &matched[matched.len() - tail..]
    };
    if summary {
        return cmd_logs_summary(slice, matched.len(), &project, all, json);
    }
    if json {
        for (_, line) in slice {
            println!("{line}");
        }
        return Ok(0);
    }
    if slice.is_empty() {
        println!("（没有匹配的日志：{}）", log_path.display());
        return Ok(0);
    }
    let scope = if all {
        "全部项目".to_string()
    } else {
        format!("项目 {}", project.display())
    };
    println!(
        "vibe-goal 日志（{scope}；显示最近 {} 条，共匹配 {} 条；源：{}）",
        slice.len(),
        matched.len(),
        log_path.display()
    );
    for (v, _) in slice {
        println!("{}", log_entry_line(v));
    }
    Ok(0)
}

/// 从已匹配的 goal.log 记录构建 `logs --summary` 的统计结果（纯函数，便于单测）。
/// 返回的 JSON 字段：by_event、by_outcome（cmd 事件）、commands、errors_top、total_lines、
/// 以及 earliest_ts / latest_ts 与结构化错误文本计数。
fn build_logs_summary(matched: &[(serde_json::Value, String)]) -> serde_json::Value {
    use std::collections::BTreeMap;
    let mut by_event: BTreeMap<String, usize> = BTreeMap::new();
    let mut cmd_by_outcome: BTreeMap<String, usize> = BTreeMap::new();
    // cmd 子命令 → (次数, 总耗时, 最大耗时)
    let mut per_cmd: BTreeMap<String, (usize, u64, u64)> = BTreeMap::new();
    let mut errors: BTreeMap<String, usize> = BTreeMap::new();
    let mut earliest = i64::MAX;
    let mut latest = i64::MIN;
    for (v, _) in matched {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
        let ev = s("event");
        *by_event.entry(ev.to_string()).or_insert(0) += 1;
        if let Some(ts) = v.get("ts").and_then(|x| x.as_i64())
            && ts > 0
        {
            earliest = earliest.min(ts);
            latest = latest.max(ts);
        }
        let outcome = s("outcome");
        if ev == "cmd" {
            if !outcome.is_empty() {
                *cmd_by_outcome.entry(outcome.to_string()).or_insert(0) += 1;
            }
            let c = s("cmd");
            let d = v.get("duration_ms").and_then(|x| x.as_u64()).unwrap_or(0);
            let e = per_cmd.entry(c.to_string()).or_insert((0, 0, 0));
            e.0 += 1;
            e.1 = e.1.saturating_add(d);
            e.2 = e.2.max(d);
        }
        let err = s("error");
        if !err.is_empty() {
            *errors.entry(err.to_string()).or_insert(0) += 1;
        }
    }
    let mut commands: Vec<serde_json::Value> = per_cmd
        .iter()
        .map(|(cmd, (n, sum, max))| {
            serde_json::json!({
                "cmd": cmd,
                "count": n,
                "avg_duration_ms": if *n > 0 { *sum as f64 / *n as f64 } else { 0.0 },
                "max_duration_ms": max,
            })
        })
        .collect();
    commands.sort_by(|a, b| {
        b["count"]
            .as_u64()
            .cmp(&a["count"].as_u64())
            .then_with(|| a["cmd"].as_str().cmp(&b["cmd"].as_str()))
    });
    let mut err_pairs: Vec<(String, usize)> = errors.into_iter().collect();
    err_pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    err_pairs.truncate(10);
    // 平均耗时取全 cmd 事件的平均（按 duration_ms，缺省 0）
    let (err_total, err_sum, err_max) = matched
        .iter()
        .filter(|(v, _)| {
            v.get("error")
                .and_then(|x| x.as_str())
                .is_some_and(|x| !x.is_empty())
        })
        .fold((0usize, 0u64, 0u64), |(n, sum, max), (v, _)| {
            let d = v.get("duration_ms").and_then(|x| x.as_u64()).unwrap_or(0);
            (n + 1, sum.saturating_add(d), max.max(d))
        });
    let _ = (err_total, err_sum, err_max);
    serde_json::json!({
        "total_lines": matched.len(),
        "by_event": by_event,
        "by_outcome": cmd_by_outcome,
        "commands": commands,
        "errors_top": err_pairs.iter().map(|(e, n)| serde_json::json!({"error": e, "count": n})).collect::<Vec<_>>(),
        "earliest_ts": if earliest == i64::MAX { serde_json::Value::Null } else { serde_json::json!(earliest) },
        "latest_ts": if latest == i64::MIN { serde_json::Value::Null } else { serde_json::json!(latest) },
        "earliest_time": if earliest == i64::MAX { String::new() } else { crate::util::fmt_time(earliest) },
        "latest_time": if latest == i64::MIN { String::new() } else { crate::util::fmt_time(latest) },
    })
}

/// `logs --summary [--json]`：对与 `logs` 相同的过滤结果做聚合统计。
fn cmd_logs_summary(
    matched: &[(serde_json::Value, String)],
    matched_total: usize,
    project: &Path,
    all: bool,
    json: bool,
) -> Result<i32, String> {
    let sm = build_logs_summary(matched);
    if json {
        println!("{}", serde_json::to_string_pretty(&sm).unwrap());
        return Ok(0);
    }
    let scope = if all {
        "全部项目".to_string()
    } else {
        format!("项目 {}", project.display())
    };
    if matched.is_empty() {
        println!("vibe-goal 日志汇总（{scope}）：没有匹配的日志（0 条）");
        return Ok(0);
    }
    println!(
        "vibe-goal 日志汇总（{scope}；共匹配 {} 条{}；源：{}）",
        matched.len(),
        if matched_total > matched.len() {
            format!(
                "，过滤后共 {matched_total} 条、按 --tail 取最近 {} 条",
                matched.len()
            )
        } else {
            String::new()
        },
        crate::goallog::goal_log_path().display()
    );
    if let Some(be) = sm["by_event"].as_object() {
        let parts: Vec<String> = be.iter().map(|(k, v)| format!("{k}={v}")).collect();
        println!("  事件分布：{}", parts.join("  "));
    }
    let cmd_total: usize = sm["by_outcome"]
        .as_object()
        .map(|o| o.values().filter_map(|v| v.as_u64()).sum::<u64>() as usize)
        .unwrap_or(0);
    if cmd_total > 0 {
        let ok = sm["by_outcome"]["ok"].as_u64().unwrap_or(0) as f64;
        let rate = ok / cmd_total as f64 * 100.0;
        let parts: Vec<String> = sm["by_outcome"]
            .as_object()
            .map(|o| o.iter().map(|(k, v)| format!("{k}={v}")).collect())
            .unwrap_or_default();
        println!("  cmd 结果：{}（成功率 {:.1}%）", parts.join("  "), rate);
        let cmds: Vec<String> = sm["commands"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|c| {
                        format!(
                            "{}×{}（avg {:.1}ms / max {}ms）",
                            c["cmd"].as_str().unwrap_or(""),
                            c["count"].as_u64().unwrap_or(0),
                            c["avg_duration_ms"].as_f64().unwrap_or(0.0),
                            c["max_duration_ms"].as_u64().unwrap_or(0)
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !cmds.is_empty() {
            println!("  cmd 耗时：{}", cmds.join("；"));
        }
    }
    if let Some(errs) = sm["errors_top"].as_array()
        && !errs.is_empty()
    {
        println!("  错误 Top：");
        for (i, e) in errs.iter().enumerate() {
            println!(
                "    {}. {} ×{}",
                i + 1,
                e["error"].as_str().unwrap_or(""),
                e["count"].as_u64().unwrap_or(0)
            );
        }
    }
    if !sm["earliest_ts"].is_null() {
        println!(
            "  时间范围：{} → {}",
            sm["earliest_time"].as_str().unwrap_or(""),
            sm["latest_time"].as_str().unwrap_or("")
        );
    }
    Ok(0)
}

/// `logs --prune [--all]`：按 [logging] 的 archive_keep / archive_max_mb 立即清理归档。
fn cmd_logs_prune(project: &Path, all: bool, json: bool) -> Result<i32, String> {
    let lg = crate::config::Config::load()
        .map(|c| c.logging)
        .unwrap_or_default();
    let dirs = project_dirs_scope(project, all);
    let mut total = ArchivePruneStats::default();
    let mut projects_report: Vec<serde_json::Value> = Vec::new();
    let mut per_project_text: Vec<String> = Vec::new();
    for pd in &dirs {
        let mut proj_rm = 0usize;
        let mut proj_rm_bytes = 0u64;
        for ad in archive_dirs_for_project(pd) {
            let s = prune_archive_dir(&ad, &lg);
            if s.files_removed > 0 {
                proj_rm += s.files_removed;
                proj_rm_bytes = proj_rm_bytes.saturating_add(s.bytes_removed);
            }
            total.files_removed += s.files_removed;
            total.bytes_removed = total.bytes_removed.saturating_add(s.bytes_removed);
            total.files_kept += s.files_kept;
            total.bytes_kept = total.bytes_kept.saturating_add(s.bytes_kept);
        }
        if proj_rm > 0 {
            crate::goallog::log(
                "archive",
                &format!(
                    "prune 清理旧归档 {} 份 / {} 字节",
                    proj_rm,
                    fmt_bytes_human(proj_rm_bytes)
                ),
                serde_json::json!({
                    "op": "prune",
                    "dir": pd.to_string_lossy(),
                    "removed": proj_rm,
                    "removed_bytes": proj_rm_bytes,
                    "keep": lg.archive_keep,
                    "max_bytes": lg.archive_max_bytes(),
                }),
            );
            projects_report.push(serde_json::json!({
                "dir": pd.to_string_lossy(),
                "files_removed": proj_rm,
                "bytes_removed": proj_rm_bytes,
            }));
            per_project_text.push(format!(
                "  {} — 删除 {} 份 / {}",
                pd.display(),
                proj_rm,
                fmt_bytes_human(proj_rm_bytes)
            ));
        }
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "projects": projects_report,
                "files_removed": total.files_removed,
                "bytes_removed": total.bytes_removed,
                "files_kept": total.files_kept,
                "bytes_kept": total.bytes_kept,
                "archive_keep": lg.archive_keep,
                "archive_max_mb": lg.archive_max_mb,
            }))
            .unwrap()
        );
    } else if total.files_removed == 0 {
        println!(
            "已清理归档：无需清理（删除 0 份；保留 {} 份 / {}）",
            total.files_kept,
            fmt_bytes_human(total.bytes_kept)
        );
    } else {
        println!(
            "已清理归档：删除 {} 份 / {}；保留 {} 份 / {}（每目录 ≤{} 份、≤{} MiB，至少保留最新 1 份）",
            total.files_removed,
            fmt_bytes_human(total.bytes_removed),
            total.files_kept,
            fmt_bytes_human(total.bytes_kept),
            lg.archive_keep,
            lg.archive_max_mb
        );
        for l in per_project_text {
            println!("{l}");
        }
    }
    Ok(0)
}

/// `logs --stats [--json]`：输出各日志/归档占用与 [logging] 上限。
fn cmd_logs_stats(project: &Path, all: bool, json: bool) -> Result<i32, String> {
    let lg = crate::config::Config::load()
        .map(|c| c.logging)
        .unwrap_or_default();
    let goal_path = crate::goallog::goal_log_path();
    let wd_path = crate::goallog::watchdog_log_path();
    let events_path = crate::events::events_path();
    let (goal_bytes, goal_files) = crate::goallog::log_family_bytes(&goal_path);
    let (wd_bytes, wd_files) = crate::goallog::log_family_bytes(&wd_path);
    let (ev_bytes, ev_files) = crate::goallog::log_family_bytes(&events_path);
    let dirs = project_dirs_scope(project, all);
    let mut arch_dirs = 0usize;
    let mut arch_files = 0usize;
    let mut arch_bytes = 0u64;
    let mut per_project: Vec<(PathBuf, usize, u64)> = Vec::new();
    for pd in &dirs {
        let mut p_files = 0usize;
        let mut p_bytes = 0u64;
        for ad in archive_dirs_for_project(pd) {
            let (n, b) = dir_file_stats(&ad);
            arch_dirs += 1;
            p_files += n;
            p_bytes = p_bytes.saturating_add(b);
            arch_files += n;
            arch_bytes = arch_bytes.saturating_add(b);
        }
        if p_files > 0 {
            per_project.push((pd.clone(), p_files, p_bytes));
        }
    }
    let files_json = |files: &[(PathBuf, u64)]| -> Vec<serde_json::Value> {
        files
            .iter()
            .map(|(p, b)| serde_json::json!({"path": p.to_string_lossy(), "bytes": b}))
            .collect()
    };
    // stats_extra：goal.log 事件计数、最近写入 ts、总上限占用率、归档最近 mtime
    let mut goal_event_counts: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut last_write_ts: i64 = 0;
    for line in crate::events::read_all_lines(&goal_path) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) {
            if let Some(ev) = v.get("event").and_then(|x| x.as_str()) {
                *goal_event_counts.entry(ev.to_string()).or_insert(0) += 1;
            }
            if let Some(ts) = v.get("ts").and_then(|x| x.as_i64()) {
                last_write_ts = last_write_ts.max(ts);
            }
        }
    }
    let cap_usage_pct: f64 = if lg.max_total_mb == 0 || lg.max_total_bytes() == 0 {
        0.0
    } else {
        (goal_bytes + wd_bytes) as f64 / lg.max_total_bytes() as f64 * 100.0
    };
    let archive_last_mtime: u64 = dirs
        .iter()
        .flat_map(|pd| archive_dirs_for_project(pd))
        .flat_map(|ad| std::fs::read_dir(&ad).into_iter().flatten().flatten())
        .filter_map(|e| e.metadata().ok().and_then(|m| m.modified().ok()))
        .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .max()
        .unwrap_or(0);
    let stats_extra = serde_json::json!({
        "goal_event_counts": goal_event_counts,
        "last_write_ts": last_write_ts,
        "last_write_time": if last_write_ts > 0 { crate::util::fmt_time(last_write_ts) } else { String::new() },
        "cap_usage_pct": cap_usage_pct,
        "archive_last_mtime": archive_last_mtime,
    });
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "logging": lg,
                "units_note": "limit fields in MiB; 0 means disabled",
                "stats_extra": stats_extra,
                "goal_log": {
                    "path": goal_path.to_string_lossy(),
                    "total_bytes": goal_bytes,
                    "limit_bytes": lg.goal_max_bytes(),
                    "keep": lg.goal_log_keep,
                    "files": files_json(&goal_files),
                },
                "watchdog_log": {
                    "path": wd_path.to_string_lossy(),
                    "total_bytes": wd_bytes,
                    "limit_bytes": lg.watchdog_max_bytes(),
                    "keep": lg.watchdog_log_keep,
                    "files": files_json(&wd_files),
                },
                "events_log": {
                    "path": events_path.to_string_lossy(),
                    "total_bytes": ev_bytes,
                    "limit_bytes": lg.events_max_bytes(),
                    "keep": lg.events_log_keep,
                    "files": files_json(&ev_files),
                },
                "total_bytes": goal_bytes + wd_bytes,
                "max_total_bytes": lg.max_total_bytes(),
                "archive": {
                    "dirs": arch_dirs,
                    "files": arch_files,
                    "bytes": arch_bytes,
                    "archive_keep": lg.archive_keep,
                    "archive_max_bytes": lg.archive_max_bytes(),
                    "projects": per_project.iter().map(|(p, n, b)| serde_json::json!({
                        "dir": p.to_string_lossy(),
                        "files": n,
                        "bytes": b,
                    })).collect::<Vec<_>>(),
                },
            }))
            .unwrap()
        );
        return Ok(0);
    }
    let scope = if all {
        format!("全部项目（{} 个）", dirs.len())
    } else {
        format!("项目 {}", project.display())
    };
    let limit_txt = |mb: u64, keep: u32| -> String {
        if mb == 0 {
            format!("不按大小轮转（保留 {keep} 份）")
        } else {
            format!("轮转 {mb} MiB × {keep} 份")
        }
    };
    let print_files = |label: &str, total: u64, files: &[(PathBuf, u64)], lim: String| {
        let n = files.len();
        println!(
            "  {label:<18} {:>10}  （{n} 个文件；{lim}）",
            fmt_bytes_human(total)
        );
        for (p, b) in files {
            let name = p
                .file_name()
                .map(|x| x.to_string_lossy().to_string())
                .unwrap_or_default();
            println!(
                "      {name:<28} {:>10}  {}",
                fmt_bytes_human(*b),
                p.display()
            );
        }
    };
    println!("vibe-goal 日志占用与上限（{scope}）");
    print_files(
        "goal.log",
        goal_bytes,
        &goal_files,
        limit_txt(lg.goal_log_mb, lg.goal_log_keep),
    );
    print_files(
        "goal-watchdog.log",
        wd_bytes,
        &wd_files,
        limit_txt(lg.watchdog_log_mb, lg.watchdog_log_keep),
    );
    let total_cap = if lg.max_total_mb == 0 {
        "不限制".to_string()
    } else {
        format!("{}（未超限）", fmt_bytes_human(lg.max_total_bytes()))
    };
    if lg.max_total_mb != 0 && goal_bytes + wd_bytes > lg.max_total_bytes() {
        println!(
            "  goal+watchdog 合计 {:>10} / 总上限 {}（已超限，下次写入会从最旧分片删起）",
            fmt_bytes_human(goal_bytes + wd_bytes),
            fmt_bytes_human(lg.max_total_bytes())
        );
    } else {
        println!(
            "  goal+watchdog 合计 {:>10} / 总上限 {total_cap}",
            fmt_bytes_human(goal_bytes + wd_bytes)
        );
    }
    print_files(
        "events.log",
        ev_bytes,
        &ev_files,
        format!(
            "{}；与 vibe-anchor 共享",
            limit_txt(lg.events_log_mb, lg.events_log_keep)
        ),
    );
    println!(
        "  {:<18} {:>10}  （{arch_dirs} 个归档目录 / {arch_files} 份；每目录保留 ≤{keep} 份、≤{max} MiB，至少保留最新 1 份）",
        "archive",
        fmt_bytes_human(arch_bytes),
        keep = lg.archive_keep,
        max = lg.archive_max_mb
    );
    for (pd, n, b) in &per_project {
        println!(
            "      {} — {} 份 / {}",
            pd.display(),
            n,
            fmt_bytes_human(*b)
        );
    }
    let ev_txt: Vec<String> = goal_event_counts
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    if lg.max_total_mb != 0 {
        println!(
            "  汇总：goal.log 事件 {}；最近写入 {}；总上限占用 {:.1}%；归档最近写入 {}",
            if ev_txt.is_empty() {
                "0 条".to_string()
            } else {
                ev_txt.join("  ")
            },
            if stats_extra["last_write_time"]
                .as_str()
                .unwrap_or("")
                .is_empty()
            {
                "-".to_string()
            } else {
                stats_extra["last_write_time"]
                    .as_str()
                    .unwrap_or("")
                    .to_string()
            },
            cap_usage_pct,
            if archive_last_mtime > 0 {
                crate::util::fmt_time(archive_last_mtime as i64)
            } else {
                "-".to_string()
            }
        );
    } else {
        println!(
            "  汇总：goal.log 事件 {}；最近写入 {}；总上限未启用；归档最近写入 {}",
            if ev_txt.is_empty() {
                "0 条".to_string()
            } else {
                ev_txt.join("  ")
            },
            if stats_extra["last_write_time"]
                .as_str()
                .unwrap_or("")
                .is_empty()
            {
                "-".to_string()
            } else {
                stats_extra["last_write_time"]
                    .as_str()
                    .unwrap_or("")
                    .to_string()
            },
            if archive_last_mtime > 0 {
                crate::util::fmt_time(archive_last_mtime as i64)
            } else {
                "-".to_string()
            }
        );
    }
    Ok(0)
}

fn cmd_audit(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let _ = update_state(dir, sync_transcript_tokens);
    let st = load_state(dir).ok_or("当前目录没有 goal")?;
    let now = now_secs();
    let a = build_audit(&st, now);
    let p = goal_dir(dir).join("audit.json");
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 goal 目录失败：{e}"))?;
    }
    write_atomic(&p, &serde_json::to_string_pretty(&a).unwrap())
        .map_err(|e| format!("写 audit.json 失败：{e}"))?;
    if rest.iter().any(|x| x == "--json") {
        println!("{}", serde_json::to_string_pretty(&a).unwrap());
    } else {
        print!("{}", render_audit(&a));
        println!("审计已写入：{}", p.display());
    }
    Ok(0)
}

fn cmd_verify(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let st = load_state(dir).ok_or("当前目录没有 goal")?;
    let idx = if let Some(id) = arg_value(rest, "--task") {
        st.tasks
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| format!("没有任务 {id}"))?
    } else {
        active_task_index(&st).ok_or("没有正在执行的任务")?
    };
    let t = &st.tasks[idx];
    let items = verify_checks(&st, idx, dir);
    let all_ok = items.iter().all(|i| i.pass);
    println!(
        "goal verify：{} {}（{}）",
        t.id,
        title_without_id(t),
        if all_ok {
            "全部通过 ✓"
        } else {
            "存在未通过项 ✗"
        }
    );
    for it in &items {
        println!(
            "  [{}] {} — {}",
            if it.pass { "PASS" } else { "FAIL" },
            it.name,
            it.detail
        );
    }
    // 标准体检：与 status / 报告同一措辞，避免三个地方口径不一致
    let audit_line = criteria_audit_line(&st);
    let audit_ok = criteria_audit(&st).is_empty();
    println!(
        "  [{}] {}",
        if audit_ok { "PASS" } else { "FAIL" },
        audit_line
    );
    // 证据可复核率：形式化证据（只有描述）不算「做到」，与 status/报告同一措辞
    let (loc, rep, form, _) = evidence_reviewability_stats(&st, dir);
    let review_line = reviewability_line(&st, dir);
    let review_ok = form == 0 || (loc + rep) * 2 >= (loc + rep + form);
    println!(
        "  [{}] {}",
        if review_ok { "PASS" } else { "FAIL" },
        review_line
    );
    if rest.iter().any(|a| a == "--json") {
        let v: Vec<serde_json::Value> = items
            .iter()
            .map(|i| serde_json::json!({"name": i.name, "pass": i.pass, "detail": i.detail}))
            .collect();
        println!("{}", serde_json::to_string_pretty(&v).unwrap());
    }
    // 目标覆盖：目标里的要求有没有任务承接（与报告结论、start 门禁同一措辞）
    let cov = mission_coverage(&st);
    let cov_ok = cov.iter().all(|c| c.covered());
    println!(
        "  [{}] {}",
        if cov_ok { "PASS" } else { "FAIL" },
        mission_coverage_line(&st)
    );
    // 交付前质询：与 achieve/finish 同一门禁，verify 提前把「证据对不上标准」暴露出来
    let quorum = quorum_gate(t, dir, "verify");
    let quorum_ok = quorum.is_ok();
    println!(
        "  [{}] {}",
        if quorum_ok { "PASS" } else { "FAIL" },
        quorum_summary_line(t, dir)
    );
    if all_ok && audit_ok && review_ok && quorum_ok && cov_ok {
        println!("→ 可以 `vibe-goal achieve`。");
        Ok(0)
    } else {
        println!("→ 修掉 FAIL 项后再 achieve。");
        Ok(1)
    }
}

fn cmd_retro(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    let now = now_secs();
    let text = render_retro(&st, now);
    let p = goal_dir(dir).join("retro.md");
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 goal 目录失败：{e}"))?;
    }
    write_atomic(&p, &text).map_err(|e| format!("写复盘失败：{e}"))?;
    if rest.iter().any(|a| a == "--print") {
        // `--print` 只是预览：不再往 history 追加 `retro` 事件，
        // 否则重复预览会在交付报告的过程记录里刷出一串「复盘（与上文重复，已省略）」。
        print!("{text}");
    } else {
        push_history(&mut st, "retro", &p.display().to_string());
        save_state(dir, &st)?;
        println!("复盘已生成：{}", p.display());
    }
    Ok(0)
}

fn cmd_pause(dir: &Path) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    if st.lifecycle != L_PURSUING {
        return Err(format!("只有 pursuing 可以 pause（当前 {}）", st.lifecycle));
    }
    st.lifecycle = L_PAUSED.into();
    st.budget.paused_at = now_secs();
    push_history(&mut st, "paused", "");
    save_state(dir, &st)?;
    println!("goal 已暂停（paused），Stop hook 不会再续跑；`vibe-goal resume` 恢复。");
    Ok(0)
}

fn cmd_resume(dir: &Path) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    match st.lifecycle.as_str() {
        L_PAUSED => {
            if st.budget.paused_at > 0 {
                st.budget.paused_total_secs += (now_secs() - st.budget.paused_at).max(0);
                st.budget.paused_at = 0;
            }
            st.lifecycle = L_PURSUING.into();
            push_history(&mut st, "resumed", "");
            save_state(dir, &st)?;
            println!("goal 已恢复（pursuing）。");
            Ok(0)
        }
        L_BUDGET => {
            println!(
                "goal 处于 budget-limited；请用 `vibe-goal extend --turns N|--tokens N|--minutes N` 或重新 `goal start --force`。"
            );
            Ok(1)
        }
        other => {
            println!("当前状态 {other}，无需 resume。");
            Ok(1)
        }
    }
}

fn cmd_extend(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    let mut changed = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--turns" | "--max-iter" => {
                i += 1;
                st.budget.turns_max = parse_amount(rest.get(i).map(String::as_str).unwrap_or(""))?;
                changed = true;
            }
            "--tokens" | "--token-budget" => {
                i += 1;
                st.budget.tokens_max = parse_tokens(rest.get(i).map(String::as_str).unwrap_or(""))?;
                changed = true;
            }
            "--minutes" | "--time-budget" => {
                i += 1;
                st.budget.minutes_max =
                    parse_minutes(rest.get(i).map(String::as_str).unwrap_or(""))?;
                changed = true;
            }
            _ => {}
        }
        i += 1;
    }
    if !changed {
        return Err("用法：vibe-goal extend [--turns N] [--tokens N] [--minutes N]".into());
    }
    // extend 之后重新按新预算评估 lifecycle：如果加完预算仍然不够（比如只加了 tokens 但 turns 仍耗尽），
    // 保持 budget-limited 并明确告诉用户还差哪一轴，而不是假恢复后再立刻停。
    if st.lifecycle == L_BUDGET {
        let now = now_secs();
        if let Some((axis, detail)) = budget_exhausted_detail(&st, now) {
            push_history(&mut st, "extended-still-limited", &detail);
            save_state(dir, &st)?;
            return Err(format!(
                "预算已更新（turns≤{} tokens≤{} minutes≤{}），但仍有轴耗尽：{axis}。需要继续请再 extend 对应轴。",
                st.budget.turns_max, st.budget.tokens_max, st.budget.minutes_max
            ));
        }
        st.lifecycle = L_PURSUING.into();
        st.budget.paused_at = 0;
        st.ended_at = None;
        st.ended_reason = None;
        push_history(&mut st, "extended", "");
    }
    save_state(dir, &st)?;
    println!(
        "预算已更新：turns≤{} tokens≤{} minutes≤{}（lifecycle={}）",
        st.budget.turns_max, st.budget.tokens_max, st.budget.minutes_max, st.lifecycle
    );
    Ok(0)
}

fn cmd_abandon(dir: &Path, rest: &[String]) -> Result<i32, String> {
    let mut st = load_state(dir).ok_or("当前目录没有 goal")?;
    let reason = if rest.is_empty() {
        "abandoned".into()
    } else {
        rest.join(" ")
    };
    st.lifecycle = L_UNMET.into();
    st.ended_at = Some(now_secs());
    st.ended_reason = Some(reason.clone());
    push_history(&mut st, "abandoned", &reason);
    save_state(dir, &st)?;
    println!("goal 已放弃（unmet）：{reason}");
    Ok(0)
}

/// clear 只清当前会话的 goal（有显式会话 ID 时绝不碰其他会话目录）；
/// 目标不存在时直接返回，不创建空会话目录/锁文件。
fn cmd_clear(dir: &Path) -> Result<i32, String> {
    let sid = current_session_id();
    let gd = resolve_session_goal_dir(dir, &sid);
    if !gd.is_dir() && !gd.join("state.json").is_file() {
        println!("当前目录没有 goal。");
        return Ok(0);
    }
    // 仅在本会话目录已存在时加锁清理，避免 flock 先建出空目录
    let _lock = flock_goal_for(dir, &sid)?;
    if gd.exists() {
        std::fs::remove_dir_all(&gd).map_err(|e| format!("清理 goal 目录失败：{e}"))?;
        println!("已清除 goal 状态：{}", gd.display());
    } else {
        println!("当前目录没有 goal。");
    }
    Ok(0)
}

/// 从参数里解析并剥离显式 `--session-id <id>` / `--session-id=<id>`。
/// 返回 (显式会话 ID, 剩余参数)；空值视为未指定。
fn extract_session_id(args: &[String]) -> (Option<String>, Vec<String>) {
    let mut sid: Option<String> = None;
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--session-id" {
            if let Some(v) = args.get(i + 1) {
                let t = v.trim();
                if !t.is_empty() {
                    sid = Some(t.to_string());
                }
                i += 2;
                continue;
            }
        } else if let Some(v) = a.strip_prefix("--session-id=") {
            let t = v.trim();
            if !t.is_empty() {
                sid = Some(t.to_string());
            }
            i += 1;
            continue;
        }
        out.push(a.clone());
        i += 1;
    }
    (sid, out)
}

fn arg_value(rest: &[String], key: &str) -> Option<String> {
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == key {
            return rest.get(i + 1).cloned();
        }
        if let Some(v) = rest[i].strip_prefix(&format!("{key}=")) {
            return Some(v.to_string());
        }
        i += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// Stop hook
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct HookInput {
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    transcript_path: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    stop_hook_active: bool,
    #[serde(default)]
    last_assistant_message: String,
}

/// 一行 assistant 记录里的 usage 计入预算的总 token 数：
/// input + output + cache_creation + cache_read（cache_read 通常是最大头，漏计会让预算形同虚设）。
pub(crate) fn usage_tokens(u: &serde_json::Value) -> u64 {
    [
        "input_tokens",
        "output_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ]
    .iter()
    .map(|k| u.get(*k).and_then(|x| x.as_u64()).unwrap_or(0))
    .sum()
}

/// tally_new_tokens 的完整结果：预算 token、最近一次请求上下文、去重掉的重复记录数、
/// 以及本次新增的模型往返数/工具调用数/上下文累计（token 成本 ≈ 往返次数 × 单轮上下文）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TallyDelta {
    /// 计入预算的新增 token（input + output + cache_creation + cache_read，按 message.id 去重后）
    pub tokens: u64,
    /// 新记录中最近一次请求的上下文 token 数（input + cache_creation + cache_read）；没有新记录为 0
    pub context_tokens: u64,
    /// 因与上一条 assistant 记录同 message.id 而被去重的记录条数
    pub deduped: u64,
    /// 本次新增的模型往返次数（去重后计入的 assistant message 数）
    pub model_calls: u64,
    /// 本次新增的工具调用次数（这些 message 的 content 里 tool_use 块条数）
    pub tool_calls: u64,
    /// 本次新增的上下文累计（每个往返记一次该次请求的 input + cache_creation + cache_read）
    pub context_sum: u64,
}

/// 一次模型请求的上下文 token 数：input + cache_creation + cache_read（不含 output）。
pub(crate) fn context_tokens_of(u: &serde_json::Value) -> u64 {
    [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ]
    .iter()
    .map(|k| u.get(*k).and_then(|x| x.as_u64()).unwrap_or(0))
    .sum()
}

/// assistant message 的 content 里 `type=="tool_use"` 块条数（content 为字符串/缺失 → 0）。
pub(crate) fn count_tool_use_blocks(content: Option<&serde_json::Value>) -> u64 {
    content
        .and_then(|c| c.as_array())
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b.get("type").and_then(|x| x.as_str()) == Some("tool_use"))
                .count() as u64
        })
        .unwrap_or(0)
}

/// 增量读取 transcript 统计 token。
///
/// 关键修正：Claude Code 会把同一条 assistant 消息按 content block（thinking / tool_use /
/// text）拆成多条 `type=assistant` 记录写入 transcript，它们的 `message.id` 与 `usage`
/// 完全相同。逐条累加会把 token 高估约 1.76x（实测 419 条记录只有 230 个 message.id）。
/// 这里用 `last_msg_id` 记录上一条已计入的 message.id：同一 id 只计一次（跨多次增量读取
/// 也生效）；没有 id 的旧格式记录仍逐条计数。
pub(crate) fn tally_new_tokens_ex(
    path: &Path,
    offset: &mut u64,
    last_msg_id: &mut String,
) -> TallyDelta {
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(_) => return TallyDelta::default(),
    };
    if data.len() < *offset as usize {
        // 文件被截断/轮转：从头读，去重状态一并作废
        *offset = 0;
        last_msg_id.clear();
    }
    let start = *offset as usize;
    let slice = &data[start..];
    let mut out = TallyDelta::default();
    let mut consumed = 0usize;
    for chunk in slice.split_inclusive(|b| *b == b'\n') {
        let complete = chunk.last() == Some(&b'\n');
        if !complete {
            // 最后一行还没写完：不消耗 offset，下一轮再读（避免把半行计入/跳过）
            break;
        }
        consumed += chunk.len();
        let line = String::from_utf8_lossy(chunk);
        if !line.contains("\"assistant\"") {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
            if v.get("type").and_then(|x| x.as_str()) == Some("assistant") {
                if let Some(u) = v.get("message").and_then(|m| m.get("usage")) {
                    let msg_id = v
                        .get("message")
                        .and_then(|m| m.get("id"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("");
                    if !msg_id.is_empty() && msg_id == last_msg_id.as_str() {
                        // 同一条 message 的后续内容块记录：usage 相同，不重复计
                        out.deduped += 1;
                        continue;
                    }
                    if !msg_id.is_empty() {
                        *last_msg_id = msg_id.to_string();
                    }
                    out.tokens += usage_tokens(u);
                    let ctx = context_tokens_of(u);
                    if ctx > 0 {
                        out.context_tokens = ctx;
                    }
                    out.model_calls += 1;
                    out.context_sum += ctx;
                    out.tool_calls +=
                        count_tool_use_blocks(v.get("message").and_then(|m| m.get("content")));
                }
            }
        }
    }
    *offset += consumed as u64;
    out
}

/// 把 state 的 token 账本从 transcript 同步到最新（复用去重 + 上下文跟踪）。
/// 用于 Stop hook 之外的入口（cmd_achieve / status / audit）：没有 hook 触发时，
/// 单轮达成或手动查看也能看到真实 tokens_used / context 峰值。
pub(crate) fn sync_transcript_tokens(st: &mut GoalState) -> bool {
    if st.transcript_path.is_empty() {
        return false;
    }
    let p = PathBuf::from(&st.transcript_path);
    if !p.exists() {
        return false;
    }
    let mut off = st.transcript_offset;
    let mut last_id = st.tally_last_msg_id.clone();
    let d = tally_new_tokens_ex(&p, &mut off, &mut last_id);
    let changed = d.tokens > 0
        || d.deduped > 0
        || d.context_tokens > 0
        || d.model_calls > 0
        || off != st.transcript_offset
        || last_id != st.tally_last_msg_id;
    st.budget.tokens_used += d.tokens;
    st.tally_last_msg_id = last_id;
    st.deduped_records += d.deduped;
    if d.context_tokens > 0 {
        st.context_tokens = d.context_tokens;
        st.context_peak_tokens = st.context_peak_tokens.max(d.context_tokens);
    }
    attribute_tally_to_active_task(st, &d);
    st.transcript_offset = off;
    changed
}

/// 把一次 tally 增量记到当前活跃任务头上（Stop hook 与 sync_transcript_tokens 共用同一入口，
/// 保证两条路径口径一致）：往返数 / 工具调用数 / 上下文累计。
pub(crate) fn attribute_tally_to_active_task(st: &mut GoalState, d: &TallyDelta) {
    if d.model_calls == 0 && d.tool_calls == 0 && d.context_sum == 0 {
        return;
    }
    if let Some(i) = active_task_index(st) {
        st.tasks[i].model_calls += d.model_calls;
        st.tasks[i].tool_calls += d.tool_calls;
        st.tasks[i].context_sum_tokens += d.context_sum;
    }
}

/// 兼容旧签名（无去重状态）：仅用于不关心去重的单测/调用。
#[cfg_attr(not(test), allow(dead_code))]
fn tally_new_tokens(path: &Path, offset: &mut u64) -> u64 {
    let mut id = String::new();
    tally_new_tokens_ex(path, offset, &mut id).tokens
}

fn strip_code_regions(text: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn extract_tag(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let i = text.find(&open)? + open.len();
    let j = text[i..].find(&close)? + i;
    Some(text[i..j].trim().to_string())
}

/// `<evidence>` 标签解析结果：crit 编号 + 最终 note（已把 file/line 拼进 note 开头，供后续存在性校验）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceTag {
    pub criterion: usize,
    pub note: String,
    pub file: String,
    pub line: Option<usize>,
}

/// 解析 `<evidence criterion="N" note="..." [file="..." line="N"]/>` 标签（属性顺序任意，单/双引号均可）。
/// 结构化锚点约定：写了 file/line 就把 `文件:行号 — 说明` 拼到 note 最前面（说明为空时只拼锚点），
/// 让「标签里给了锚点、说明里没写」的证据照样可定位、可校验。
fn parse_evidence_tags(text: &str) -> Vec<EvidenceTag> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("<evidence") {
        let after = &rest[i + "<evidence".len()..];
        let end = match after.find('>') {
            Some(e) => e,
            None => break,
        };
        let body = &after[..end];
        let mut crit = 0usize;
        let mut note = String::new();
        let mut file = String::new();
        let mut line = String::new();
        for key in ["criterion", "note", "file", "line"] {
            if let Some(v) = attr_value(body, key) {
                match key {
                    "criterion" => crit = v.trim_start_matches('#').parse().unwrap_or(0),
                    "note" => note = v,
                    "file" => file = v,
                    "line" => line = v,
                    _ => {}
                }
            }
        }
        let line_no = line.trim().parse::<usize>().ok();
        let anchor = if file.is_empty() {
            String::new()
        } else if let Some(n) = line_no {
            format!("{file}:{n}")
        } else {
            file.clone()
        };
        let final_note = if anchor.is_empty() {
            note
        } else if note.trim().is_empty() {
            anchor
        } else if note.contains(&anchor)
            || (file.len() > 0 && note.contains(&file) && line.is_empty())
        {
            // 已经自己写了锚点，不重复拼
            note
        } else {
            format!("{anchor} — {note}")
        };
        out.push(EvidenceTag {
            criterion: crit,
            note: final_note,
            file,
            line: line_no,
        });
        rest = &after[end + 1..];
    }
    out
}

fn attr_value(body: &str, key: &str) -> Option<String> {
    let pat = format!("{key}=");
    let i = body.find(&pat)? + pat.len();
    let bytes = body.as_bytes();
    let quote = *bytes.get(i)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let rest = &body[i + 1..];
    let end = rest.find(quote as char)?;
    Some(rest[..end].to_string())
}

/// validate 默认超时（秒）：避免卡死的测试/命令拖垮 Stop hook（hook 安装 timeout 同步调大到 120s）。
pub const DEFAULT_VALIDATE_TIMEOUT_SECS: u64 = 120;

fn validate_timeout_secs() -> u64 {
    std::env::var("GOAL_VALIDATE_TIMEOUT")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_VALIDATE_TIMEOUT_SECS)
}

/// 取输出的最后几行非空文本作为摘要（stdout 为空时用 stderr）。
fn output_tail(stdout: &[u8], stderr: &[u8], max_lines: usize, max_chars: usize) -> String {
    let mut s = String::from_utf8_lossy(stdout).to_string();
    if s.trim().is_empty() {
        s = String::from_utf8_lossy(stderr).to_string();
    }
    let lines: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let tail: Vec<&str> = lines.iter().rev().take(max_lines).rev().copied().collect();
    let joined = tail.join(" | ");
    joined.chars().take(max_chars).collect()
}

/// 带超时执行 validate：Ok(成功摘要) / Err(失败摘要，含错误输出尾或超时信息)。
pub(crate) fn run_validate_with_timeout(
    dir: &Path,
    cmd: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    use std::process::Stdio;
    let mut command = std::process::Command::new("sh");
    command
        .arg("-c")
        .arg(cmd)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // 独立进程组：超时 kill 时连 `sh -c "sleep 30"` 的子进程一起杀，否则子进程占着管道
    // 会让读取线程一直阻塞（超时形同虚设）。
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => return Err(format!("无法启动 validate：{e}")),
    };
    let child_pid = child.id() as i32;
    let kill_tree = |child: &mut std::process::Child| {
        #[cfg(unix)]
        unsafe {
            // 杀整个进程组（负 pid）；失败再退回直接 kill
            libc::kill(-child_pid, libc::SIGKILL);
        }
        let _ = child.kill();
    };
    // 并发读 stdout/stderr，避免管道缓冲写满导致子进程阻塞
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_h = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = std::io::Read::read_to_end(p, &mut buf);
        }
        buf
    });
    let err_h = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = std::io::Read::read_to_end(p, &mut buf);
        }
        buf
    });
    let start = std::time::Instant::now();
    let limit = std::time::Duration::from_secs(timeout_secs.max(1));
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if start.elapsed() >= limit {
                    timed_out = true;
                    kill_tree(&mut child);
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            Err(_) => {
                kill_tree(&mut child);
                break None;
            }
        }
    };
    let out = out_h.join().unwrap_or_default();
    let err = err_h.join().unwrap_or_default();
    let duration_ms = start.elapsed().as_millis() as u64;
    let res: Result<String, String> = if timed_out {
        let tail = output_tail(&out, &err, 3, 200);
        Err(if tail.is_empty() {
            format!("`{cmd}` 超时（{timeout_secs}s）已终止")
        } else {
            format!("`{cmd}` 超时（{timeout_secs}s）已终止；最后输出：{tail}")
        })
    } else {
        match status {
            Some(st) if st.success() => {
                let tail = output_tail(&out, &err, 1, 120);
                Ok(if tail.is_empty() {
                    format!("`{cmd}` exit 0")
                } else {
                    format!("`{cmd}` exit 0: {tail}")
                })
            }
            Some(st) => {
                let tail = output_tail(&out, &err, 4, 300);
                Err(if tail.is_empty() {
                    format!("`{cmd}` 失败（退出码 {:?}）", st.code())
                } else {
                    format!("`{cmd}` 失败（退出码 {:?}）：{tail}", st.code())
                })
            }
            None => Err(format!("`{cmd}` 异常终止")),
        }
    };
    let outcome = match (&res, timed_out) {
        (_, true) => "timeout",
        (Ok(_), _) => "passed",
        (Err(_), _) => "failed",
    };
    let summary = match &res {
        Ok(s) | Err(s) => s.chars().take(400).collect::<String>(),
    };
    // 上下文：goal_id / session_id / cursor 取当前上下文或 goal state，取不到留空不报错
    let sid = current_session_id();
    let ctx_dir = crate::goallog::ctx_dir();
    let st_for_ctx = if ctx_dir.is_empty() {
        None
    } else {
        load_state_for(Path::new(&ctx_dir), &sid).or_else(|| load_state_for(dir, &sid))
    };
    let (goal_id, session_id, cursor) = match st_for_ctx {
        Some(st) => (
            st.goal_id,
            if st.session_id.is_empty() {
                sid
            } else {
                st.session_id
            },
            st.cursor,
        ),
        None => (String::new(), sid, String::new()),
    };
    crate::goallog::log(
        "validate",
        &summary,
        serde_json::json!({
            "dir": dir.to_string_lossy(),
            "cmd": cmd,
            "outcome": outcome,
            "duration_ms": duration_ms,
            "summary": summary,
            "goal_id": goal_id,
            "session_id": session_id,
            "cursor": cursor,
        }),
    );
    res
}

/// 在项目目录执行 validate 命令；成功返回 Some(摘要)，失败返回 None（兼容旧调用）。
fn run_validate(dir: &Path, cmd: &str) -> Option<String> {
    run_validate_with_timeout(dir, cmd, validate_timeout_secs()).ok()
}

/// 执行 validate 并把结果落到任务上：成功走 apply_validate（只按轮数自动记 c1），
/// 失败清空连续计数并记录错误摘要（last_validate_error，续跑提示会展示）。
/// 返回 (outcome, 摘要)：outcome ∈ passed | recorded-c1 | failed；摘要是成功摘要或失败错误摘要。
fn apply_validate_run(task: &mut Task, dir: &Path, cmd: &str, now: i64) -> (&'static str, String) {
    match run_validate_with_timeout(dir, cmd, validate_timeout_secs()) {
        Ok(note) => {
            task.last_validate_error.clear();
            (apply_validate(task, Some(note.clone()), now), note)
        }
        Err(err) => {
            let e = err.chars().take(400).collect::<String>();
            task.last_validate_error = e.clone();
            (apply_validate(task, None, now), e)
        }
    }
}

fn cmd_hook() -> Result<i32, String> {
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let input: HookInput = serde_json::from_str(&raw).unwrap_or_default();
    cmd_hook_with_input(&input)
}

/// Stop hook 核心（可单测）：只处理 input.session_id 对应会话的 goal。
fn cmd_hook_with_input(input: &HookInput) -> Result<i32, String> {
    let env_dir = std::env::var("VIBE_ANCHOR_DIR").unwrap_or_default();
    cmd_hook_with_input_env(input, &env_dir)
}

fn cmd_hook_with_input_env(input: &HookInput, env_dir: &str) -> Result<i32, String> {
    let sid = hook_session_override(input);
    if sid.is_empty() {
        return Ok(0); // 无会话身份：无法确定归属，直接退出
    }
    let _guard = apply_session_override(Some(sid.clone()));
    // 目录定位：会话启动脚本 export 的 VIBE_ANCHOR_DIR（权威 @va_dir）> cwd 同项目边界内最近 state。
    let dir = resolve_hook_dir_with_env(&input, env_dir)?;
    // 会话隔离：绝不读写其他会话的 state；本会话无 goal 时只尝试认领 rotate 清空 session_id 的同 tmux 会话。
    let env_tmux = current_tmux_session();
    if load_state(&dir).is_none() {
        if claim_cleared_session_for_hook(&dir, &sid, &env_tmux).is_none() {
            return Ok(0); // 本会话没有 goal：放行
        }
    }
    let pre = match load_state(&dir) {
        Some(s) => s,
        None => return Ok(0), // 本会话没有 goal：放行
    };
    if pre.lifecycle != L_PURSUING || !pre.stop_hook_driver {
        return Ok(0);
    }
    // validate 是慢操作（最长 120s），放在锁外并行跑：不阻塞同项目其他 goal 命令；
    // 结果带进锁内，锁内重读最新 state 后再应用（不会用旧快照覆盖并发写入）。
    // 连续失败进入退避窗口时跳过重跑（不空耗预算/不每轮反复超时）。
    let pre_validate = active_task_index(&pre).and_then(|i| {
        let t = &pre.tasks[i];
        let v = t.validate.clone();
        if hook_should_run_validate(t, now_secs()).is_ok() {
            Some(run_validate_for(&v, &dir))
        } else {
            None
        }
    });
    with_project_lock(&dir, || cmd_hook_locked(&input, &dir, pre_validate))
}

fn run_validate_for(cmd: &str, dir: &Path) -> (&'static str, String) {
    match run_validate_with_timeout(dir, cmd, validate_timeout_secs()) {
        Ok(note) => ("ok", note),
        Err(err) => ("err", err.chars().take(400).collect::<String>()),
    }
}

fn cmd_hook_locked(
    input: &HookInput,
    dir: &Path,
    pre_validate: Option<(&'static str, String)>,
) -> Result<i32, String> {
    let dir = dir.to_path_buf();
    let mut st = match load_state(&dir) {
        Some(s) => s,
        None => return Ok(0), // 本项目没有 goal：放行
    };
    if st.lifecycle != L_PURSUING || !st.stop_hook_driver {
        return Ok(0);
    }
    // 多会话同目录：只有绑定的那个 tmux 会话能驱动 goal。否则 rotate 后旧的大上下文会话
    // 会把 session_id 抢回去，用几十 MB 历史继续跑（实测 snapsnap 被旧会话抢走 3.4B tokens）。
    let env_tmux = current_tmux_session();
    if !hook_session_matches(&st.bound_tmux_session, &env_tmux) {
        return Ok(0);
    }
    if st.bound_tmux_session.is_empty() && !env_tmux.is_empty() {
        st.bound_tmux_session = env_tmux.clone();
    }
    // 会话绑定：本目录已经是当前会话（会话目录隔离，其他会话走不到这里）；
    // 只在 session_id 为空（rotate 清空）时补绑当前会话。不同会话/不同 tmux 会话已被隔离拒绝。
    if st.session_id.is_empty() {
        st.session_id = input.session_id.clone();
        if st.session_id.is_empty() {
            let s = std::env::var("CLAUDE_CODE_SESSION_ID").unwrap_or_default();
            if !s.trim().is_empty() {
                st.session_id = s.trim().to_string();
            }
        }
    }
    // 当前会话的 transcript 路径变了（重绑/新会话）：从当前文件末尾开始统计 token。
    // 例外：start 时没找到 transcript（路径为空、offset=0）→ 说明这个会话是 goal 开始后才
    // 真正创建的，首次绑定就从头统计（offset 0），把 start 之后第一轮的 token 也算进预算。
    if !input.transcript_path.is_empty() && st.transcript_path != input.transcript_path {
        let first_bind = st.transcript_path.is_empty();
        st.transcript_path = input.transcript_path.clone();
        st.tally_last_msg_id.clear();
        if !first_bind {
            st.transcript_offset = std::fs::metadata(&input.transcript_path)
                .map(|m| m.len())
                .unwrap_or(0);
        } else {
            st.transcript_offset = 0;
        }
    }
    let now = now_secs();

    // 1) token 统计（按 message.id 去重；同时记录最近一次请求的上下文 token 数与峰值，
    //    并把往返数/工具调用数记到当前任务头上——与 sync_transcript_tokens 同一入口）
    if !st.transcript_path.is_empty() {
        let p = PathBuf::from(&st.transcript_path);
        let mut off = st.transcript_offset;
        let mut last_id = st.tally_last_msg_id.clone();
        let d = tally_new_tokens_ex(&p, &mut off, &mut last_id);
        st.budget.tokens_used += d.tokens;
        st.tally_last_msg_id = last_id;
        st.deduped_records += d.deduped;
        if d.context_tokens > 0 {
            st.context_tokens = d.context_tokens;
            st.context_peak_tokens = st.context_peak_tokens.max(d.context_tokens);
        }
        attribute_tally_to_active_task(&mut st, &d);
        st.transcript_offset = off;
    }

    // 2) 解析本轮 assistant 输出里的标签（兼容显式的 CLI 调用）
    let msg = strip_code_regions(&input.last_assistant_message);
    let mut notes: Vec<String> = Vec::new();
    if let Some(idx) = active_task_index(&st) {
        let tid = st.tasks[idx].id.clone();
        // <evidence criterion="N" note="..." [file="..." line="N"]/> 标签 → 自动记录证据
        for tag in parse_evidence_tags(&msg) {
            let crit = tag.criterion;
            // 结构化锚点：先校验 file/line 真实存在，再走和 CLI 同一条质量校验
            if !tag.file.is_empty() {
                if let Err(e) = check_anchor_ref(&tag.file, tag.line, &dir) {
                    notes.push(format!("<evidence> 标签被拒绝：{e}"));
                    continue;
                }
            }
            if let Err(e) = validate_evidence_entry(
                &st.tasks[idx],
                crit.min(st.tasks[idx].criteria.len().max(crit)),
                &tag.note,
                &dir,
            ) {
                notes.push(format!("<evidence> 标签被拒绝：{e}"));
                continue;
            }
            let c = crit.min(st.tasks[idx].criteria.len().max(crit));
            st.tasks[idx].evidence.push(Evidence {
                ts: now,
                criterion: c,
                note: tag.note.clone(),
                auto: true,
            });
            push_history(
                &mut st,
                "evidence(tag)",
                &format!("{tid} c{c}: {}", tag.note),
            );
        }
        // 自动执行 validate 的结果（已在锁外跑完）：通过只自动记 criterion 1（且要连续通过若干轮）；
        // criterion >= 2 必须由 agent 逐条给真证据，避免「测试绿了就全量验收通过」。
        // 若因失败退避跳过，提示剩余时间（不刷失败计数）。
        if pre_validate.is_none()
            && !st.tasks[idx].validate.is_empty()
            && !st.tasks[idx].criteria.is_empty()
            && validate_in_backoff(&st.tasks[idx], now)
        {
            notes.push(format!(
                "validate 失败 {} 次，退避中，{}s 后再重试（上次失败：{}）",
                st.tasks[idx].validate_fail_count,
                validate_backoff_remaining(&st.tasks[idx], now),
                if st.tasks[idx].last_validate_error.is_empty() {
                    "无摘要"
                } else {
                    &st.tasks[idx].last_validate_error
                }
            ));
        }
        if let Some((kind, summary)) = pre_validate.clone() {
            let outcome = apply_validate(
                &mut st.tasks[idx],
                if kind == "ok" {
                    Some(summary.clone())
                } else {
                    None
                },
                now,
            );
            let passes = st.tasks[idx].validate_passes;
            match outcome {
                "recorded-c1" => push_history(
                    &mut st,
                    "validate-passed",
                    &format!("{tid}（连续 {passes} 轮）自动记 c1：{summary}"),
                ),
                "failed" => push_history(&mut st, "validate-failed", &format!("{tid}: {summary}")),
                _ => {}
            }
        }
        // 自动验收：所有验收标准都有证据 + validate 连续通过足够轮数 → 自动 achieve 并推进
        let validate_ok = st.tasks[idx].validate.is_empty()
            || st.tasks[idx].criteria.is_empty()
            || st.tasks[idx].validate_passes >= st.tasks[idx].min_validate_rounds_eff();
        let can_auto = phases_done(&st.tasks[idx])
            && task_evidence_errors(&st.tasks[idx], &dir).is_empty()
            && (st.tasks[idx].criteria.is_empty() || {
                let covered: BTreeSet<usize> = st.tasks[idx]
                    .evidence
                    .iter()
                    .filter(|e| e.criterion >= 1)
                    .map(|e| e.criterion)
                    .collect();
                let all: BTreeSet<usize> = (1..=st.tasks[idx].criteria.len()).collect();
                all.is_subset(&covered) && !st.tasks[idx].evidence.is_empty() && validate_ok
            });
        if can_auto && !st.tasks[idx].criteria.is_empty() {
            if task_achieved(&mut st, idx) {
                st.tasks[idx].auto_achieved = true;
                push_history(&mut st, "task-achieved(auto)", &tid);
                let next = advance_cursor(&mut st);
                if !next {
                    st.lifecycle = L_ACHIEVED.into();
                    st.ended_at = Some(now);
                    st.ended_reason = Some("all tasks achieved".into());
                    push_history(&mut st, "achieved", "");
                    let _ = write_report(&dir, &st, now);
                    let _ = write_atomic(&goal_dir(&dir).join("retro.md"), &render_retro(&st, now));
                }
            }
        }
        // <task-status>achieved|blocked</task-status>
        if let Some(status) =
            extract_tag(&msg, "task-status").or_else(|| extract_tag(&msg, "status"))
        {
            let low = status.to_lowercase();
            if low.contains("achiev") || low.contains("done") {
                if !phases_done(&st.tasks[idx]) {
                    let t = &st.tasks[idx];
                    let cur = current_phase_index(t)
                        .map(|i| t.phases[i].name.clone())
                        .unwrap_or_default();
                    notes.push(format!(
                        "任务 {tid} 声称已完成，但阶段还没走完（{}）；当前阶段：{cur} — 先 `goal phase next` 走完阶段再 achieve。",
                        render_phases_line(t)
                    ));
                } else if task_evidence_errors(&st.tasks[idx], &dir).is_empty()
                    && task_achieved(&mut st, idx)
                {
                    st.tasks[idx].auto_achieved = true;
                    push_history(&mut st, "task-achieved(tag)", &tid);
                    let next = advance_cursor(&mut st);
                    if !next {
                        st.lifecycle = L_ACHIEVED.into();
                        st.ended_at = Some(now);
                        st.ended_reason = Some("all tasks achieved".into());
                        push_history(&mut st, "achieved", "");
                        let _ = write_report(&dir, &st, now);
                        let _ =
                            write_atomic(&goal_dir(&dir).join("retro.md"), &render_retro(&st, now));
                    }
                } else {
                    notes.push(format!("任务 {tid} 声称已完成，但验收标准还没有逐条证据，未通过；请用 `vibe-goal evidence --criterion N` 补证据。"));
                }
            } else if low.contains("block") {
                let reason = extract_tag(&msg, "blocker").unwrap_or_else(|| "blocked(tag)".into());
                st.tasks[idx].status = "blocked".into();
                st.tasks[idx].block_reason = reason.clone();
                push_history(&mut st, "task-blocked(tag)", &format!("{tid}: {reason}"));
                let next = advance_cursor(&mut st);
                if !next {
                    st.lifecycle = L_UNMET.into();
                    st.ended_at = Some(now);
                    st.ended_reason = Some(format!("blocked on {tid}: {reason}"));
                }
            }
        }
    }

    // 3) 如果生命周期已经结束：保存并输出 systemMessage，放行
    if st.lifecycle == L_ACHIEVED {
        save_state(&dir, &st)?;
        crate::goallog::log(
            "hook",
            "achieved：全部任务已验收完成",
            serde_json::json!({
                "decision": "achieved",
                "dir": dir.to_string_lossy(),
                "goal_id": st.goal_id,
                "session_id": st.session_id,
                "cursor": st.cursor,
            }),
        );
        // 达成后的最后一条消息带上最终汇报模板，让模型按固定四段写给用户，而不是零碎要点堆砌。
        let summary = render_delivery_summary(&st, now);
        println!(
            "{}",
            serde_json::json!({"systemMessage": format!("🎉 vibe-goal 达成（{}）：全部任务已验收完成。\n\n{}", st.goal_id, summary)})
        );
        return Ok(0);
    }
    if st.lifecycle == L_UNMET {
        save_state(&dir, &st)?;
        crate::goallog::log(
            "hook",
            "unmet：goal 未达成",
            serde_json::json!({
                "decision": "unmet",
                "dir": dir.to_string_lossy(),
                "goal_id": st.goal_id,
                "session_id": st.session_id,
                "cursor": st.cursor,
            }),
        );
        let r = st.ended_reason.clone().unwrap_or_default();
        println!(
            "{}",
            serde_json::json!({"systemMessage": format!("⛔ vibe-goal 未达成（{}）：{r}", st.goal_id)})
        );
        return Ok(0);
    }
    if st.lifecycle != L_PURSUING {
        save_state(&dir, &st)?;
        return Ok(0);
    }

    // 4) 预算检查
    if let Some((axis, detail)) = budget_exhausted_detail(&st, now) {
        st.lifecycle = L_BUDGET.into();
        st.ended_at = Some(now);
        st.ended_reason = Some(detail);
        push_history(&mut st, "budget-limited", axis);
        save_state(&dir, &st)?;
        crate::goallog::log(
            "hook",
            &format!("budget-limited：{axis}"),
            serde_json::json!({
                "decision": "budget-limited",
                "axis": axis,
                "dir": dir.to_string_lossy(),
                "goal_id": st.goal_id,
                "session_id": st.session_id,
                "cursor": st.cursor,
            }),
        );
        println!(
            "{}",
            serde_json::json!({"systemMessage": format!("⛔ vibe-goal 预算耗尽（{axis}），已停止自动续跑：{}。可用 `vibe-goal extend` 或 `goal status` 查看。", st.ended_reason.clone().unwrap_or_default())})
        );
        return Ok(0);
    }

    // 4.5) 死循环保护：连续 block 太多且长时间没有实质进展 → 放行，交给人处理。
    // （典型场景：会话卡在同一个报错上反复重试，再 block 下去只是烧 token）
    st.consecutive_blocks = st.consecutive_blocks.saturating_add(1);
    st.turns_since_progress = st.turns_since_progress.saturating_add(1);
    let stalled = st.consecutive_blocks >= MAX_CONSECUTIVE_BLOCKS
        && st.last_progress_at > 0
        && now - st.last_progress_at >= NO_PROGRESS_SECS;
    if stalled {
        st.lifecycle = L_PAUSED.into();
        st.budget.paused_at = now;
        let note = format!(
            "连续 {} 轮无进展（最后进展 {}s 前），交给人处理",
            st.consecutive_blocks,
            now - st.last_progress_at
        );
        push_history(&mut st, "auto-paused", &note);
        save_state(&dir, &st)?;
        crate::goallog::log(
            "hook",
            &format!("auto-paused：{note}"),
            serde_json::json!({
                "decision": "auto-paused",
                "dir": dir.to_string_lossy(),
                "goal_id": st.goal_id,
                "session_id": st.session_id,
                "cursor": st.cursor,
                "consecutive_blocks": st.consecutive_blocks,
            }),
        );
        println!(
            "{}",
            serde_json::json!({"systemMessage": format!(
                "⏸ vibe-goal 连续 {} 轮没有实质进展，已自动暂停（goal {}）。检查后 `vibe-goal resume` 继续。",
                st.consecutive_blocks, st.goal_id
            )})
        );
        return Ok(0);
    }

    // 5) 还有预算：消耗一轮并 block，把当前任务与续跑指示喂回
    st.budget.turns_used += 1;
    save_state(&dir, &st)?;
    crate::goallog::log(
        "hook",
        &format!(
            "turn {}/{}：block 续跑",
            st.budget.turns_used, st.budget.turns_max
        ),
        serde_json::json!({
            "decision": "turn",
            "dir": dir.to_string_lossy(),
            "goal_id": st.goal_id,
            "session_id": st.session_id,
            "cursor": st.cursor,
            "turns_used": st.budget.turns_used,
            "turns_max": st.budget.turns_max,
        }),
    );
    let mut reason = continuation_prompt_for(&st, now);
    for n in &notes {
        reason.push_str("\n注意：");
        reason.push_str(n);
        reason.push('\n');
    }
    let _ = input.stop_hook_active;
    println!(
        "{}",
        serde_json::json!({
            "decision": "block",
            "reason": reason,
            "systemMessage": format!("🔄 vibe-goal turn {}/{}{}", st.budget.turns_used, st.budget.turns_max, if st.budget.turns_max == 0 { "" } else { "" })
        })
    );
    Ok(0)
}

/// SessionStart hook：目录里有 pursuing goal 时，把目标+当前任务注入上下文。
/// Claude Code 的 SessionStart 输出约定：`{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"..."}}`。
fn cmd_session_start() -> Result<i32, String> {
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let input: HookInput = serde_json::from_str(&raw).unwrap_or_default();
    if let Some(ctx) = session_start_context(&input)? {
        println!(
            "{}",
            serde_json::json!({
                "hookSpecificOutput": {
                    "hookEventName": "SessionStart",
                    "additionalContext": ctx
                }
            })
        );
    }
    Ok(0)
}

/// SessionStart 核心（可单测）：返回要注入的上下文；本会话没有 pursuing goal 则 None。
fn session_start_context(input: &HookInput) -> Result<Option<String>, String> {
    let env_dir = std::env::var("VIBE_ANCHOR_DIR").unwrap_or_default();
    session_start_context_env(input, &env_dir)
}

fn session_start_context_env(input: &HookInput, env_dir: &str) -> Result<Option<String>, String> {
    let sid = hook_session_override(input);
    if sid.is_empty() {
        return Ok(None);
    }
    let _guard = apply_session_override(Some(sid.clone()));
    // 与 Stop hook 用同一套目录解析：会话 env VIBE_ANCHOR_DIR > cwd 同项目边界内最近 state，
    // 不再裸用 cwd 命中子目录/父项目 state。
    let dir = resolve_hook_dir_with_env(input, env_dir)?;
    // 会话隔离：只读本会话的 state；无则尝试认领 rotate 清空 session_id 的同 tmux 会话。
    let env_tmux = current_tmux_session();
    if load_state(&dir).is_none() {
        if claim_cleared_session_for_hook(&dir, &sid, &env_tmux).is_none() {
            return Ok(None);
        }
    }
    let st = match load_state(&dir) {
        Some(s) => s,
        None => return Ok(None),
    };
    if st.lifecycle != L_PURSUING || !st.stop_hook_driver {
        return Ok(None);
    }
    if !hook_session_matches(&st.bound_tmux_session, &env_tmux) {
        return Ok(None);
    }
    let mut ctx = String::new();
    ctx.push_str("【vibe-goal 进行中，新会话立刻开工】\n");
    if st.handoff_pending {
        ctx.push_str(&format!(
            "（本会话有 `{}` 交接记录：若你是 rotate/重建后的新会话，先 Read 它再动手。）\n",
            session_rel_path_for(&st, &sid, "handoff.md")
        ));
    }
    // SessionStart 首轮给完整指南（自审清单/省 token 规则/完整工作流），后续 Stop hook 轮次走紧凑版
    ctx.push_str(&continuation_prompt(&st, now_secs()));
    Ok(Some(ctx))
}

const SLASH_COMMAND: &str = r#"---
description: "vibe-goal goal：目标拆解 + 预算(turns/tokens/分钟) + 证据验收 + Stop hook 自动续跑（默认轻量提示 + auto-compact 窗口 + 省 token 规则）"
argument-hint: "<目标描述>（直接全自动）| plan <目标> | start [--turns N] [--tokens N] [--minutes N] | status | current | evidence <说明> [--criterion N] | finish [--note 说明] | phase [list|next [--all]|note|skip|reset] | review [--note 结论] | retro | verify [--task Tx] | audit | insights | logs [--tail N] [--all] [--event E] [--outcome O] [--grep K] [--since T] [--until T] [--events] [--summary] [--watchdog] [--stats] [--prune [--all]] [--json] | achieve | block <原因> | pause | resume | extend ... | abandon [原因] | clear | help"
allowed-tools: ["Bash(vibe-goal:*)", "Read", "Glob", "Grep", "Bash(git:*)", "Bash(ls:*)", "Bash(cat:*)", "Bash(cargo:*)", "Bash(npm:*)", "Bash(python3:*)"]
---

用户执行了 `/vibe-goal $ARGUMENTS`。按第一个词处理：

- **第一个词不是已知子命令（即用户直接给了目标描述）**：走全自动流程，不要停下来问用户：
  1. 运行 `vibe-goal plan "<整段目标>"`（若已有进行中的 goal 会提示；需要覆盖时加 `--force`）；
  2. 调研仓库：读 README、目录结构、构建/测试命令、相关源码，弄清现状；
  3. 把目标拆成 3~8 个可独立验收的任务，对每个任务执行：
     `vibe-goal task-add --title "标题" --desc "说明" --criteria "验收标准1;;验收标准2" --validate "验证命令" [--methodology tdd|debug|refactor|review|standard|light] [--kind feat|fix|docs|...] [--risk low|medium|high]`
     （验收标准要具体可验证；validate 用项目真实的构建/测试命令，如 `cargo test`；
       按任务性质选方法论与 kind/risk：新功能 feat 用 standard 或 tdd，修 bug 用 fix+debug（自动 strict 门控），
       文档/小改 docs/chore+low（自动 light），重构用 refactor，纯审查用 review；自创阶段用 `--methodology custom --phases "a;;b"`）；
  4. 运行 `vibe-goal start`（自动 approve 并开始）；
  5. **立刻开始干第一个任务**（调研→方案→实现→编译→测试→自审→交付），不要只复述计划、不要等用户确认。Stop hook 会在每轮结束时自动把你带回循环。
  6. **文档落盘**：过程性产物（report/retro/review/handoff/audit）留在 `.vibe-anchor/goal/sessions/<sid>/`，不进仓库；要进仓库的长期文档放 `docs/<类别>/YYYY-MM-DD-<slug>.md`（plans/audits/design/ops/guides/notes/archive），`docs/` 根只放 `docs/README.md` 索引，禁止平铺；每个新文档补一行索引，被取代的旧文档移到 `docs/archive/`。
- **plan <目标>**：运行 `vibe-goal plan "<目标>"`，调研仓库后拆成 3~8 个任务并 `task-add`，最后 `goal status` 展示计划；全自动流程可直接 `goal start`。
- **approve**：运行 `vibe-goal approve`（可选；`start` 会自动 approve draft）。
- **start ...**：运行 `vibe-goal start --turns ... --tokens ... --minutes ...`（参数原样透传；plan 时已从目标文本自动识别预算的，start 无参数就沿用，显式参数逐轴覆盖）。**start 之后立刻开始干当前任务，不要只复述计划、不要问用户。** 验收门槛：validate 通过只自动记 #1（且需连续通过 2 轮），#2 及以后必须逐条 `goal evidence --criterion N`；`goal achieve` 会同步跑 validate，失败会被拒。
- **status** / **current** / **pause** / **resume** / **abandon** / **clear**：直接运行 `vibe-goal <子命令> ...` 并复述结果。
- **evidence <说明> [--criterion N]**：运行 `vibe-goal evidence ...`（可一次多组 `--criterion N "说明"` 批量；证据要具体：文件/行号/命令/真实输出，禁止 done/ok/完成 这类敷衍词；也可在回复里写 `<evidence criterion="N" note="..."/>` 标签让 Stop hook 自动记录）。
- **phase [list|next [--all] [说明]|note <说明>|skip <原因>|reset]**：运行 `vibe-goal phase ...`。当前阶段与要求会在续跑提示最前给出；完成阶段要求后 `goal phase next "说明"` 推进；`next --all` 一次通过所有剩余阶段（review 缺产物会自动生成 review-<task>.md、verify 仍要求 validate 已通过、strict 不放松）；**阶段没走完做到会拒 achieve**。
- **finish [--note 说明]**：运行 `vibe-goal finish` 一站式收尾——自动跑满 validate 连续轮数（失败即停）→ 自动过剩余阶段（含自动 review 产物）→ 证据门禁 → achieve 推进下一任务；把多次 phase next/achieve/evidence 往返压成 1 次（省 token）。
- **review [--note <结论>]**：运行 `vibe-goal review [--note "approve/needs-change：说明"]` 生成 `review-<task>.md`（git diff 摘要 + 审查清单 + 验收标准证据）。
- **retro [--print]**：运行 `vibe-goal retro` 生成 `retro.md`（做了什么/卡在哪/下次如何避免/方法论是否有效）；goal 达成时自动生成。
- **verify [--task Tx]**：运行 `vibe-goal verify` 做验收自检（阶段/证据/validate/审查产物/strict），逐项 PASS/FAIL 不改状态；有 FAIL 先修再 achieve。
- **audit [--json]**：运行 `vibe-goal audit` 看运行审计（预算利用率/证据/validate 失败/rotate/auto vs 人工），写 `.vibe-anchor/goal/sessions/<session_id>/audit.json`。
- **insights [--json] [--top N]**：运行 `vibe-goal insights` 看机器级分析（全部 goal 的 token 排行/nudge·rotate 热点/证据膨胀/停滞/建议）。
- **logs [--tail N] [--all] [--event E] [--outcome O] [--goal ID] [--session ID] [--cmd CMD] [--grep K] [--since T] [--until T] [--json] [--events] [--summary [--json]] [--watchdog] [--stats [--json] [--all]] [--prune [--all] [--json]] [--dir D]**：运行 `vibe-goal logs ...` 查看操作/运行日志（goal.log 合并轮转分片，默认最近 50 条；支持 `--outcome` 结果过滤、`--grep` 关键词、`--since`/`--until` 时间窗口、`--summary` 聚合统计）、共享 events.log（`--events`）、watchdog 日志（`--watchdog`）、日志占用与上限（`--stats`）、清理历史归档（`--prune`）；轮转与上限配置见 `~/.config/vibe-anchor/config.toml` 的 `[logging]`。
- **achieve**：运行 `vibe-goal achieve`（每条标准都要有证据，validate 必须**连续通过** min_validate_rounds 轮（默认 2 轮，不是跑一次就行），有阶段的任务还需阶段全部通过且 review 产物不过期）。等价更省事：全部证据齐后直接 **`vibe-goal finish`**。
- **block <原因>**：运行 `vibe-goal block "<原因>"`。
- **extend ...**：运行 `vibe-goal extend ...`。
- **help** 或空：运行 `vibe-goal help`。
- **何时停（预算平衡方法论）**：用户常在提示词里自带预算（「迭代 100 轮」「5m tokens」「4 小时」），plan 会自动识别成 turns/tokens/minutes；用户要的是效果，不是把预算烧完。三个信号按优先级判断：
  1. **任务完成度**：当前任务验收标准证据齐、阶段走完 → 立刻 `finish`，不要为了「把 100 轮用完」继续加活或扩大范围（早停不是偷懒，是交付）；
  2. **预算利用率**：某轴已用 ≥80% 而任务没收尾 → 优先收尾（落证据→finish），确实还差很多才 `extend` 并写明理由；续跑提示会以【预算平衡】直接给出该做什么；
  3. **停滞轮数**：有预算上限且连续 5 轮无进展 → 换方案或 `block "原因"`，不要用剩余预算重复同样的尝试；无预算上限的停滞走原有【停滞警告】。

- **给用户的最终汇报**：goal 达成或本轮收尾后给用户的最终回复，先给一句话结论（结果怎样、能不能交付），再按「关键结果 → 验证方式 → 遗留风险/下一步」的顺序展开，全部用连贯的完整中文句子写；禁止零碎要点堆砌、长路径清单和内部术语堆砌（`finish`/`achieve` 达成时会打印 `render_delivery_summary` 模板，照着它写）。
- **交付链接**：给用户的每个链接/文件位置都必须是能直接点开的绝对 URL 或绝对路径，禁止只写相对路径（含仓库内相对路径）——仓库文件给 `https://github.com/<org>/<repo>/blob/main/<path>`（私有仓库同样给这个链接，交付前用 `gh api repos/<org>/<repo>/contents/<path>` 核对），本机服务给 `http://<IP>:<端口>`，本机文件给 `/home/...` 全路径。

重要：在 goal 处于 pursuing 时（含用户刚发 start 的那一轮），像完整团队一样把任务做完整：
- 按任务方法论/阶段推进（见续跑提示顶部的【当前阶段 N/M】）；调研 → 方案 → 实现 → 编译 → 测试 → 自审 → 验证 → 回顾，不要只做最小一步就停；
- 每完成一条验收标准就用 `<evidence criterion="N" note="..."/>` 标签或 `vibe-goal evidence --criterion N "..."` 记证据（多条可用一条命令批量 `--criterion 1 "…" --criterion 2 "…"`）；
- 全部标准有证据后一条 `vibe-goal finish` 收尾（自动补阶段/自动 review/跑满 validate 轮数/achieve）；也可分开 `goal phase next --all` → `goal achieve`；
- 无法推进则 `vibe-goal block "..."`；
- **省 token（token ≈ 往返次数 × 每轮上下文，cache_read 占约 96%）**：一轮内把互不依赖的查证/编辑批量发出（同一条消息里多个工具调用），别一件事一次往返；禁止整文件 dump/整篇 cat，先 grep -n 再 Read 局部或 head/tail；同一文件别反复整篇读写，改完一次跑全量测试；上下文快满先落证据，再 `vibe-goal rotate` 换新会话继续同一个 goal。
另外 `vibe-goal watchdog` 是兜底驱动：Stop hook 断了（上下文满/退出/卡死）也能靠它把会话拉回来继续跑。
"#;

fn hook_command(bin: &str) -> String {
    format!("{} hook", crate::util::sh_quote(bin))
}

/// 在 settings.json 里幂等添加某个 hook 事件下的一条命令（用于 Stop / SessionStart 等）。
fn add_event_hook(
    settings_path: &Path,
    event: &str,
    matcher: &str,
    command: &str,
    timeout: u64,
) -> Result<bool, String> {
    let mut val: serde_json::Value = if settings_path.exists() {
        serde_json::from_str(&std::fs::read_to_string(settings_path).unwrap_or_default())
            .map_err(|e| format!("解析 {} 失败：{e}", settings_path.display()))?
    } else {
        serde_json::json!({})
    };
    let hooks = val
        .as_object_mut()
        .ok_or("settings.json 不是 JSON 对象")?
        .entry("hooks")
        .or_insert_with(|| serde_json::json!({}));
    let arr = hooks
        .as_object_mut()
        .ok_or("settings.hooks 不是对象")?
        .entry(event)
        .or_insert_with(|| serde_json::json!([]));
    let groups = arr.as_array_mut().ok_or("settings.hooks 事件不是数组")?;
    // 已存在同一条命令：若 timeout 低于期望值（例如旧版 15s，现在 validate 可跑 120s），更新它；
    // 否则保持不动（幂等）。
    let mut upgraded = false;
    for g in groups.iter_mut() {
        if let Some(hs) = g.get_mut("hooks").and_then(|h| h.as_array_mut()) {
            for h in hs.iter_mut() {
                let same = h
                    .get("command")
                    .and_then(|c| c.as_str())
                    .map(|c| c.trim() == command.trim())
                    .unwrap_or(false);
                if same {
                    let cur = h.get("timeout").and_then(|t| t.as_u64()).unwrap_or(0);
                    if cur < timeout {
                        h["timeout"] = serde_json::json!(timeout);
                        upgraded = true;
                    }
                }
            }
        }
    }
    if upgraded {
        if let Some(parent) = settings_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let text =
            serde_json::to_string_pretty(&val).map_err(|e| format!("序列化 settings 失败：{e}"))?;
        let tmp = settings_path.with_extension("json.va-tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("写 settings 临时文件失败：{e}"))?;
        std::fs::rename(&tmp, settings_path).map_err(|e| format!("更新 settings 失败：{e}"))?;
        return Ok(true);
    }
    let exists = groups.iter().any(|g| {
        g.get("hooks")
            .and_then(|h| h.as_array())
            .map(|hs| {
                hs.iter().any(|h| {
                    h.get("command")
                        .and_then(|c| c.as_str())
                        .map(|c| c.trim() == command.trim())
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    });
    if exists {
        return Ok(false);
    }
    groups.push(serde_json::json!({
        "matcher": matcher,
        "hooks": [{"type": "command", "command": command, "timeout": timeout}]
    }));
    if let Some(parent) = settings_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let text =
        serde_json::to_string_pretty(&val).map_err(|e| format!("序列化 settings 失败：{e}"))?;
    let tmp = settings_path.with_extension("json.va-tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("写 settings 临时文件失败：{e}"))?;
    std::fs::rename(&tmp, settings_path).map_err(|e| format!("更新 settings 失败：{e}"))?;
    Ok(true)
}

/// 在 settings.json 的 Stop hooks 里幂等添加我们的 hook。
/// timeout 设为 130s：hook 内会同步跑 validate（默认上限 120s），15s 的老值会把慢测试误杀。
fn add_stop_hook(settings_path: &Path, bin: &str) -> Result<bool, String> {
    add_event_hook(
        settings_path,
        "Stop",
        "",
        &hook_command(bin),
        DEFAULT_VALIDATE_TIMEOUT_SECS + 10,
    )
}

/// SessionStart hook：任何新会话/恢复会话启动时，若目录里有 pursuing goal，
/// 立刻把目标与当前任务注入上下文，保证「新会话第一轮就知道要干什么」。
fn add_session_start_hook(settings_path: &Path, bin: &str) -> Result<bool, String> {
    let cmd = format!("{} session-start", crate::util::sh_quote(bin));
    add_event_hook(settings_path, "SessionStart", "", &cmd, 10)
}

/// 判断一条 hook 命令是否属于 vibe-goal（兼容旧 vibe-anchor 的 `goal hook` /
/// `goal session-start`，以及新版独立的 `hook` / `session-start`）。
fn is_goal_hook_cmd(c: &str) -> bool {
    let t = c.trim();
    if !(t.contains("vibe-goal") || t.contains("vibe-anchor")) {
        return false;
    }
    t.contains(" goal hook")
        || t.contains(" goal session-start")
        || t.ends_with(" hook")
        || t.contains("' hook")
        || t.contains("' hook ")
        || t.ends_with(" session-start")
        || t.contains("' session-start")
        || t.contains("' session-start ")
}

fn remove_stop_hook(settings_path: &Path) -> Result<bool, String> {
    if !settings_path.exists() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(settings_path).unwrap_or_default();
    let mut val: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return Ok(false),
    };
    let mut removed = false;
    for event in ["Stop", "SessionStart"] {
        if let Some(arr) = val
            .get_mut("hooks")
            .and_then(|h| h.get_mut(event))
            .and_then(|s| s.as_array_mut())
        {
            for g in arr.iter_mut() {
                if let Some(hs) = g.get_mut("hooks").and_then(|h| h.as_array_mut()) {
                    let before = hs.len();
                    hs.retain(|h| {
                        !h.get("command")
                            .and_then(|c| c.as_str())
                            .map(is_goal_hook_cmd)
                            .unwrap_or(false)
                    });
                    if hs.len() != before {
                        removed = true;
                    }
                }
            }
            arr.retain(|g| {
                g.get("hooks")
                    .and_then(|h| h.as_array())
                    .map(|hs| !hs.is_empty())
                    .unwrap_or(true)
            });
        }
    }
    if removed {
        let text =
            serde_json::to_string_pretty(&val).map_err(|e| format!("序列化 settings 失败：{e}"))?;
        let tmp = settings_path.with_extension("json.va-tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("写 settings 临时文件失败：{e}"))?;
        std::fs::rename(&tmp, settings_path).map_err(|e| format!("更新 settings 失败：{e}"))?;
    }
    Ok(removed)
}

fn claude_dir() -> PathBuf {
    if let Ok(d) = std::env::var("CLAUDE_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    PathBuf::from(home_dir()).join(".claude")
}

fn cmd_install_slash() -> Result<i32, String> {
    let cdir = claude_dir();
    let cmd_dir = cdir.join("commands");
    std::fs::create_dir_all(&cmd_dir)
        .map_err(|e| format!("创建 {} 失败：{e}", cmd_dir.display()))?;
    let cmd_path = cmd_dir.join("vibe-goal.md");
    std::fs::write(&cmd_path, SLASH_COMMAND).map_err(|e| format!("写斜线命令失败：{e}"))?;
    println!(
        "已安装斜线命令：{}（新开/重载 Claude Code 会话后可用 /vibe-goal）",
        cmd_path.display()
    );
    // Stop hook：用当前可执行文件（优先 ~/.local/bin/vibe-goal，若有）
    let bin = {
        let local = PathBuf::from(home_dir()).join(".local/bin/vibe-goal");
        if local.exists() {
            local.to_string_lossy().to_string()
        } else {
            std::env::current_exe()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| "vibe-goal".into())
        }
    };
    let settings = cdir.join("settings.json");
    let added = add_stop_hook(&settings, &bin)?;
    println!(
        "Stop hook {}：{}（命令：{}）",
        if added { "已添加" } else { "已存在" },
        settings.display(),
        hook_command(&bin)
    );
    let added_ss = add_session_start_hook(&settings, &bin)?;
    let ss_cmd = format!("{} session-start", crate::util::sh_quote(&bin));
    println!(
        "SessionStart hook {}：{}（命令：{}）",
        if added_ss { "已添加" } else { "已存在" },
        settings.display(),
        ss_cmd
    );
    // 兜底驱动定时器：每 2 分钟跑一次 watchdog --auto（会话死了/卡住/上下文满自动拉回来）
    install_watchdog_timer(&bin)?;
    Ok(0)
}

/// 安装/更新用户级 systemd timer：vibe-goal-watchdog.timer（每 2 分钟一次 --auto）。
fn install_watchdog_timer(bin: &str) -> Result<(), String> {
    if std::env::var("VIBE_GOAL_NO_TIMER")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        println!("已跳过 watchdog 定时器安装（VIBE_GOAL_NO_TIMER=1）");
        return Ok(());
    }
    let unit_dir = PathBuf::from(home_dir()).join(".config/systemd/user");
    std::fs::create_dir_all(&unit_dir)
        .map_err(|e| format!("创建 {} 失败：{e}", unit_dir.display()))?;
    let svc = format!(
        "[Unit]\nDescription=vibe-goal watchdog (auto recover pursuing goals)\nAfter=default.target\n\n[Service]\nType=oneshot\nExecStart={} watchdog --once --auto --all\nEnvironment=PATH={}/.local/bin:{}/bin:{}/.cargo/bin:/usr/local/bin:/usr/bin:/bin\n",
        crate::util::sh_quote(bin),
        home_dir(),
        home_dir(),
        home_dir()
    );
    let timer = "[Unit]\nDescription=vibe-goal watchdog timer (every 2 minutes)\n\n[Timer]\nOnBootSec=60s\nOnUnitActiveSec=120s\nAccuracySec=10s\nUnit=vibe-goal-watchdog.service\n\n[Install]\nWantedBy=timers.target\n";
    std::fs::write(unit_dir.join("vibe-goal-watchdog.service"), svc)
        .map_err(|e| format!("写 watchdog service 失败：{e}"))?;
    std::fs::write(unit_dir.join("vibe-goal-watchdog.timer"), timer)
        .map_err(|e| format!("写 watchdog timer 失败：{e}"))?;
    let _ = std::process::Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
    match std::process::Command::new("systemctl")
        .args(["--user", "enable", "--now", "vibe-goal-watchdog.timer"])
        .status()
    {
        Ok(s) if s.success() => println!(
            "watchdog timer 已启用：vibe-goal-watchdog.timer（每 2 分钟 --auto；日志 ~/.local/state/vibe-goal/goal-watchdog.log）"
        ),
        Ok(s) => println!(
            "启用 watchdog timer 失败（退出码 {:?}），可手动：systemctl --user enable --now vibe-goal-watchdog.timer",
            s.code()
        ),
        Err(e) => println!("systemctl 不可用（{e}），跳过启用 watchdog timer"),
    }
    Ok(())
}

fn cmd_uninstall_slash() -> Result<i32, String> {
    let cdir = claude_dir();
    let cmd_path = cdir.join("commands/vibe-goal.md");
    if cmd_path.exists() {
        let _ = std::fs::remove_file(&cmd_path);
        println!("已移除斜线命令：{}", cmd_path.display());
    }
    let removed = remove_stop_hook(&cdir.join("settings.json"))?;
    println!(
        "Stop / SessionStart hook {}",
        if removed {
            "已移除"
        } else {
            "本来就没有"
        }
    );
    Ok(0)
}

fn help_text() -> &'static str {
    r#"vibe-goal —— 目标驱动的持续执行（独立二进制；vibe-anchor 通过 `vibe-anchor goal ...` 委托到这里）

斜线命令（在 Claude Code 里）：/vibe-goal <目标描述> 直接全自动（plan→调研→拆任务→start→立刻开工）
  /vibe-goal <目标描述>         直接给目标：自动 plan→调研→拆任务→start→立刻开工
  /vibe-goal plan <目标>        创建目标并拆解任务（draft）
  /vibe-goal approve            批准计划（可选；start 会自动 approve draft）
  /vibe-goal start [--turns N] [--tokens N] [--minutes N]
                                 开始执行（pursuing），Stop hook 自动续跑；plan 已从目标文本自动识别预算时，
                                 无参数沿用该预算（turns≤100 / tokens≤5m / minutes≤4h 这类写法），显式参数逐轴覆盖
  /vibe-goal status | current   查看计划/预算/当前任务/验收标准覆盖（带上下文/rotate 体检）
  /vibe-goal evidence --criterion N "说明" [--criterion M "说明2"]   为验收标准记录证据（可一次多组；需真实锚点；拒绝敷衍与重复）
  /vibe-goal finish [--note 说明]   一站式收尾：自动跑满 validate 连续轮数 → 自动过剩余阶段（含自动生成 review 产物）→ achieve 推进下一任务
  /vibe-goal phase next --all [说明]   一次通过所有剩余阶段（review 缺产物自动生成会话目录下 review-<task>.md；verify 仍要求 validate 通过）
  /vibe-goal achieve            当前任务验收通过（每条标准都要有证据），切到下一任务
  /vibe-goal block "原因"       当前任务阻塞，切到下一任务或结束
  /vibe-goal pause | resume [--dir D]   暂停 / 恢复（--dir 在非当前目录上操作）
  /vibe-goal extend [--turns N] [--tokens N] [--minutes N]   调整预算（收尾阶段确实还差时用，并说明理由）
  /vibe-goal abandon [原因]     放弃（unmet）
  /vibe-goal clear              清除当前目录的 goal 状态
  /vibe-goal rotate             上下文将满：归档旧 transcript + 写 sessions/<session_id>/handoff.md，用干净上下文重建会话（不带 --continue）
  /vibe-goal phase [list|next [说明]|note <说明>|skip <原因>|reset]  阶段门控：当前阶段要求/推进/跳过/重置
  /vibe-goal review [--note <结论>]   生成 sessions/<session_id>/review-<task>.md（git diff 摘要 + 审查清单 + 标准证据）
  /vibe-goal retro [--print]    生成复盘 sessions/<session_id>/retro.md（做了什么/卡在哪/下次如何避免/方法论是否有效）
  /vibe-goal verify [--task Tx] 一次性验收自检（阶段/证据/validate/审查产物/strict），逐项 PASS/FAIL，不改状态
  /vibe-goal audit [--json]     运行审计（预算利用率/证据/validate 失败/rotate/auto vs 人工），写 sessions/<session_id>/audit.json
  /vibe-goal insights [--json] [--top N]  机器级分析：聚合本机全部 goal state + watchdog 日志 + goal.log 操作统计（token 排行/nudge·rotate 热点/证据膨胀/停滞 goal/操作日志统计段/建议）
  /vibe-goal logs [--tail N] [--all] [--event E] [--outcome O] [--goal ID] [--session ID] [--cmd CMD]
                  [--grep K] [--since T] [--until T] [--json] [--events] [--summary [--json]]
                  [--watchdog] [--stats [--json] [--all]] [--prune [--all] [--json]] [--dir D]
                                 查看操作/运行日志（goal.log，默认最近 50 条并合并轮转分片）、 共享会话事件
                                 （--events）、watchdog 文本日志（--watchdog）、日志汇总统计（--summary）、日志占用
                                 与上限（--stats）、清理历史 archive（--prune；每目录保留 archive_keep 份且
                                 ≤archive_max_mb，至少保留最新 1 份）。配置见下方「日志与轮转」。
  /vibe-goal watchdog [--loop] [--auto] [--all]  兜底驱动：默认只处理当前项目；--all 扫描所有项目（仅 timer 兜底用）
  /vibe-goal report [--print]   生成/打印交付报告（.vibe-anchor/goal/sessions/<session_id>/report.md）
  /vibe-goal help               本说明

何时停（预算平衡）：任务完成度优先——证据齐/阶段完就 `finish`，别为用完预算加活（早停=交付）；
预算某轴 ≥80% 且未收尾则优先收尾，真不够再 extend；有预算上限时连续 5 轮无进展应换方案或 block。
续跑提示按此三信号给出一行【预算平衡】，无预算且进展正常时不提示（省 token）。

命令行（等价，可直接在终端用）：
  vibe-goal plan "<目标>"
  vibe-goal task-add --title "..." --desc "..." --criteria "a;;b" --validate "cmd"
      [--methodology tdd|debug|refactor|review|standard|light] [--phases "a;;b;;c"] [--kind feat|fix|docs|...] [--risk low|medium|high]
  vibe-goal approve
  vibe-goal start --turns 100 --tokens 5000000 --minutes 240
  vibe-goal status | current | evidence ... | finish | achieve | block ... | pause | resume | extend ... | abandon | clear
  vibe-goal phase list|next|note|skip|reset | review | retro | verify | audit | insights [--json] [--top N]
  vibe-goal logs [--tail N] [--all] [--event E] [--outcome O] [--goal ID] [--session ID] [--cmd CMD]
      [--grep K] [--since T] [--until T] [--events] [--summary [--json]] [--json]
      [--watchdog] [--stats [--json] [--all]] [--prune [--all] [--json]] [--dir D]
  vibe-goal hook          （Stop hook 入口，由 Claude Code 调用）
  vibe-goal install       （安装 /vibe-goal 斜线命令 + Stop hook 到 ~/.claude）
  vibe-goal uninstall     （卸载斜线命令 + Stop hook）
  vibe-goal human-attach --dir D --session S [--session-id ID] [--pid PID] [--dry-run]   （人类接管会话时暂停该会话的 goal；vibe-anchor attach 调用）
  vibe-goal human-detach --dir D [--session S] [--session-id ID] [--pid PID]             （人类离开后恢复该会话的 goal；tmux client-detached hook 调用）
  vibe-goal kickoff --dir D [--session S] [--session-id ID] [--pid PID]                  （打印该会话的「立即开工」短指令；vibe-anchor start --no-attach 调用）
  vibe-goal rotate [--session-id ID] [--session S]                                        （只 rotate 目标会话的 goal；多会话同目录时必须指定）

会话隔离：goal state 按 Claude Code 会话 ID 分目录存放于 `.vibe-anchor/goal/sessions/<session_id>/`
  （handoff.md/report.md/archive 等产物也在各自会话目录）。所有命令接受全局参数 `--session-id ID`
  （也可用环境变量 CLAUDE_CODE_SESSION_ID）；不指定时用当前 Claude 会话 ID；同一项目多个会话的 goal
  互不读写、互不驱动。旧版单份 `.vibe-anchor/goal/state.json` 会按归属自动迁移到对应会话目录。

阶段门控：task-add --methodology 给任务挂阶段序列（standard：research→plan→implement→review→verify→retro；
  tdd：red→green→refactor→review；debug：reproduce→hypothesis→fix→regression→verify；
  refactor：baseline→step→verify；review：checklist→findings→fix→verify；light：implement→verify；
  custom 配 --phases 自定义）。当前阶段要求写在续跑提示最前；阶段没走完 achieve 会被拒；
  review 阶段需先 `goal review` 生成 review-<task>.md（或 phase next 带说明）；verify 阶段要求 validate 通过过。
分级（自适应）：--kind/--risk 决定 gate 强度 —— high/fix/security → strict（全部阶段不可跳、validate 3 轮、
  regression 阶段必须通过、review 需产物）；low/docs/chore → light（默认 light 模板、validate 1 轮、仅 verify 不可跳）；
  其余 → standard（validate 2 轮、review/verify 不可跳）。status 显示 kind/risk[gate]。
审查与回顾：`goal review` 写 review-<task>.md（git diff 摘要 + 7 项审查清单 + 证据）；`goal retro` 写 retro.md
  （做了什么/卡在哪/下次如何避免/方法论是否有效）；goal 达成时自动生成 retro.md，report 含「方法论与阶段」表。
预算维度：turns（续跑轮次）、tokens（input+output+cache_creation+cache_read 累计，按 message.id 去重）、minutes（墙钟分钟）；0=不限。
  预算真计量：tokens 含 cache_read（大头，漏计会让预算形同虚设）；同一 message.id 的多条 assistant 记录
  （按 thinking/tool_use/text 拆分、usage 相同）只计一次，避免高估约 1.76x；start 时用该项目最新 transcript 定基线
  （不把 start 前历史算进预算）；续跑提示/status 显示三轴百分比，任一 ≥80% 加【预算将尽】强提示；
  watchdog 对已耗尽预算的 pursuing goal 自动置 budget-limited；extend 后重新评估，仍有轴耗尽会报错提示。
上下文成本：state 记录最近一次请求的上下文 token 数（input+cache_creation+cache_read）与峰值；
  上下文 ≥100k tokens（GOAL_ROTATE_CONTEXT_TOKENS 可覆盖）或 transcript ≥40MiB 时续跑提示/status 给【上下文将满】，
  watchdog 自动 rotate 同样以此为条件（上下文越长每轮 cache_read 越贵）。
文档落盘：过程性产物（report/retro/review/handoff/audit）留在 `.vibe-anchor/goal/sessions/<sid>/`；长期文档放
  `docs/<类别>/YYYY-MM-DD-<slug>.md`（plans/audits/design/ops/guides/notes/archive），`docs/` 根只放 `docs/README.md`
  索引，禁止平铺；每个新文档补一行索引，被取代的旧文档移到 `docs/archive/`（新增：agent 默认会把文档堆在 docs/ 根）。
日志与轮转（`vibe-goal logs`）：所有操作/运行记录都有完整日志——
  `~/.local/state/vibe-goal/goal.log`（JSON Lines：cmd/history/validate/hook/watchdog/archive）、
  `~/.local/state/vibe-goal/goal-watchdog.log`（watchdog 文本行）、`~/.local/state/vibe-anchor/events.log`
  （共享事件：goal.human-detach/goal.rotate/session.rebuild_kill）。`logs` 读 goal.log 并合并轮转分片，
  支持 `--tail N`（默认 50，0=全部）、`--all`（全部项目）、`--event/--outcome/--goal/--session/--cmd/--grep` 过滤、
  `--since/--until` 时间窗口（epoch/YYYY-MM-DD/10m·2h·1d）、`--json`、`--events`（共享 events.log 含分片）、
  `--summary [--json]`（事件分布/cmd 成功率与耗时/错误 Top/时间范围）、`--watchdog`、`--stats [--json]`（占用与上限，
  含 `units_note` 与 `stats_extra`）、`--prune [--all] [--json]`（立即按保留规则清理历史 archive）、`--dir D`；
  `insights` 同样合并读取 watchdog 分片，并读整个 goal.log 输出「操作日志统计（goal.log）」段（`log_events`/`cmd_outcomes`/
  `cmd_success_rate`/`slowest_cmds`/`errors_top`/`recent_errors`）。cmd 记录带 `sub`/`exit_code`、validate 记录带
  `goal_id`/`session_id`/`cursor`。轮转与磁盘上限配置在 `~/.config/vibe-anchor/config.toml` 的 `[logging]`
  （`VIBE_ANCHOR_CONFIG` 可覆盖路径；缺省兼容默认值）：`goal_log_mb=10`、`goal_log_keep=3`、`events_log_mb=10`、
  `events_log_keep=3`、`watchdog_log_mb=10`、`watchdog_log_keep=3`、`archive_keep=3`、`archive_max_mb=256`、
  `max_total_mb=80`。每类行式日志写前按大小轮转（≥阈值即 `.1..keep` 后移、最旧分片丢弃；mb=0 不按大小轮转，
  keep=0 轮转时丢弃旧内容只留新文件）；`goal.log`+`goal-watchdog.log`（含全部分片）合计超过 `max_total_mb` 时
  从最旧分片删起，主文件不删（0=不限制）；archive 每目录始终保留最新 1 份。详见
  `docs/guides/2027-01-02-goal-logs-and-rotation.md`。
省 token（token ≈ 往返次数 × 每轮上下文，cache_read 占约 96%）：续跑提示与指南带【省 token 规则】——
  一轮内把互不依赖的查证/编辑批量发出（同一条消息多个工具调用），别一件事一次往返；
  禁止整文件 dump/整篇 cat（先 grep -n 再 Read 局部或 head/tail）；同一文件别反复整篇读写、改完一次跑全量测试；
  不反复读大截图/图片，大输出只看尾部；证据只写文件:行号+命令+输出摘要；goal audit/report 增加效率指标
  （每证据/每完成任务 token、上下文峰值、去重记录数、每往返工具数与每往返上下文）。
Token 成本控制（三层）：
  1) 轻量续跑提示：Stop hook 每轮默认用紧凑版（≤1000 字符，含阶段/待补标准/validate/预算/上下文/三条省 token 硬规则/操作指令），
     完整指南（自审清单/省 token 规则）只在 SessionStart 首轮与 goal start 输出一次；GOAL_PROMPT=full 回退完整版，
     state.compact_prompt=false 也可回退；
  2) 上下文自动压缩：Claude 家族启动脚本默认注入 CLAUDE_CODE_AUTO_COMPACT_WINDOW=100000（[limits]
     auto_compact_window 可改，0 关闭，[env] 已显式设置不覆盖）——本机实测未配时上下文涨到 500k、349 轮平均 293k、
     cache_read 1.02 亿；提前压缩把每轮上下文控制在阈值内；
  3) goal start 上下文体检：当前 transcript 上下文超阈值时打印 ⚠ 告警建议先 rotate/新开会话；rotate 被拒
     （有人连接/hold）时明确「不要重试，继续当前任务，分离后再 rotate」，避免重复白烧一轮；
  4) 管理命令批量收尾：实测上一轮 44 个模型轮次里 17 轮（38% 上下文）全是纯管理命令（phase next 21 次/
     achieve 7 次/evidence 5 次/review 2 次）。现在用 `<evidence .../>` 标签或批量 evidence、`goal phase next --all`、
     `goal finish` 把每任务收尾压成 1~2 次调用（少烧几轮大上下文）。
validate 门禁：连续通过 min_validate_rounds（默认 2；strict 3/light 1）轮才允许 achieve（人工与 hook 自动验收同门槛）；
  validate 默认超时 120s（GOAL_VALIDATE_TIMEOUT 可覆盖，超时杀进程组按失败算），失败把末尾错误输出记入
  last_validate_error 并在续跑提示显示；Stop hook 安装 timeout 130s（旧 15s 会误杀慢测试，install 自动升级）。
review 新鲜度：goal review 记录工作区改动指纹；review 之后代码再改 → 指纹不一致，review 阶段 phase next 被拒，
  需重新 goal review。证据里提到的文件路径不存在时给警告（不拒绝）。
验收：任务有 criteria 时，每条标准都需有 `--criterion N` 证据（或 `<evidence criterion="N" note="..."/>` 标签），`achieve` 才会通过；
      有 validate 命令时，连续通过 min_validate_rounds（默认 2）轮只自动记 #1，#2 起仍要真证据 —— validate 通过 ≠ 任务完成。
      质量门禁：`achieve` 同步跑 validate，失败拒绝；证据拒绝过短/敷衍词（done/ok/完成 等）。
全自动：Stop hook 每轮自动执行 validate，达标后自动记 #1 并自动 achieve 推进下一任务；
  续跑提示要求完整工作流（调研→方案→实现→编译→测试→自审→交付），不是只做最小一步；
  连续 block 超过 30 轮且 45 分钟无进展会自动暂停（交给人），不会无限烧 token。
人类接管：`vc attach` 会把该目录 pursuing 的 goal 暂停（history human-attached），最后一个客户端脱离后自动恢复 pursuing。
上下文自愈：continuation prompt 带上下文 tokens/峰值与 transcript 体量（rotate 阈值 100k tokens 或 40 MiB）；`goal rotate` 归档旧 transcript + 写
  .vibe-anchor/goal/sessions/<session_id>/handoff.md（目标/当前任务/验收标准/证据/下一步），再用干净上下文重建会话（不带 --continue），
  新会话 SessionStart/Stop hook 首段要求先读 handoff.md。rotate 只作用于目标会话（多会话同目录时必须 --session-id/--session）。
API 重试：`status.rs` 识别 503/retrying/attempt 为 retrying（只扫底部活跃区，paused 不算）；
  watchdog/keep 对 retrying 不投递、不打断、不 rotate。
投递去重：recent_deliveries 记录 (kind,digest)；同一条续跑指令 600s 内只发一次；nudge 阈值随停滞轮数退避（最多 +1200s）。
自审清单：continuation prompt 的【自审清单】5 项（对照标准/回归/边界/TODO/证据可复核）；证据拒绝敷衍长句与无锚点短句；
  自动验收任务标 auto_achieved（status/report 显示 [achieved/auto]，报告含「质量摘要」表）。
兜底驱动：`goal watchdog [--loop] [--auto] [--all]` 定期处理 pursuing goal：默认只处理当前项目；显式 --all 才扫所有项目（systemd timer 使用 --all）：dead/missing→（--auto 自动重建）、
  idle 超阈值→投递续跑、transcript 超阈值→（--auto 自动 rotate）、waiting→needs-human；goal install 会装每 2 分钟的 watchdog timer。
停滞感知：continuation prompt 显示距上次进展轮数，≥5 轮加【停滞警告】、≥15 轮加【严重停滞】；剩余 turns≤3 提示收尾。
交付报告：goal 达成自动写 .vibe-anchor/goal/sessions/<session_id>/report.md；`goal report [--print]` 随时生成/打印。
最终汇报：goal 达成时 `finish`/`achieve` 与 Stop hook 会打印「给用户的最终汇报」模板（`render_delivery_summary`：一句话结论 → 关键结果 → 验证方式 → 遗留风险/下一步）；给用户的最终回复必须按这四段顺序用完整中文句子写，先给一句话结论再展开，禁止零碎要点堆砌、术语堆砌和长路径清单。
交付链接：模板末尾的「### 交付链接」段规定——给用户的每个链接/文件位置都必须是能直接点开的绝对 URL 或绝对路径，禁止只写相对路径（如仓库内相对路径）；仓库文件按 origin remote 推导成 `https://github.com/<org>/<repo>/blob/<branch>/<path>`，本机服务给 `http://<IP>:<端口>`，本机文件给 `/home/...` 全路径，交付前用 `gh api repos/<org>/<repo>/contents/<path>` 核对（`web_root_from_remote`/`repo_absolute_url`/`delivery_links_section` 实现）。
"#
}

pub(crate) fn dir_of(p: &crate::tmux::PaneInfo) -> String {
    // 与 vibe-anchor 的 dir_of 同义：目录被重命名/移动时，旧 @va_dir 不存在则以进程实际 cwd 为准；
    // 否则仍以 @va_dir 为准（进程在子目录里 cd 也不该改 key）。
    if !p.va_dir.is_empty() {
        if !p.current_path.is_empty()
            && p.current_path != p.va_dir
            && !std::path::Path::new(&p.va_dir).is_dir()
        {
            return p.current_path.clone();
        }
        return p.va_dir.clone();
    }
    p.current_path.clone()
}

fn tmux_supports_env() -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        let v = std::process::Command::new("tmux")
            .arg("-V")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        let ver = v.trim().strip_prefix("tmux ").unwrap_or("");
        let mut it = ver
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty());
        let major: u32 = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        let minor: u32 = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        (major, minor) >= (3, 2)
    })
}

/// 重建会话时等价的会话启动（原来是 vibe-anchor 的 commands::tmux_start_with_cfg）：
/// 起 tmux 会话、写 @va_* 元数据、update registry、返回 pane pid；不改终端 UX 钩子。
fn tmux_start_with_cfg(
    cfg: &crate::config::Config,
    name: &str,
    dir: &str,
    cols: u16,
    rows: u16,
    envs: &[(String, String)],
    launcher_name: &str,
    launcher_cmd: &str,
    extra_args: &[String],
    hold: bool,
    script_path: &Path,
) -> Result<u32, String> {
    use crate::tmux::Tmux;
    let tmux = Tmux::from_config(cfg);
    let cmd = format!(
        "exec sh {}",
        crate::util::sh_quote(&script_path.to_string_lossy())
    );
    if tmux.has_session(name) {
        return Err(format!("tmux 会话已存在：{name}"));
    }
    let _ = tmux.run(&["set-option", "-g", "history-limit", "50000"]);
    let mut args: Vec<String> = vec!["new-session".into(), "-d".into(), "-s".into(), name.into()];
    args.extend(["-x".into(), cols.to_string()]);
    args.extend(["-y".into(), rows.to_string()]);
    args.extend(["-c".into(), dir.to_string()]);
    if tmux_supports_env() {
        for (k, v) in envs {
            args.extend(["-e".into(), format!("{k}={v}")]);
        }
    }
    args.push(cmd);
    let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    tmux.run(&a)?;
    let mode = if hold { "hold" } else { "auto" };
    tmux.set_opt(name, crate::tmux::OPT_DIR, dir)?;
    tmux.set_opt(name, crate::tmux::OPT_LAUNCHER, launcher_name)?;
    tmux.set_opt(name, crate::tmux::OPT_LAUNCHER_CMD, launcher_cmd)?;
    tmux.set_opt(name, crate::tmux::OPT_MODE, mode)?;
    tmux.set_opt(name, crate::tmux::OPT_CREATED, &now_secs().to_string())?;
    let _ = tmux.run(&["set-option", "-w", "-t", name, "remain-on-exit", "on"]);
    for opt in ["mouse off", "window-size latest", "prefix2 C-a"] {
        let kv: Vec<&str> = opt.split(' ').collect();
        if tmux.run(&["set-option", "-g", kv[0], kv[1]]).is_err()
            && kv[0] == "window-size"
            && kv[1] == "latest"
        {
            let _ = tmux.run(&["set-option", "-g", "window-size", "largest"]);
        }
    }
    let _ = tmux.run(&["set-option", "-t", name, "status", "off"]);
    let _ = tmux.run(&["set-option", "-t", name, "history-limit", "50000"]);
    let _ = tmux.run(&["set-option", "-t", name, "mouse", "off"]);
    let _ = tmux.set_opt(name, "window-size", "latest");
    crate::store::Registry::update(|reg| {
        reg.upsert(crate::store::SessionRec {
            session: name.into(),
            dir: dir.into(),
            launcher: launcher_name.into(),
            command: launcher_cmd.into(),
            args: extra_args.to_vec(),
            mode: mode.into(),
            created_at: now_secs(),
            last_activity: String::new(),
            last_attached_at: 0,
            active_secs: 0,
            last_sample_at: 0,
            last_state: String::new(),
        });
    })?;
    tmux.session_pid(name)
}

pub fn run(dir: &Path, args: &[String]) -> Result<i32, String> {
    let (explicit_sid, args) = extract_session_id(args);
    let _sid_guard = explicit_sid
        .as_deref()
        .map(|sid| apply_session_override(Some(sid.to_string())));
    let args = args.as_slice();
    if args.is_empty() {
        print!("{}", help_text());
        return Ok(0);
    }
    let sub = args[0].as_str();
    let rest = &args[1..];
    // 统一项目解析：子目录执行任意 goal 子命令都落到同项目最近的 state（不越过 .git 边界），
    // 与 plan 的防分裂一致；hook/session-start/watchdog/human-detach/install 走各自入口。
    let resolved_storage;
    let dir: &Path = match sub {
        "hook" | "session-start" | "watchdog" | "human-detach" | "human-attach" | "kickoff"
        | "install" | "uninstall" | "help" | "--help" | "-h" | "logs" => dir,
        _ => {
            resolved_storage = resolve_project_dir(dir);
            if resolved_storage != dir {
                println!(
                    "检测到同项目已有 goal state，使用项目根：{}",
                    resolved_storage.display()
                );
            }
            resolved_storage.as_path()
        }
    };
    // 所有会改 state 的子命令整段持项目 goal 锁：load→多步改→save 期间别的进程无法插队，
    // 避免同项目并发命令/会话用旧快照互相覆盖（锁可重入，save_state 内层再加锁无害）。
    let mutating = matches!(
        sub,
        "plan"
            | "task-add"
            | "task"
            | "task-rm"
            | "task-remove"
            | "approve"
            | "start"
            | "evidence"
            | "ev"
            | "achieve"
            | "finish"
            | "block"
            | "pause"
            | "resume"
            | "phase"
            | "ph"
            | "review"
            | "rv"
            | "retro"
            | "ret"
            | "extend"
            | "abandon"
    );
    if sub == "clear" {
        // clear 自己在目标会话目录存在时才加锁，避免给不存在的会话创建空目录/锁文件
        return log_cmd_and_run(dir, sub, args, rest, || run_locked(dir, sub, rest));
    }
    if mutating {
        return log_cmd_and_run(dir, sub, args, rest, || {
            with_project_lock(dir, || run_locked(dir, sub, rest))
        });
    }
    log_cmd_and_run(dir, sub, args, rest, || run_locked(dir, sub, rest))
}

/// 记录每次子命令调用的 cmd 事件后执行：含 outcome（ok/err）、duration_ms、dir、goal_id、
/// session_id；argv 已在 events::sanitize_argv 脱敏（token/secret/password/api-key 等值为 ***）。
fn log_cmd_and_run(
    dir: &Path,
    sub: &str,
    args: &[String],
    rest: &[String],
    f: impl FnOnce() -> Result<i32, String>,
) -> Result<i32, String> {
    let _ctx = crate::goallog::set_ctx_dir(dir);
    let started = std::time::Instant::now();
    let res = f();
    let duration_ms = started.elapsed().as_millis() as u64;
    let sid = current_session_id();
    // goal_id：从当前会话目录 state 读（读不到留空；不创建目录/不加锁）
    let goal_id = load_state_for(dir, &sid)
        .map(|s| s.goal_id)
        .unwrap_or_default();
    let outcome = match &res {
        Ok(0) => "ok",
        Ok(_) => "ok",
        Err(_) => "err",
    };
    let argv = crate::events::sanitize_argv(args).join(" ");
    let mut extra = serde_json::json!({
        "cmd": sub,
        // sub 与 cmd 同值：显式标出命令名（旧记录可能没有 sub，logs 输出兼容回退到 cmd）
        "sub": sub,
        "outcome": outcome,
        "duration_ms": duration_ms,
        "dir": dir.to_string_lossy(),
        "goal_id": goal_id,
        "session_id": sid,
        "argv_sanitized": argv,
    });
    if let Err(e) = &res
        && let Some(o) = extra.as_object_mut()
    {
        o.insert("error".into(), serde_json::json!(e));
    }
    if let Ok(code) = &res
        && let Some(o) = extra.as_object_mut()
    {
        o.insert("exit_code".into(), serde_json::json!(code));
    }
    let detail = match &res {
        Ok(_) => format!("{sub} 完成（{duration_ms}ms）"),
        Err(e) => format!("{sub} 失败：{e}"),
    };
    crate::goallog::log("cmd", &detail, extra);
    let _ = rest;
    res
}

fn run_locked(dir: &Path, sub: &str, rest: &[String]) -> Result<i32, String> {
    match sub {
        "help" | "--help" | "-h" => {
            print!("{}", help_text());
            Ok(0)
        }
        "plan" => {
            let force = rest.iter().any(|a| a == "--force");
            let filtered: Vec<String> = rest.iter().filter(|a| *a != "--force").cloned().collect();
            cmd_plan(dir, &filtered, force)
        }
        "task-add" | "task" => cmd_task_add(dir, rest),
        "task-rm" | "task-remove" => cmd_task_rm(dir, rest),
        "approve" => cmd_approve(dir),
        "start" => cmd_start(dir, rest),
        "status" => {
            let _ = update_state(dir, sync_transcript_tokens);
            let st = load_state(dir).ok_or("当前目录没有 goal")?;
            print!("{}", render_status_with_dir(&st, now_secs(), dir));
            Ok(0)
        }
        "current" | "cursor" => {
            let _ = update_state(dir, sync_transcript_tokens);
            let st = load_state(dir).ok_or("当前目录没有 goal")?;
            print!("{}", render_cursor(&st, now_secs()));
            Ok(0)
        }
        "evidence" | "ev" => cmd_evidence(dir, rest),
        "achieve" => cmd_achieve(dir, rest),
        "finish" => cmd_finish(dir, rest),
        "block" => cmd_block(dir, rest),
        "pause" => {
            let d = take_dir_arg(rest)?;
            if !state_path(&d).is_file() {
                return Err(format!(
                    "--dir {} 没有 goal state（拒绝跨项目 pause）",
                    d.display()
                ));
            }
            cmd_pause(&d)
        }
        "resume" => {
            let d = take_dir_arg(rest)?;
            if !state_path(&d).is_file() {
                return Err(format!(
                    "--dir {} 没有 goal state（拒绝跨项目 resume）",
                    d.display()
                ));
            }
            cmd_resume(&d)
        }
        "phase" | "ph" => cmd_phase(dir, rest),
        "review" | "rv" => cmd_review(dir, rest),
        "retro" | "ret" => cmd_retro(dir, rest),
        "verify" | "check" => cmd_verify(dir, rest),
        "audit" | "stats" => cmd_audit(dir, rest),
        "insights" => cmd_insights(dir, rest),
        "logs" => cmd_logs(dir, rest),
        "extend" => cmd_extend(dir, rest),
        "abandon" => cmd_abandon(dir, rest),
        "clear" => cmd_clear(dir),
        "hook" => cmd_hook(),
        "session-start" => cmd_session_start(),
        "rotate" => cmd_rotate(dir, rest),
        "watchdog" => {
            let dir = project_dir()?;
            cmd_watchdog(&dir, rest)
        }
        "human-detach" => {
            // tmux client-detached hook 调用：最后一个客户端离开时恢复因接管而暂停的 goal。
            // 必须带 --dir（来自该会话 @va_dir）；缺省时只认 cwd 自身/同项目边界内 state。
            // 多会话同目录：用 --session-id / --session <tmux会话> / --pid <pane_pid> 精确定位，
            // 只恢复目标会话的 goal，不碰同目录其他会话。
            let dir = match arg_value(rest, "--dir") {
                Some(d) => PathBuf::from(d),
                None => resolve_project_dir(&project_dir()?),
            };
            let session = arg_value(rest, "--session").unwrap_or_default();
            let proc_sid = arg_value(rest, "--pid")
                .and_then(|v| v.parse::<u32>().ok())
                .and_then(crate::util::proc_session_id)
                .unwrap_or_default();
            let sid = match locate_goal_session(&dir, &current_session_id(), &session, &proc_sid) {
                Ok(s) => s,
                Err(_) => return Ok(0), // 没有可恢复的 goal：静默放行
            };
            if load_state_for(&dir, &sid).is_none() {
                return Ok(0);
            }
            crate::events::log_with(
                "goal.human-detach",
                &sid,
                &format!(
                    "human-detach hook dir={} session_id={sid} session={session}",
                    dir.display()
                ),
                serde_json::json!({"dir": dir.to_string_lossy(), "session_id": sid}),
            );
            if resume_if_human_for(&dir, &sid) {
                let gid = load_state_for(&dir, &sid)
                    .map(|g| g.goal_id)
                    .unwrap_or_default();
                println!("▶ goal {gid} 已自动恢复 pursuing（人类已离开）");
            }
            Ok(0)
        }
        "human-attach" => {
            // vibe-anchor 的 `vc attach` 调用：人类接管会话时暂停该会话 pursuing 的 goal；
            // `--dry-run` 只打印将会执行的动作，不改 state。
            let dry = rest.iter().any(|a| a == "--dry-run");
            let dir = match arg_value(rest, "--dir") {
                Some(d) => PathBuf::from(d),
                None => resolve_project_dir(&project_dir()?),
            };
            let session = arg_value(rest, "--session").unwrap_or_default();
            let proc_sid = arg_value(rest, "--pid")
                .and_then(|v| v.parse::<u32>().ok())
                .and_then(crate::util::proc_session_id)
                .unwrap_or_default();
            let sid = match locate_goal_session(&dir, &current_session_id(), &session, &proc_sid) {
                Ok(s) => s,
                Err(e) => {
                    // 无 goal（或无法唯一确定目标）时不误暂停别人的 goal；dry-run 也保持安静
                    if has_goal_storage(&dir) {
                        eprintln!("vibe-goal：{e}");
                    }
                    return Ok(0);
                }
            };
            if dry {
                if let Some(st) = load_state_for(&dir, &sid)
                    && st.lifecycle == L_PURSUING
                {
                    println!(
                        "[dry-run] goal pause（human-attached）@ {} (session_id={sid})",
                        dir.display()
                    );
                }
                return Ok(0);
            }
            if let Some(gid) = pause_for_human_for(&dir, &sid, &session) {
                eprintln!(
                    "⏸ 接管会话 {session}：该会话的 goal（{gid}，session_id={sid}）已暂停，离开后自动恢复。"
                );
            }
            Ok(0)
        }
        "kickoff" => {
            // vibe-anchor 的 `start --no-attach` 调用：该会话有 pursuing 的 goal 时打印「立即开工」短指令。
            let dir = match arg_value(rest, "--dir") {
                Some(d) => PathBuf::from(d),
                None => resolve_project_dir(&project_dir()?),
            };
            let session = arg_value(rest, "--session").unwrap_or_default();
            let proc_sid = arg_value(rest, "--pid")
                .and_then(|v| v.parse::<u32>().ok())
                .and_then(crate::util::proc_session_id)
                .unwrap_or_default();
            let sid = match locate_goal_session(&dir, &current_session_id(), &session, &proc_sid) {
                Ok(s) => s,
                Err(_) => return Ok(0), // 该会话没有 goal：不输出（不误发别人的 goal）
            };
            if let Some(prompt) = kickoff_if_pursuing_for(&dir, &sid) {
                println!("{prompt}");
            }
            Ok(0)
        }
        "install" => cmd_install_slash(),
        "uninstall" => cmd_uninstall_slash(),
        "report" => {
            let st = load_state(dir).ok_or("当前目录没有 goal")?;
            let p = write_report(dir, &st, now_secs())?;
            if rest.iter().any(|a| a == "--print") {
                print!("{}", render_report(&st, now_secs()));
            } else {
                println!("交付报告已生成：{}", p.display());
            }
            Ok(0)
        }
        "json" => {
            let st = load_state(dir).ok_or("当前目录没有 goal")?;
            println!("{}", serde_json::to_string_pretty(&st).unwrap());
            Ok(0)
        }
        other => Err(format!("未知子命令 `{other}`（`vibe-goal help` 查看用法）")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_amounts() {
        assert_eq!(parse_amount("5000000").unwrap(), 5_000_000);
        assert_eq!(parse_amount("5m").unwrap(), 5);
        assert_eq!(parse_amount("2h").unwrap(), 120);
        assert_eq!(parse_amount("100k").unwrap(), 100_000);
        assert_eq!(parse_minutes("8h").unwrap(), 480);
        assert_eq!(parse_minutes("90").unwrap(), 90);
        assert_eq!(parse_minutes("90s").unwrap(), 2);
        assert_eq!(parse_tokens("5m").unwrap(), 5_000_000);
        assert_eq!(parse_tokens("500k").unwrap(), 500_000);
        assert_eq!(parse_tokens("5000000").unwrap(), 5_000_000);
    }

    fn task_with_criteria(n: usize, rounds: u32) -> Task {
        Task {
            id: "T1".into(),
            title: "t".into(),
            criteria: (1..=n).map(|i| format!("标准{i}")).collect(),
            validate: "true".into(),
            status: "active".into(),
            min_validate_rounds: rounds,
            ..Default::default()
        }
    }

    fn state_with(task: Task) -> GoalState {
        GoalState {
            version: 1,
            goal_id: "g".into(),
            mission: "m".into(),
            lifecycle: L_PURSUING.into(),
            cursor: "T1".into(),
            tasks: vec![task],
            budget: Budget::default(),
            session_id: String::new(),
            created_at: 0,
            started_at: Some(0),
            ended_at: None,
            ended_reason: None,
            transcript_path: String::new(),
            transcript_offset: 0,
            history: vec![],
            stop_hook_driver: true,
            consecutive_blocks: 0,
            last_progress_at: 0,
            paused_by: String::new(),
            turns_since_progress: 0,
            recent_deliveries: vec![],
            handoff_pending: false,
            action_fail_count: 0,
            action_retry_after: 0,
            last_action_error: String::new(),
            tally_last_msg_id: String::new(),
            context_tokens: 0,
            context_peak_tokens: 0,
            deduped_records: 0,
            bound_tmux_session: String::new(),
            nudge_no_progress_count: 0,
            compact_prompt: true,
        }
    }

    #[test]
    fn validate_only_records_c1_after_n_rounds() {
        // 连续通过 1 轮：还没到门槛，一条证据都不记
        let mut t = task_with_criteria(3, 2);
        assert_eq!(apply_validate(&mut t, Some("ok".into()), 1), "passed");
        assert!(t.evidence.is_empty(), "第 1 轮不该记证据");
        // 第 2 轮：只记 criterion 1，绝不全量打证据
        assert_eq!(apply_validate(&mut t, Some("ok".into()), 2), "recorded-c1");
        assert_eq!(t.evidence.len(), 1);
        assert_eq!(t.evidence[0].criterion, 1);
        // 多 criteria 任务此时仍不能自动 achieve
        let mut st = state_with(t);
        assert!(!task_achieved(&mut st, 0), "只剩 c1 证据时不允许完成");
        // validate 失败一次即清零连续计数
        let mut t2 = task_with_criteria(2, 2);
        assert_eq!(apply_validate(&mut t2, Some("ok".into()), 1), "passed");
        assert_eq!(apply_validate(&mut t2, None, 2), "failed");
        assert_eq!(t2.validate_passes, 0);
        // min_validate_rounds=1 时通过一轮即可记 c1
        let mut t3 = task_with_criteria(2, 1);
        assert_eq!(apply_validate(&mut t3, Some("ok".into()), 1), "recorded-c1");
        assert_eq!(t3.evidence.len(), 1);
        // 没有验收标准时不记证据
        let mut t4 = task_with_criteria(0, 2);
        assert_eq!(apply_validate(&mut t4, Some("ok".into()), 1), "passed");
        assert!(t4.evidence.is_empty());
    }

    #[test]
    fn achieve_rejects_missing_criteria() {
        let mut st = state_with(task_with_criteria(3, 2));
        st.tasks[0].evidence.push(Evidence {
            ts: 0,
            criterion: 1,
            note: "c1".into(),
            auto: false,
        });
        assert!(!task_achieved(&mut st, 0));
        st.tasks[0].evidence.push(Evidence {
            ts: 0,
            criterion: 2,
            note: "c2".into(),
            auto: false,
        });
        assert!(!task_achieved(&mut st, 0));
        st.tasks[0].evidence.push(Evidence {
            ts: 0,
            criterion: 3,
            note: "c3".into(),
            auto: false,
        });
        assert!(task_achieved(&mut st, 0), "三条都齐了就该通过");
    }

    #[test]
    fn budget_axes() {
        let mut st = GoalState {
            version: 1,
            goal_id: "g".into(),
            mission: "m".into(),
            lifecycle: L_PURSUING.into(),
            cursor: "T1".into(),
            tasks: vec![Task {
                id: "T1".into(),
                title: "t".into(),
                status: "active".into(),
                ..Default::default()
            }],
            budget: Budget {
                turns_max: 2,
                tokens_max: 100,
                minutes_max: 10,
                started_at: 1000,
                ..Default::default()
            },
            session_id: String::new(),
            created_at: 0,
            started_at: Some(1000),
            ended_at: None,
            ended_reason: None,
            transcript_path: String::new(),
            transcript_offset: 0,
            history: vec![],
            stop_hook_driver: true,
            consecutive_blocks: 0,
            last_progress_at: 0,
            paused_by: String::new(),
            turns_since_progress: 0,
            recent_deliveries: vec![],
            handoff_pending: false,
            action_fail_count: 0,
            action_retry_after: 0,
            last_action_error: String::new(),
            tally_last_msg_id: String::new(),
            context_tokens: 0,
            context_peak_tokens: 0,
            deduped_records: 0,
            bound_tmux_session: String::new(),
            nudge_no_progress_count: 0,
            compact_prompt: true,
        };
        assert_eq!(budget_exhausted(&st, 1000), None);
        st.budget.turns_used = 2;
        assert_eq!(budget_exhausted(&st, 1000), Some("turns"));
        st.budget.turns_used = 0;
        st.budget.tokens_used = 100;
        assert_eq!(budget_exhausted(&st, 1000), Some("tokens"));
        st.budget.tokens_used = 0;
        assert_eq!(budget_exhausted(&st, 1000 + 600), Some("minutes"));
    }

    #[test]
    fn evidence_tags() {
        let s = r#"done <evidence criterion="1" note="cargo test 输出 141 passed" file="src/goal.rs" line="12"/> and <evidence criterion='2' note='manual 检查'/>"#;
        let v = parse_evidence_tags(s);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].criterion, 1);
        // 结构化锚点：file/line 拼成「文件:行号 — 说明」放在最前面，方便后续存在性校验与「可定位」归因
        assert_eq!(v[0].note, "src/goal.rs:12 — cargo test 输出 141 passed");
        assert_eq!(v[0].file, "src/goal.rs");
        assert_eq!(v[0].line, Some(12));
        assert_eq!(v[1].criterion, 2);
        assert_eq!(v[1].note, "manual 检查");
        assert_eq!(v[1].line, None);
        // note 为空时只拼锚点
        let v2 = parse_evidence_tags(r#"<evidence criterion="1" file="x.rs" line="3"/>"#);
        assert_eq!(v2[0].note, "x.rs:3");
        // 说明里已经写了自己的锚点就不重复拼
        let v3 = parse_evidence_tags(
            r#"<evidence criterion="1" note="src/goal.rs:12 新增函数" file="src/goal.rs" line="12"/>"#,
        );
        assert_eq!(v3[0].note, "src/goal.rs:12 新增函数");
    }

    #[test]
    fn report_contains_goal_tasks_evidence() {
        let mut st = state_with(task_with_criteria(2, 2));
        st.mission = "把 X 做完".into();
        st.tasks[0].title = "实现 X".into();
        st.tasks[0].validate = "cargo test".into();
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/x.rs:10 实现，cargo test 通过".into(),
            auto: false,
        });
        st.tasks[0].status = "achieved".into();
        st.lifecycle = L_ACHIEVED.into();
        let r = render_report(&st, 100);
        assert!(r.contains("# vibe-goal 交付报告"));
        assert!(r.contains("把 X 做完"));
        assert!(r.contains("实现 X"));
        assert!(r.contains("cargo test"));
        assert!(r.contains("src/x.rs:10 实现，cargo test 通过"));
        assert!(r.contains("[x] #1"));
        assert!(r.contains("[ ] #2"));
        assert!(r.contains("1/1 完成"));
    }

    #[test]
    fn stall_warning_escalates() {
        let mut st = state_with(task_with_criteria(1, 2));
        st.turns_since_progress = 0;
        let p0 = continuation_prompt(&st, 0);
        assert!(p0.contains("距上次进展 0 轮"));
        assert!(!p0.contains("停滞警告"));
        st.turns_since_progress = STALL_WARN_TURNS;
        let p1 = continuation_prompt(&st, 0);
        assert!(p1.contains("【停滞警告】"), ">=5 轮应出现警告");
        assert!(!p1.contains("【严重停滞】"));
        st.turns_since_progress = STALL_STRONG_TURNS;
        let p2 = continuation_prompt(&st, 0);
        assert!(p2.contains("【严重停滞】"), ">=15 轮应出现强提示");
        // 预算将尽提示
        st.budget.turns_max = 10;
        st.budget.turns_used = 8;
        let p3 = continuation_prompt(&st, 0);
        assert!(p3.contains("【预算将尽】"));
        // mark_progress 清零
        st.turns_since_progress = 7;
        st.consecutive_blocks = 9;
        mark_progress(&mut st);
        assert_eq!(st.turns_since_progress, 0);
        assert_eq!(st.consecutive_blocks, 0);
    }

    #[test]
    fn quality_gate_self_review_and_auto_flag() {
        // 1) continuation prompt 含自审清单
        let st = state_with(task_with_criteria(2, 2));
        let p = continuation_prompt(&st, 1000);
        assert!(p.contains("【自审清单】"), "续跑提示必须带自审清单");
        assert!(p.contains("逐条对照"));
        assert!(p.contains("回归检查"));
        assert!(p.contains("边界与错误处理"));
        assert!(p.contains("没有遗留 TODO"));
        // 2) evidence_quality 扩充：敷衍长句/重复字符/无可复核锚点被拒，具体证据被接受
        for bad in [
            "全部完成了，测试也通过了，没问题",
            "完成了，通过了，都好了",
            "1111111111",
            "aaaaaaaaaaaa",
            "我已经全部做完了并且测试没问题",
        ] {
            assert!(evidence_quality(bad).is_err(), "应拒绝：{bad}");
        }
        for good in [
            "cargo test 41 passed; 0 failed，新增单测 quality_gate",
            "src/goal.rs:630 render_handoff 写出 handoff.md，内容含当前任务",
            "实测 vc list 输出 STATE=retrying DETAIL=API 重试…",
        ] {
            assert!(evidence_quality(good).is_ok(), "应接受：{good}");
        }
        // 3) auto_achieved 标记：自动路径设 true、人工 achieve 设 false；status/report 可见
        let mut st2 = state_with(task_with_criteria(1, 2));
        st2.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/x.rs:1 完成并 cargo test 通过".into(),
            auto: false,
        });
        assert!(task_achieved(&mut st2, 0));
        assert!(!st2.tasks[0].auto_achieved, "task_achieved 默认是人工路径");
        // 模拟 tag 自动路径设置 auto_achieved
        let mut st3 = state_with(task_with_criteria(1, 2));
        st3.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/x.rs:1 完成并 cargo test 通过".into(),
            auto: false,
        });
        if task_achieved(&mut st3, 0) {
            st3.tasks[0].auto_achieved = true;
        }
        st3.tasks[0].status = "achieved".into();
        st3.lifecycle = L_ACHIEVED.into();
        let stxt = render_status(&st3, 100);
        assert!(
            stxt.contains("[已完成·自动验收]"),
            "status 应标出自动验收：{stxt}"
        );
        let r = render_report(&st3, 100);
        assert!(r.contains("## 质量摘要"), "报告应有质量摘要段");
        assert!(r.contains("自动验收"), "报告应说明自动验收：{r}");
        assert!(r.contains("复核提示"), "证据持平应给复核提示");
        assert!(r.contains("（已完成·自动验收）"), "{r}");
        assert!(
            r.contains("完成方式：自动验收"),
            "报告应说明任务由自动验收完成：{r}"
        );
        // 人工 achieve 的报告不标 auto
        st2.tasks[0].status = "achieved".into();
        st2.lifecycle = L_ACHIEVED.into();
        let r2 = render_report(&st2, 100);
        assert!(
            r2.contains("人工确认完成") || r2.contains("—"),
            "人工收尾的报告不应标自动验收：{r2}"
        );
        assert!(!r2.contains("完成方式：自动验收"), "{r2}");
        assert!(!r2.contains("（已完成·自动验收）"), "{r2}");
        assert!(r2.contains("完成方式：人工确认完成"), "{r2}");
        // 4) 老 state（无 auto_achieved 字段）可反序列化
        let json = serde_json::to_string(&st2).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["tasks"][0]
            .as_object_mut()
            .unwrap()
            .remove("auto_achieved");
        let old: GoalState = serde_json::from_str(&v.to_string()).unwrap();
        assert!(!old.tasks[0].auto_achieved);
    }

    #[test]
    fn task_evidence_errors_rejects_duplicates_and_accepts_quality() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut t = task_with_criteria(2, 2);
        // 同一条证据复贴到 c1 和 c2：c2 重复报错
        let note = "src/goal.rs:276 evidence_quality 拒绝敷衍词，cargo test --release 通过 exit 0";
        t.evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: note.into(),
            auto: false,
        });
        t.evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: note.into(),
            auto: false,
        });
        let errs = task_evidence_errors(&t, dir);
        assert!(errs.iter().any(|e| e.contains("重复")), "{errs:?}");
        // 各自独立有效证据：通过
        let mut t2 = task_with_criteria(2, 2);
        t2.evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/goal.rs:276 evidence_quality 单测通过 exit 0".into(),
            auto: false,
        });
        t2.evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "实测 cargo test --release 输出 75 passed 0 failed".into(),
            auto: false,
        });
        assert!(
            task_evidence_errors(&t2, dir).is_empty(),
            "{:?}",
            task_evidence_errors(&t2, dir)
        );
        // 缺一条标准的有效证据：报错
        let mut t3 = task_with_criteria(2, 2);
        t3.evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/goal.rs:276 evidence_quality 单测通过 exit 0".into(),
            auto: false,
        });
        let errs3 = task_evidence_errors(&t3, dir);
        assert!(errs3.iter().any(|e| e.contains("c2")), "{errs3:?}");
    }

    #[test]
    fn evidence_gate_requires_real_anchor_and_unique() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut t = task_with_criteria(2, 2);
        // 无真实锚点的长句被拒
        assert!(
            validate_evidence_entry(&t, 1, "全部仔细检查和验证过并且没有发现问题", dir).is_err()
        );
        // 真实锚点：引用存在的文件
        assert!(
            validate_evidence_entry(
                &t,
                1,
                "src/goal.rs:276 evidence_quality 拒绝敷衍词，cargo test --release 通过 exit 0",
                dir
            )
            .is_ok()
        );
        // 写入后同句重复被拒（同 criterion 与跨 criterion）
        t.evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/goal.rs:276 evidence_quality 拒绝敷衍词，cargo test --release 通过 exit 0"
                .into(),
            auto: false,
        });
        assert!(
            validate_evidence_entry(
                &t,
                1,
                "src/goal.rs:276 evidence_quality 拒绝敷衍词，cargo test --release 通过 exit 0",
                dir
            )
            .is_err()
        );
        assert!(
            validate_evidence_entry(
                &t,
                2,
                "src/goal.rs:276 evidence_quality 拒绝敷衍词，cargo test --release 通过 exit 0",
                dir
            )
            .is_err()
        );
        // 标点/空白不同的近重复也拒
        assert!(
            validate_evidence_entry(
                &t,
                1,
                "src/goal.rs:276 evidence_quality 拒绝敷衍词 cargo test --release 通过 exit 0",
                dir
            )
            .is_err()
        );
        // 新内容且命令锚点被接受
        assert!(
            validate_evidence_entry(
                &t,
                2,
                "实测 cargo test --release 输出 74 passed 0 failed",
                dir
            )
            .is_ok()
        );
        // 命令/输出类锚点（无路径）也可接受
        let t2 = task_with_criteria(1, 2);
        assert!(
            validate_evidence_entry(
                &t2,
                1,
                "实测 cargo test --release 输出 74 passed 0 failed exit 0",
                dir
            )
            .is_ok()
        );
    }

    #[test]
    fn evidence_quality_requires_hard_anchor_and_rejects_deferred() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        // 正例 4 条：真文件:行号 / 命令+输出 / 反引号命令+passed / nc 命令+结果
        let good = [
            "src/goal.rs:344 新增 DEFERRED 词表并接入 evidence_quality",
            "cargo test 输出 141 passed 0 failed",
            "实测 `cargo build` exit 0，无 warning",
            "`goal verify` 输出 [PASS] 标准体检",
        ];
        for g in good {
            assert!(evidence_quality(g).is_ok(), "应接受：{g}");
        }
        // 反例 4 条：纯描述 / 只有数字 / 只有引号 / 只有冒号
        let bad = [
            "把所有功能都认真实现并且仔细检查过了，质量很高",
            "验证结果 123456 全部符合",
            "「一切正常」",
            "检查结果：良好",
        ];
        for b in bad {
            let e = evidence_quality(b);
            assert!(e.is_err(), "应拒绝：{b}");
            let m = e.unwrap_err();
            assert!(
                m.contains("可复核") || m.contains("太敷衍") || m.contains("太短"),
                "报错要说明怎么改：{m}"
            );
        }
        // 把验证推给未来的说法一律拒绝
        let deferred = [
            "src/goal.rs:344 稍后验证一下",
            "cargo test 下轮补输出",
            "src/goal.rs:344 待确认",
            "实现完成，应该没问题",
        ];
        for d in deferred {
            let m = evidence_quality(d).unwrap_err();
            assert!(m.contains("已经做完"), "应指出不能推给未来：{m}");
        }
        // `todo` 只按整词匹配：正常代码标识符（quorum_todos / todo 函数名）不能被误拒
        assert!(
            evidence_quality(
                "src/goal.rs:6420 quorum_todos 列不合格标准，cargo test 输出 148 passed"
            )
            .is_ok(),
            "quorum_todos 是代码标识符，不是推给未来"
        );
        assert!(
            evidence_quality("src/goal.rs:344 实现了 TODO 扫描器，cargo test 输出 3 passed")
                .is_err(),
            "裸 TODO 仍要按推给未来拒绝"
        );
        // 严格版锚点判定：纯数字/引号/冒号单独不算
        assert!(!note_has_real_anchor("版本 1.2.3 已经写进 Cargo.toml"));
        assert!(!note_has_real_anchor("「全部完成」"));
        assert!(!note_has_real_anchor("结论：良好"));
        assert!(note_has_real_anchor("src/goal.rs:344 新增词表"));
        assert!(note_has_real_anchor("`cargo test` 输出 141 passed"));
        // 写错行号的证据被拒（行号不存在 = 不可复核）
        let t = task_with_criteria(1, 2);
        let e =
            validate_evidence_entry(&t, 1, "src/goal.rs:999999 新增 criteria_quality 函数", dir);
        assert!(e.is_err(), "{e:?}");
        assert!(e.unwrap_err().contains("行不存在"));
        // 文件存在 + 行号存在 → 放行
        let total = std::fs::read_to_string(dir.join("src/goal.rs"))
            .unwrap()
            .lines()
            .count();
        assert!(total > 100);
        assert!(
            validate_evidence_entry(
                &t,
                1,
                &format!(
                    "src/goal.rs:{} 新增 criteria_quality 函数并能判定",
                    total - 1
                ),
                dir
            )
            .is_ok()
        );
    }

    #[test]
    fn structured_anchor_validates_file_and_line() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        // 文件不存在 → 具体报错
        let e = check_anchor_ref("src/no-such-file-xyz.rs", Some(3), dir).unwrap_err();
        assert!(e.contains("不存在"), "{e}");
        // 行号越界 → 具体报错
        let e = check_anchor_ref("src/goal.rs", Some(999_999), dir).unwrap_err();
        assert!(
            e.contains("第 999999 行不存在") && e.contains("只有"),
            "{e}"
        );
        // 正常行号 → 通过
        assert!(check_anchor_ref("src/goal.rs", Some(344), dir).is_ok());
        assert!(check_anchor_ref("src/goal.rs", None, dir).is_ok());
        // 从 note 开头拆出结构化锚点
        assert_eq!(
            split_anchor_ref("src/goal.rs:344 — 新增词表"),
            Some(("src/goal.rs".to_string(), Some(344)))
        );
        assert_eq!(split_anchor_ref("没有锚点的说明"), None);
    }

    #[test]
    fn evidence_reviewability_three_tiers() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        // 可定位：文件 + 行号真实存在
        let total = std::fs::read_to_string(dir.join("src/goal.rs"))
            .unwrap()
            .lines()
            .count();
        assert_eq!(
            evidence_reviewability(
                &format!("src/goal.rs:{} 新增可复核归因", total.saturating_sub(1)),
                dir
            ),
            Reviewability::Locatable
        );
        // 行号越界 → 不再算可定位，退到可复现/形式化
        assert_ne!(
            evidence_reviewability("src/goal.rs:999999 新增可复核归因", dir),
            Reviewability::Locatable
        );
        // 可复现：命令 + 输出片段
        assert_eq!(
            evidence_reviewability("实测 `cargo test` 输出 141 passed 0 failed", dir),
            Reviewability::Reproducible
        );
        // 形式化：只有描述（注意这种内容在 evidence_quality 阶段就该被拒，这里只测归因本身）
        assert_eq!(
            evidence_reviewability("仔细检查过所有分支，思路也没问题", dir),
            Reviewability::Formal
        );
        // 汇总：三档计数 + 形式化明细
        let mut st = state_with(task_with_criteria(2, 2));
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: format!("src/goal.rs:{} 新增函数", total.saturating_sub(1)),
            auto: false,
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "实测 `cargo test` 输出 141 passed 0 failed".into(),
            auto: false,
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 3,
            criterion: 2,
            note: "仔细检查过所有分支，思路也没问题".into(),
            auto: false,
        });
        let (loc, rep, form, list) = evidence_reviewability_stats(&st, dir);
        assert_eq!((loc, rep, form), (1, 1, 1));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].0, "T1");
        assert_eq!(list[0].1, 2);
        let line = reviewability_line(&st, dir);
        assert!(line.contains("可复核率：2/3 条可复核（66%）"), "{line}");
        assert!(line.contains("可定位 1、可复现 1、形式化 1"), "{line}");
        assert!(line.contains("T1#2"), "{line}");
        assert!(line.contains("重修建议"), "{line}");
        // 全部可复核时不留「形式化」字样
        st.tasks[0].evidence.pop();
        assert!(reviewability_line(&st, dir).contains("全部证据都可复核"));
    }

    #[test]
    fn quorum_matches_criteria_to_evidence() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let total = std::fs::read_to_string(dir.join("src/goal.rs"))
            .unwrap()
            .lines()
            .count();
        let anchor = |s: &str| format!("src/goal.rs:{} {s}", total.saturating_sub(1));
        let mut t = task_with_criteria(3, 2);
        t.criteria = vec![
            "criteria_audit 在 start 时拒绝不合格标准".into(),
            "review 产物新增标准证据对照表".into(),
            "achieve 遇到不对应证据时拒绝完成".into(),
        ];
        // ① 完全对应：证据讲的就是这条标准的要求
        t.evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: anchor(
                "criteria_audit 在 start 时拒绝不合格标准并列出 Txx#N，cargo test 输出 144 passed",
            ),
            auto: false,
        });
        // ② 张冠李戴：把属于 #1 的话挂在 #2 上
        t.evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: anchor(
                "criteria_audit 在 start 时拒绝不合格标准并列出 Txx#N，cargo test 输出 144 passed",
            ),
            auto: false,
        });
        // ③ 只覆盖一半：提到了对照表但没说清单/差异是什么，且没有锚点
        t.evidence.push(Evidence {
            ts: 3,
            criterion: 3,
            note: "achieve 这块改好了".into(),
            auto: false,
        });
        let vs = quorum_audit(&t, dir);
        assert_eq!(vs.len(), 3);
        assert_eq!(vs[0].verdict, Quorum::Corresponds, "{:?}", vs[0]);
        assert_eq!(vs[1].verdict, Quorum::NotCorresponds, "{:?}", vs[1]);
        assert_eq!(vs[2].verdict, Quorum::Partial, "{:?}", vs[2]);
        // 不对应时明确说缺什么
        assert!(!vs[1].missing.is_empty(), "{:?}", vs[1]);
        assert!(
            vs[1].missing.iter().any(|m| m.contains("别的事"))
                || vs[1].missing.iter().any(|m| m.contains("没有体现")),
            "应指出证据讲的是别的事：{:?}",
            vs[1].missing
        );
        // 摘要：逐条列出不对应/部分对应
        let sum = quorum_summary_line(&t, dir);
        assert!(sum.contains("1 条对应"), "{sum}");
        assert!(sum.contains("不对应"), "{sum}");
        assert!(sum.contains("#2"), "{sum}");
        // 待办明细：只列不合格的标准
        let todos = quorum_todos(&t, dir);
        assert_eq!(todos.len(), 2, "{todos:?}");
        assert!(
            todos[0].contains("T1#2") && todos[0].contains("不对应"),
            "{todos:?}"
        );
        // 补齐后全部对应
        t.evidence[1].note = anchor(
            "review 产物新增标准-证据对照表，逐条列质询结论与缺什么，cargo test 输出 144 passed",
        );
        t.evidence[2].note =
            anchor("achieve 遇到不对应证据返回 Err 并列出 T1#3，cargo test 输出 144 passed");
        let vs2 = quorum_audit(&t, dir);
        assert!(
            vs2.iter().all(|v| v.verdict == Quorum::Corresponds),
            "{vs2:?}"
        );
        assert!(quorum_todos(&t, dir).is_empty());
        assert!(quorum_summary_line(&t, dir).contains("全部「对应」"));
    }

    #[test]
    fn quorum_gate_blocks_and_allows() {
        // 门禁两条路径：证据与标准对不上 → 拒绝并点名是哪条标准；换成真对应证据 → 放行。
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut t = task_with_criteria(2, 2);
        t.criteria = vec![
            "quorum_verdict 对证据与标准做关键词比对，输出三档结论".into(),
            "review 产物新增标准-证据对照表，不对应的列待办".into(),
        ];
        // 质量/锚点都过关，但两条都在讲别的文件 → 质询不对应
        t.evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/goal.rs:341 evidence_quality 拒绝敷衍词，cargo test 输出 144 passed".into(),
            auto: false,
        });
        t.evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "src/goal.rs:344 evidence_quality 拒绝敷衍词，cargo test 输出 144 passed".into(),
            auto: false,
        });
        let err = quorum_gate(&t, dir, "achieve").unwrap_err();
        assert!(err.contains("质询"), "{err}");
        assert!(
            err.contains("T1#1") && err.contains("T1#2"),
            "要点名每条不合格标准：{err}"
        );
        assert!(err.contains("不对应") || err.contains("部分对应"), "{err}");
        assert!(err.contains("evidence --criterion N"), "要给出改法：{err}");
        assert!(quorum_gate(&t, dir, "finish").is_err());
        // 补上真正对应标准的证据后放行（对应判断要能认得证据讲的就是这条标准）
        t.evidence.push(Evidence {
            ts: 3,
            criterion: 1,
            note: "src/goal.rs:6307 quorum_verdict 用 quorum_terms 关键词比对证据与标准，输出对应/部分对应/不对应三档，cargo test 输出 144 passed".into(),
            auto: false,
        });
        t.evidence.push(Evidence {
            ts: 4,
            criterion: 2,
            note: "src/goal.rs:9287 render_review 生成 review 产物并新增标准-证据对照表，不对应的标准列待办，cargo test 输出 145 passed".into(),
            auto: false,
        });
        assert!(
            quorum_gate(&t, dir, "achieve").is_ok(),
            "{:?}",
            quorum_todos(&t, dir)
        );
        assert!(quorum_gate(&t, dir, "finish").is_ok());
    }

    #[test]
    fn quorum_gate_end_to_end_blocks_then_allows() {
        // 端到端：真正走 CLI 门禁——证据质量/锚点过关但内容与标准对不上 → finish 被质询拦下；
        // 补上对应标准的证据后同一条 finish 放行。
        let dir = std::env::temp_dir().join(format!("va-goal-quorum-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(dir.join("src"));
        std::fs::write(dir.join("src/aq.rs"), "// 构建脚本说明\n").unwrap();
        let v = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "plan",
                    "质询：用关键词比对把证据与标准做成可拦截的机制",
                    "--force"
                ])
            )
            .unwrap(),
            0
        );
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "task-add",
                    "--title",
                    "质询",
                    "--desc",
                    "用关键词比对把证据与标准做成可拦截的机制",
                    "--criteria",
                    "quorum_verdict 对证据与标准做关键词比对，输出对应/部分对应/不对应三档结论;;`review-<task>.md` 产物新增标准-证据对照表，不对应的标准列待办",
                    "--validate",
                    "true",
                    "--methodology",
                    "light",
                    "--kind",
                    "docs",
                    "--risk",
                    "low",
                ])
            )
            .unwrap(),
            0
        );
        assert_eq!(run(&dir, &v(&["start", "--turns", "10"])).unwrap(), 0);
        // 两条证据：质量/锚点（真文件:行号 + 命令输出）都过关，但讲的是别的事
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "evidence",
                    "--criterion",
                    "1",
                    "src/aq.rs:1 补了 license header 注释，`cargo test` 输出 3 passed",
                    "--criterion",
                    "2",
                    "src/aq.rs:1 调整了 release profile 缩进，`cargo test` 输出 3 passed",
                ])
            )
            .unwrap(),
            0
        );
        let err = run(&dir, &v(&["finish"])).unwrap_err();
        assert!(err.contains("质询"), "finish 必须被质询拦下：{err}");
        assert!(
            err.contains("T1#1") || err.contains("#1"),
            "要点名不对应的标准：{err}"
        );
        assert!(err.contains("evidence --criterion"), "要给出改法：{err}");
        // 换成真正对应两条标准的证据后，同一条 finish 放行
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "evidence",
                    "--criterion",
                    "1",
                    "src/aq.rs:1 quorum_verdict 用关键词比对证据与标准，输出对应/部分对应/不对应三档结论，`cargo test` 输出 3 passed",
                    "--criterion",
                    "2",
                    "src/aq.rs:1 review 产物 review-<task>.md 新增标准-证据对照表，不对应的标准列待办，`cargo test` 输出 3 passed",
                ])
            )
            .unwrap(),
            0
        );
        assert_eq!(run(&dir, &v(&["finish"])).unwrap(), 0);
        let st = load_state(&dir).unwrap();
        assert_eq!(st.lifecycle, L_ACHIEVED, "补齐对应证据后应达成");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn review_product_carries_quorum_table_and_todos() {
        // review 产物：标准-证据对照表逐条一行 + 文件顶部待办 + needs-change 结论写进文件。
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut t = task_with_criteria(2, 2);
        t.criteria = vec![
            "quorum_verdict 用关键词比对证据与标准，输出三档结论".into(),
            "review 产物新增标准-证据对照表，不对应的标准列待办".into(),
        ];
        t.evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/goal.rs:6307 quorum_verdict 用关键词比对证据与标准，输出对应/部分对应/不对应三档结论，cargo test 输出 145 passed".into(),
            auto: false,
        });
        // 张冠李戴：c2 挂的是完全另一件事（关键词一个都对不上 → 不对应）
        t.evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "src/goal.rs:341 调整了 license 头注释，cargo test 输出 145 passed".into(),
            auto: false,
        });
        let st = state_with(t.clone());
        let text = render_review(
            &st,
            &t,
            dir,
            "needs-change：对照表里 #2 还是不对应",
            1_700_000_000,
        );
        assert!(
            text.contains("本次结论是 **needs-change（需要改）**"),
            "needs-change 结论要写进文件：{text}"
        );
        // 待办在文件顶部（结论之后、对照表之前）
        let todo_pos = text
            .find("## 质询待办（先补这些再交付）")
            .expect("要有质询待办段");
        let table_pos = text
            .find("## 标准-证据对照表（质询结论）")
            .expect("要有对照表段");
        assert!(todo_pos < table_pos, "待办段要排在对照表之前");
        assert!(text[todo_pos..table_pos].contains("T1#2"), "{text}");
        // 对照表：表头 + 每条标准一行（含质询结论与证据摘要）
        assert!(text.contains("| # | 验收标准 | 质询结论 | 对应证据摘要 |"));
        assert!(text.contains("| 1 |") && text.contains("| 2 |"), "{text}");
        assert!(
            text.contains("| 对应 |") || text.contains("| 对应"),
            "{text}"
        );
        assert!(text.contains("| 不对应 |"), "{text}");
        assert!(
            text.contains("quorum_verdict 用关键词比对证据与标准"),
            "{text}"
        );
        // 全部对应时不留待办段
        let mut t2 = t.clone();
        t2.evidence[1].note = "src/goal.rs:9287 review 产物新增标准-证据对照表，不对应的标准列待办，cargo test 输出 145 passed".into();
        let st2 = state_with(t2.clone());
        let text2 = render_review(&st2, &t2, dir, "approve：两条标准都对上了", 1_700_000_000);
        assert!(!text2.contains("## 质询待办"), "{text2}");
        assert!(text2.contains("审查结论：approve：两条标准都对上了"));
    }

    #[test]
    fn criteria_quality_rejects_undecidable_standards() {
        // 合格：有数字阈值 / 文件:行号 / 命令与输出 / 引号里的具体行为
        let good = [
            "status 输出新增「标准体检」一行，含不合格条数与命中任务 ID",
            "src/goal.rs:344 evidence_quality 对 4 类敷衍写法返回 Err",
            "cargo test 里 criteria_quality_rejects_undecidable_standards 用例通过",
            "任务 T1 的 3 条标准全部通过 criteria_quality 校验",
            "报告「验收自检」段出现 criteria 体检行，且与 status 措辞一致",
            "start 时若有 1 条不合格标准则退出码为 1 并列出 Txx#N",
        ];
        for c in good {
            assert!(criteria_quality(c).is_ok(), "应通过：{c}");
        }
        // 不合格：万能词拼成 / 无可验证物 / 太短
        let bad = [
            "功能完成且正常可用",
            "实现完成，测试通过",
            "优化得更好，体验更佳",
            "代码干净，没有遗留问题",
            "把功能做好",
            "ok",
        ];
        for c in bad {
            let e = criteria_quality(c);
            assert!(e.is_err(), "应拒绝：{c}");
            let msg = e.unwrap_err();
            assert!(
                msg.contains("可判定") || msg.contains("可验证") || msg.contains("太短"),
                "报错要给出修法：{msg}"
            );
        }
        // 标准体检汇总与 start 门禁共用一个函数：命中数与命中 ID 都要可读
        let mut st = state_with(task_with_criteria(1, 2));
        st.tasks[0].criteria = vec![
            "报告「验收自检」段出现体检行，含 1 条不合格示例".into(),
            "功能正常可用".into(),
        ];
        let audit = criteria_audit(&st);
        assert_eq!(audit.len(), 1, "{audit:?}");
        assert_eq!(audit[0].0, "T1");
        assert_eq!(audit[0].1, 2);
        let line = criteria_audit_line(&st);
        assert!(line.contains("T1#2"), "{line}");
        assert!(line.contains("不合格"), "{line}");
        // 全部合格时明确给出「全部可判定」
        st.tasks[0].criteria = vec!["cargo test 输出 3 passed 覆盖两条路径".into()];
        assert!(criteria_audit(&st).is_empty());
        assert!(criteria_audit_line(&st).contains("全部可判定"));
    }

    #[test]
    fn evidence_quality_rejects_perfunctory() {
        assert!(evidence_quality("done").is_err());
        assert!(evidence_quality("ok").is_err());
        assert!(evidence_quality("完成").is_err());
        assert!(evidence_quality("通过").is_err());
        assert!(evidence_quality("  Done!  ").is_err());
        assert!(evidence_quality("太短").is_err());
        assert!(evidence_quality("cargo test --release 22 passed").is_ok());
        assert!(evidence_quality("src/tui.rs:186 单链合并，实测树形视图 10 行").is_ok());
    }

    #[test]
    fn delivery_dedup_and_backoff() {
        let mut st = state_with(task_with_criteria(1, 2));
        let d = delivery_digest("same prompt");
        assert!(delivery_allowed(&st, "nudge", &d, 1000), "首次应允许");
        record_delivery(&mut st, "nudge", &d, 1000);
        assert!(
            !delivery_allowed(&st, "nudge", &d, 1000 + DELIVERY_DEDUP_SECS - 1),
            "窗口内同 digest 应去重"
        );
        assert!(
            delivery_allowed(&st, "nudge", &d, 1000 + DELIVERY_DEDUP_SECS),
            "窗口过期后恢复"
        );
        // 不同 kind 或不同 digest 互不影响
        assert!(delivery_allowed(&st, "rotate", &d, 1000));
        let other = delivery_digest("another prompt");
        assert!(delivery_allowed(&st, "nudge", &other, 1000));
        // 不同内容不与旧记录混淆
        assert_ne!(d, other);
        // 保留上限
        for i in 0..100 {
            record_delivery(
                &mut st,
                "nudge",
                &delivery_digest(&format!("p{i}")),
                2000 + i,
            );
        }
        assert_eq!(st.recent_deliveries.len(), MAX_DELIVERIES);
        assert_eq!(
            st.recent_deliveries.last().unwrap().digest,
            delivery_digest("p99")
        );
        // nudge 退避增量：0 轮不额外等；每 3 轮加一份，封顶 2 份
        assert_eq!(nudge_backoff_extra_secs(0), 0);
        assert_eq!(nudge_backoff_extra_secs(2), 0);
        assert_eq!(nudge_backoff_extra_secs(3), NUDGE_BACKOFF_BASE_SECS);
        assert_eq!(nudge_backoff_extra_secs(9), NUDGE_BACKOFF_BASE_SECS * 2);
        assert_eq!(nudge_backoff_extra_secs(100), NUDGE_BACKOFF_BASE_SECS * 2);
        // 持久化字段：JSON 往返保留 recent_deliveries，老 state（无该字段）能反序列化为空
        let json = serde_json::to_string(&st).unwrap();
        let back: GoalState = serde_json::from_str(&json).unwrap();
        assert_eq!(back.recent_deliveries.len(), MAX_DELIVERIES);
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v.as_object_mut().unwrap().remove("recent_deliveries");
        let old: GoalState = serde_json::from_str(&v.to_string()).unwrap();
        assert!(
            old.recent_deliveries.is_empty(),
            "老 state 无 recent_deliveries 应默认空"
        );
    }

    #[test]
    fn rotate_handoff_and_fresh_script() {
        let mut st = state_with(task_with_criteria(3, 2));
        st.mission = "把交接做对".into();
        st.tasks[0].title = "实现交接".into();
        st.tasks[0].description = "写 handoff.md".into();
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/goal.rs:740 已写 handoff，cargo test 40 passed".into(),
            auto: false,
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "实测 rotate 后新会话无 --continue".into(),
            auto: false,
        });
        // 渲染：必须包含目标/当前任务/验收标准/证据/下一步/交接标记
        let h = render_handoff(&st, 1000);
        assert!(h.contains("交接记录"), "{}", h);
        assert!(h.contains("把交接做对"));
        assert!(h.contains("T1 — 实现交接"));
        assert!(h.contains("标准1") && h.contains("标准2") && h.contains("标准3"));
        assert!(h.contains("[x] #1") && h.contains("[x] #2") && h.contains("[ ] #3"));
        assert!(h.contains("src/goal.rs:740 已写 handoff"));
        assert!(h.contains("缺的证据：1 条"));
        assert!(h.contains("handoff.md"));
        // rotate 后 handoff_pending=true 时续跑提示要求先读 handoff.md 且含交接内容
        st.handoff_pending = true;
        let p = continuation_prompt(&st, 1000);
        assert!(p.contains("【先读交接记录】"), "{}", p);
        assert!(p.contains("handoff.md"));
        // 续跑提示必须保留原始目标文本（"把交接做对"），而不是只给交接文件的路径
        assert!(p.contains("把交接做对"), "{}", p);
        // 没有 pending 时不再提先读交接
        st.handoff_pending = false;
        let p2 = continuation_prompt(&st, 1000);
        assert!(!p2.contains("【先读交接记录】"));
        // 进展清零 handoff_pending
        st.handoff_pending = true;
        mark_progress(&mut st);
        assert!(!st.handoff_pending, "mark_progress 应清除 handoff_pending");
        // fresh 重建的启动脚本不应带 --continue / --resume，且带 --va-fresh 防止 render_script 自动补
        let cfg = crate::config::Config::default();
        let rec_args = vec![
            "--continue".to_string(),
            "-c".to_string(),
            "--resume".to_string(),
            "--dangerously-skip-permissions".to_string(),
        ];
        let args_fresh = fresh_rebuild_args(&rec_args);
        let script_fresh = crate::launch::render_script(
            &cfg,
            "va-x-1",
            "/tmp/va-x",
            "fake",
            "/bin/true",
            &args_fresh,
        );
        assert!(
            !script_fresh.contains("--continue"),
            "fresh 脚本不应带 --continue：{script_fresh}"
        );
        assert!(!script_fresh.contains("--resume"));
        assert!(script_fresh.contains("--dangerously-skip-permissions"));
        assert!(
            !script_fresh.contains("--va-fresh"),
            "--va-fresh 是内部标记，不能传给启动器"
        );
        // 普通脚本（无 --va-fresh）在目录有历史时会自动加 --continue——证明 fresh 标记确实生效
        assert!(script_fresh.contains("/bin/true"));
    }

    fn task_with_phases(names: &[&str]) -> Task {
        Task {
            id: "T1".into(),
            title: "t".into(),
            criteria: vec!["c1".into(), "c2".into()],
            validate: "true".into(),
            status: "active".into(),
            phases: names
                .iter()
                .enumerate()
                .map(|(i, n)| Phase {
                    name: n.to_string(),
                    status: if i == 0 {
                        "active".into()
                    } else {
                        "pending".into()
                    },
                    ..Default::default()
                })
                .collect(),
            methodology: "standard".into(),
            ..Default::default()
        }
    }

    #[test]
    fn phase_state_machine() {
        let mut t =
            task_with_phases(&["research", "plan", "implement", "review", "verify", "retro"]);
        // 初始：research active
        assert_eq!(current_phase_index(&t), Some(0));
        assert!(!phases_done(&t));
        assert_eq!(
            render_phases_line(&t),
            "▶research → ·plan → ·implement → ·review → ·verify → ·retro"
        );
        // 依次通过
        assert_eq!(
            phase_advance(&mut t, "读了 src/", 1).as_deref(),
            Some("plan")
        );
        assert_eq!(t.phases[0].status, "passed");
        assert_eq!(t.phases[0].note, "读了 src/");
        assert_eq!(t.phases[1].status, "active");
        for _ in 0..4 {
            assert!(phase_advance(&mut t, "ok note 123", 2).is_some());
        }
        assert_eq!(
            current_phase_index(&t),
            Some(5),
            "最后一个阶段 retro active"
        );
        assert!(!phases_done(&t), "还有 retro 没完成");
        assert_eq!(phase_advance(&mut t, "复盘", 3), None);
        assert!(phases_done(&t), "全部阶段完成");
        // skip：写理由后跳过当前阶段
        let mut t2 = task_with_phases(&["research", "plan", "implement"]);
        let n = phase_skip(&mut t2, "无研究需要", 1).unwrap();
        assert_eq!(n.as_deref(), Some("plan"));
        assert_eq!(t2.phases[0].status, "skipped");
        assert!(t2.phases[0].satisfied());
        // note 写当前阶段
        let name = phase_note(&mut t2, "先改 A 再改 B", 2).unwrap();
        assert_eq!(name, "plan");
        assert_eq!(t2.phases[1].note, "先改 A 再改 B");
        // 无阶段老任务：done 恒为 true，不阻断 achieve
        let old = Task {
            id: "T9".into(),
            ..Default::default()
        };
        assert!(phases_done(&old));
        assert_eq!(current_phase_index(&old), None);
        // 激活首个 pending（幂等）
        let mut t3 = task_with_phases(&["a", "b"]);
        t3.phases[0].status = "pending".into();
        phases_activate_first(&mut t3, 5);
        assert_eq!(t3.phases[0].status, "active");
        phases_activate_first(&mut t3, 6);
        assert_eq!(t3.phases[0].status, "active");
    }

    #[test]
    fn methodology_template_basic() {
        assert!(methodology_names().contains(&"standard"));
        assert_eq!(
            methodology_phases("standard").unwrap(),
            vec!["research", "plan", "implement", "review", "verify", "retro"]
        );
        assert!(methodology_phases("nope").is_none());
        for p in ["research", "plan", "implement", "review", "verify", "retro"] {
            assert!(!phase_requirement(p).is_empty());
        }
        assert!(!phase_requirement("unknown-phase").is_empty());
        // T2：内置方法论模板齐全且各有具体阶段要求
        assert_eq!(
            methodology_phases("tdd").unwrap(),
            vec!["red", "green", "refactor", "review"]
        );
        assert_eq!(
            methodology_phases("debug").unwrap(),
            vec!["reproduce", "hypothesis", "fix", "regression", "verify"]
        );
        assert_eq!(
            methodology_phases("refactor").unwrap(),
            vec!["baseline", "step", "verify"]
        );
        assert_eq!(
            methodology_phases("review").unwrap(),
            vec!["checklist", "findings", "fix", "verify"]
        );
        assert_eq!(
            methodology_phases("light").unwrap(),
            vec!["implement", "verify"]
        );
        for n in methodology_names() {
            assert!(!methodology_desc(n).is_empty(), "方法论 {n} 缺简介");
            for ph in methodology_phases(n).unwrap() {
                let r = phase_requirement(ph);
                assert!(
                    !r.contains("完成本阶段工作并给出可复核的结果"),
                    "阶段 {ph} 应有专属要求：{r}"
                );
            }
        }
        // 未知方法论 desc 为空
        assert!(methodology_desc("nope").is_empty());
        // TDD 提示按当前阶段注入：red 阶段要求先写失败测试
        let mut st = state_with(task_with_phases(&["red", "green", "refactor", "review"]));
        st.tasks[0].methodology = "tdd".into();
        let p = continuation_prompt(&st, 1000);
        assert!(p.contains("【当前阶段 1/4：red】"), "{}", p);
        assert!(p.contains("测试先行（RED）"));
        assert!(p.contains("看到红色输出"));
        // 推到 green 后提示切换为 GREEN 要求
        phase_advance(&mut st.tasks[0], "red 输出已记录", 1);
        let p2 = continuation_prompt(&st, 1000);
        assert!(p2.contains("【当前阶段 2/4：green】"));
        assert!(p2.contains("最小实现"));
        // debug 模板提示根因导向
        let mut st2 = state_with(task_with_phases(&[
            "reproduce",
            "hypothesis",
            "fix",
            "regression",
            "verify",
        ]));
        st2.tasks[0].methodology = "debug".into();
        let p3 = continuation_prompt(&st2, 1000);
        assert!(p3.contains("【当前阶段 1/5：reproduce】"));
        assert!(p3.contains("最小可复现"));
    }

    #[test]
    fn phase_gate_blocks_achieve_and_prompt_shows_phase() {
        let mut st = state_with(task_with_phases(&["research", "plan"]));
        st.cursor = "T1".into();
        // 阶段未走完：提示顶部带当前阶段与要求
        let p = continuation_prompt(&st, 1000);
        assert!(p.contains("【当前阶段 1/2：research】"), "{}", p);
        assert!(p.contains("调研现状"));
        assert!(p.contains("▶research → ·plan"));
        assert!(p.contains("goal phase next"));
        // 证据齐了但阶段没走完 → task_achieved 仍 true（阶段检查在 cmd_achieve 门控），
        // 但 phases_done=false 表示门控会拒绝
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/x.rs:1 实际改动".into(),
            auto: false,
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "src/x.rs:2 实测输出".into(),
            auto: false,
        });
        assert!(!phases_done(&st.tasks[0]));
        assert!(task_achieved(&mut st, 0));
        // 阶段全部通过后才放行
        let mut st2 = state_with(task_with_phases(&["research", "plan"]));
        st2.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/x.rs:1 实际改动".into(),
            auto: false,
        });
        st2.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "src/x.rs:2 实测输出".into(),
            auto: false,
        });
        let t = &mut st2.tasks[0];
        phase_advance(t, "r", 1);
        phase_advance(t, "p", 2);
        assert!(phases_done(t));
    }

    #[test]
    fn risk_kind_gate_tiers() {
        let mk = |kind: &str, risk: &str| Task {
            id: "T1".into(),
            kind: kind.into(),
            risk: risk.into(),
            ..Default::default()
        };
        // strict：high risk 或 fix/security
        assert_eq!(gate_for(&mk("feat", "high")), GateTier::Strict);
        assert_eq!(
            gate_for(&mk("fix", "low")),
            GateTier::Strict,
            "fix 即使 low 也 strict"
        );
        assert_eq!(gate_for(&mk("security", "medium")), GateTier::Strict);
        // light：low risk 或 docs/chore（非 fix）
        assert_eq!(gate_for(&mk("docs", "medium")), GateTier::Light);
        assert_eq!(
            gate_for(&mk("chore", "high")),
            GateTier::Strict,
            "high 覆盖 chore"
        );
        assert_eq!(gate_for(&mk("feat", "low")), GateTier::Light);
        // standard：默认
        assert_eq!(gate_for(&mk("feat", "medium")), GateTier::Standard);
        assert_eq!(gate_for(&mk("refactor", "medium")), GateTier::Standard);
        // 空值默认 feat/medium → standard
        assert_eq!(gate_for(&mk("", "")), GateTier::Standard);
        // validate 轮数默认值随 gate
        assert_eq!(mk("feat", "high").min_validate_rounds_eff(), 3);
        assert_eq!(mk("feat", "medium").min_validate_rounds_eff(), 2);
        assert_eq!(mk("docs", "low").min_validate_rounds_eff(), 1);
        // 显式 --min-validate-rounds 覆盖默认
        let mut explicit = mk("feat", "low");
        explicit.min_validate_rounds = 2;
        assert_eq!(explicit.min_validate_rounds_eff(), 2);
        // 阶段可跳过策略
        assert!(!GateTier::Strict.may_skip_phase("research"));
        assert!(!GateTier::Strict.may_skip_phase("review"));
        assert!(GateTier::Standard.may_skip_phase("research"));
        assert!(!GateTier::Standard.may_skip_phase("review"));
        assert!(GateTier::Light.may_skip_phase("review"));
        assert!(!GateTier::Light.may_skip_phase("verify"));
        // strict：任何 skipped 都不允许 achieve；regression 必须 passed
        let mut st = state_with(Task {
            id: "T1".into(),
            title: "t".into(),
            criteria: vec!["c1".into()],
            validate: "true".into(),
            status: "active".into(),
            kind: "fix".into(),
            risk: "low".into(),
            phases: vec![
                Phase {
                    name: "reproduce".into(),
                    status: "passed".into(),
                    ..Default::default()
                },
                Phase {
                    name: "regression".into(),
                    status: "skipped".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/a.rs:1 修复并加回归测试".into(),
            auto: false,
        });
        assert!(
            !task_achieved(&mut st, 0),
            "strict 下 skipped 阶段不能 achieve"
        );
        st.tasks[0].phases[1].status = "passed".into();
        assert!(task_achieved(&mut st, 0));
        // standard 下 skipped review 不阻断 achieve
        let mut st2 = state_with(Task {
            id: "T1".into(),
            title: "t".into(),
            criteria: vec!["c1".into()],
            validate: "true".into(),
            status: "active".into(),
            kind: "feat".into(),
            risk: "medium".into(),
            phases: vec![
                Phase {
                    name: "research".into(),
                    status: "skipped".into(),
                    ..Default::default()
                },
                Phase {
                    name: "review".into(),
                    status: "passed".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        st2.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/a.rs:1 实现并加测试".into(),
            auto: false,
        });
        assert!(task_achieved(&mut st2, 0));
        // continuation prompt 按 gate 变化
        let p_light = continuation_prompt(&state_with(mk("docs", "low")), 1000);
        assert!(p_light.contains("gate=light"), "{}", p_light);
        assert!(p_light.contains("门槛 1 轮"));
        let p_strict = continuation_prompt(&state_with(mk("fix", "high")), 1000);
        assert!(p_strict.contains("gate=strict"));
        assert!(p_strict.contains("门槛 3 轮"));
        assert!(p_strict.contains("回归测试"));
        // 老 state（无 kind/risk 字段）反序列化 → 默认 feat/medium → standard
        let st3 = state_with(mk("feat", "medium"));
        let json = serde_json::to_string(&st3).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["tasks"][0].as_object_mut().unwrap().remove("kind");
        v["tasks"][0].as_object_mut().unwrap().remove("risk");
        let old: GoalState = serde_json::from_str(&v.to_string()).unwrap();
        assert_eq!(gate_for(&old.tasks[0]), GateTier::Standard);
    }

    #[test]
    fn review_retro_and_handoff_integration() {
        let mut st = state_with(Task {
            id: "T1".into(),
            title: "实现阶段门控".into(),
            criteria: vec!["c1".into(), "c2".into()],
            validate: "cargo test".into(),
            status: "active".into(),
            methodology: "tdd".into(),
            kind: "fix".into(),
            risk: "high".into(),
            phases: vec![
                Phase {
                    name: "red".into(),
                    status: "passed".into(),
                    note: "失败输出：assert left!=right".into(),
                    ts: 1,
                },
                Phase {
                    name: "green".into(),
                    status: "passed".into(),
                    note: String::new(),
                    ts: 2,
                },
                Phase {
                    name: "review".into(),
                    status: "active".into(),
                    note: String::new(),
                    ts: 3,
                },
            ],
            ..Default::default()
        });
        st.mission = "把门控做对".into();
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/goal.rs:1 red 测试先失败".into(),
            auto: false,
        });
        st.history.push(HistoryEntry {
            ts: 1,
            event: "validate-failed".into(),
            note: "T1".into(),
        });
        st.history.push(HistoryEntry {
            ts: 2,
            event: "rotate".into(),
            note: "rotate session va-x".into(),
        });
        // review 渲染：含 git 摘要、审查清单、方法论/分级、验收标准与证据
        let dir = std::path::Path::new("/nonexistent-dir-for-unit-test");
        let rv = render_review(&st, &st.tasks[0], dir, "approve：查了边界与回归", 100);
        assert!(rv.contains("# 审查记录：T1 实现阶段门控"), "{}", rv);
        assert!(rv.contains("审查结论：approve：查了边界与回归"));
        assert!(rv.contains("改动摘要（git）"));
        assert!(rv.contains("审查清单"));
        assert!(
            rv.contains("正确性")
                && rv.contains("边界与错误处理")
                && rv.contains("回归")
                && rv.contains("测试覆盖")
                && rv.contains("证据对应")
        );
        assert!(
            rv.contains(
                "这是一个缺陷修复（fix）任务，风险等级为「高（high）」，因此门控等级是严格（strict）："
            ),
            "{rv}"
        );
        assert!(
            rv.contains(
                "任务采用的方法是测试先行（tdd）：红→绿→重构→审查：测试先行，先看到失败再实现。"
            ),
            "{rv}"
        );
        assert!(
            rv.contains("当前进行到「审查」阶段（review，第 3/3 个）"),
            "{rv}"
        );
        assert!(rv.contains("[x] #1 c1") && rv.contains("[ ] #2 c2"));
        // 审查记录也给出文档产物位置：过程性产物留会话目录，结论进仓库归 docs/ops（fix 类）
        assert!(rv.contains("## 文档产物位置"), "{rv}");
        assert!(
            rv.contains("docs/ops/") && rv.contains("docs/README.md"),
            "{rv}"
        );
        assert!(rv.contains(".vibe-anchor/goal/sessions"), "{rv}");
        // review 无 note 时列待填
        let rv2 = render_review(&st, &st.tasks[0], dir, "", 100);
        assert!(rv2.contains("（待填：approve / needs-change + 说明）"));
        // retro 渲染：做了什么 / 卡在哪 / 下次如何避免 / 方法论是否有效 / 过程统计
        let rt = render_retro(&st, 200);
        assert!(rt.contains("# vibe-goal 复盘（retro）"), "{}", rt);
        assert!(rt.contains("## 做了什么"));
        assert!(rt.contains("## 卡在哪"));
        assert!(rt.contains("validate 失败过：T1"));
        assert!(rt.contains("上下文溢出触发 rotate"));
        assert!(rt.contains("## 下次如何避免"));
        assert!(rt.contains("validate 失败不要连着重跑"));
        assert!(rt.contains("## 方法论是否有效"));
        assert!(rt.contains("T1 用测试先行（tdd）（严格门控）"), "{}", rt);
        assert!(rt.contains("## 过程统计"));
        // 复盘同样给出文档产物位置（目标级归 docs/audits）
        assert!(rt.contains("## 文档产物位置"), "{rt}");
        assert!(rt.contains("docs/audits/"), "{rt}");
        assert!(rt.contains("- validate 失败：1"), "{rt}");
        // 目标达成自动写 retro 后的 report：有「方法论与阶段」段 + 复盘已记录
        st.tasks[0].status = "achieved".into();
        st.tasks[0].phases[2].status = "passed".into();
        st.lifecycle = L_ACHIEVED.into();
        st.history.push(HistoryEntry {
            ts: 3,
            event: "retro".into(),
            note: "retro.md".into(),
        });
        let rp = render_report(&st, 300);
        assert!(rp.contains("## 方法论与阶段"), "{}", rp);
        assert!(rp.contains(
            "| T1 实现阶段门控 | 缺陷修复/高 | 严格 | 测试先行（tdd） | ✓红 → ✓绿 → ✓审查 | 有 |"
        ), "{rp}");
        assert!(rp.contains("复盘（retro）：已记录"));
        // 收尾输出自带归档建议（T3：让 agent 不用再查约定就知道该放哪）
        assert!(
            rp.contains("## 文档产物位置") && rp.contains("docs/README.md"),
            "交付报告应给出文档产物位置与索引要求"
        );
        // 交付报告尾部给出归档建议路径
        assert!(rp.contains("## 文档产物位置"), "{rp}");
        assert!(
            rp.contains("docs/audits/") && rp.contains("docs/README.md"),
            "{rp}"
        );
        // 建议路径按任务类别：docs 类任务归 guides，fix 类归 ops
        let mut tk = task_with_criteria(2, 2);
        tk.kind = "docs".into();
        tk.title = "Document the thing".into();
        let sp = docs_suggested_path(&st, Some(&tk), 100);
        assert!(
            sp.starts_with("docs/guides/") && sp.ends_with(".md"),
            "{sp}"
        );
        assert!(
            sp.contains("-t1-document-the-thing"),
            "文件名应带任务 id 与 slug：{sp}"
        );
        tk.kind = "fix".into();
        assert!(docs_suggested_path(&st, Some(&tk), 100).starts_with("docs/ops/"));
        assert!(docs_suggested_path(&st, None, 100).starts_with("docs/audits/"));
        // handoff 带入方法论与阶段
        let h = render_handoff(&st, 300);
        assert!(
            h.contains("方法论/分级：tdd · kind=fix risk=high → gate=strict"),
            "{}",
            h
        );
        assert!(h.contains("阶段 1. red [passed] — 失败输出：assert left!=right"));
        assert!(h.contains("阶段 3. review [passed]"));
    }

    #[test]
    fn budget_token_tally_and_percent() {
        // usage_tokens：含 cache_read（大头不能漏）
        let u = serde_json::json!({
            "input_tokens": 100, "output_tokens": 50,
            "cache_creation_input_tokens": 200, "cache_read_input_tokens": 1000
        });
        assert_eq!(usage_tokens(&u), 1350);
        let u2 = serde_json::json!({"input_tokens": 10});
        assert_eq!(usage_tokens(&u2), 10);
        let u3 = serde_json::json!({});
        assert_eq!(usage_tokens(&u3), 0);
        // transcript 读取：混合行/缺字段/非 assistant/半行
        let dir = std::env::temp_dir().join(format!("va-goal-tally-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("t.jsonl");
        let content = concat!(
            "{\"type\":\"user\",\"message\":{\"content\":\"hi\"}}\n",
            "{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":2,\"cache_creation_input_tokens\":3,\"cache_read_input_tokens\":4}}}\n",
            "{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":5}}}\n",
            "{\"type\":\"assistant\",\"message\":{\"usage\":{}}}\n",
            "{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":99",
        );
        std::fs::write(&f, content).unwrap();
        let mut off = 0u64;
        // 第一遍：前 3 行完整读完（10 + 5 + 0），半行不消费
        let n1 = tally_new_tokens(&f, &mut off);
        assert_eq!(
            n1, 15,
            "完整行应计入 input+output+cache_creation+cache_read"
        );
        let first_sz = {
            let lines: Vec<&str> = content.lines().collect();
            // 3 个完整行 + 换行
            lines[0].len() + 1 + lines[1].len() + 1 + lines[2].len() + 1 + lines[3].len() + 1
        };
        assert_eq!(off as usize, first_sz, "半行不应被消费");
        // 第二遍：把半行补完整再读，计入 99
        let full = format!(
            "{}{{\"type\":\"assistant\",\"message\":{{\"usage\":{{\"input_tokens\":99}}}}}}\n",
            &content[..first_sz]
        );
        std::fs::write(&f, full).unwrap();
        let n2 = tally_new_tokens(&f, &mut off);
        assert_eq!(n2, 99);
        let _ = std::fs::remove_dir_all(&dir);
        // budget_pct：上限 0 视为不限(None)；正常算百分比
        let mut st = state_with(task_with_criteria(1, 2));
        st.budget = Budget {
            turns_used: 4,
            turns_max: 5,
            tokens_used: 50,
            tokens_max: 100,
            minutes_max: 10,
            started_at: 1000,
            ..Default::default()
        };
        assert_eq!(budget_pct(&st, 1000), (Some(80), Some(50), Some(0)));
        assert_eq!(
            budget_nearing_limit(&st, 1000),
            Some("turns"),
            "turns 80% 命中"
        );
        st.budget.turns_max = 0;
        assert_eq!(budget_pct(&st, 1000).0, None);
        assert_eq!(budget_nearing_limit(&st, 1000), None, "tokens 50% 不该告警");
        st.budget.tokens_used = 80;
        assert_eq!(budget_nearing_limit(&st, 1000), Some("tokens"));
        st.budget.tokens_used = 0;
        st.budget.tokens_max = 0;
        assert_eq!(budget_nearing_limit(&st, 1000), None, "无有限上限不告警");
        // continuation prompt 显示百分比与【预算将尽】
        st.budget = Budget {
            turns_used: 9,
            turns_max: 10,
            tokens_used: 900,
            tokens_max: 1000,
            minutes_max: 0,
            started_at: 0,
            ..Default::default()
        };
        let p = continuation_prompt(&st, 1000);
        assert!(p.contains("turns 9/10（已用 90%）"), "{}", p);
        assert!(p.contains("tokens 900/1000（已用 90%）"));
        assert!(p.contains("【预算将尽·turns】"), "{}", p);
        // render_status 也显示百分比与警告
        let s = render_status(&st, 1000);
        assert!(s.contains("轮次 9/10 90%"), "{}", s);
        assert!(s.contains("⚠ 预算将尽"));
    }

    #[test]
    fn tally_dedupes_by_message_id_and_tracks_context() {
        let dir = std::env::temp_dir().join(format!("va-goal-tally-dedup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("t.jsonl");
        // 同一条 message（id=m1）按 thinking / tool_use / text 拆成 3 条记录，usage 相同 →
        // 只应计一次；下一条 message（id=m2）正常计；无 id 的旧记录仍逐条计。
        let content = concat!(
            "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5,\"cache_creation_input_tokens\":20,\"cache_read_input_tokens\":100}}}\n",
            "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5,\"cache_creation_input_tokens\":20,\"cache_read_input_tokens\":100}}}\n",
            "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5,\"cache_creation_input_tokens\":20,\"cache_read_input_tokens\":100}}}\n",
            "{\"type\":\"assistant\",\"message\":{\"id\":\"m2\",\"usage\":{\"input_tokens\":3,\"output_tokens\":2,\"cache_read_input_tokens\":200}}}\n",
            "{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":7}}}\n",
        );
        std::fs::write(&f, content).unwrap();
        let mut off = 0u64;
        let mut last = String::new();
        let d = tally_new_tokens_ex(&f, &mut off, &mut last);
        assert_eq!(d.tokens, 135 + 205 + 7, "m1 只计一次 + m2 + 无 id 记录");
        assert_eq!(d.deduped, 2, "m1 的两条重复记录应被去重");
        // 往返数：去重后计入的 message 数 = m1 + m2 + 无 id 旧记录 各 1 次
        assert_eq!(d.model_calls, 3, "去重后的往返数");
        // 上下文累计 = 各往返上下文之和（m1 130 + m2 203 + 无 id 7）
        assert_eq!(d.context_sum, 130 + 203 + 7);
        // 工具调用数：这些记录都没有 content 块 → 0
        assert_eq!(d.tool_calls, 0);
        assert_eq!(last, "m2");
        // 上下文：最后一条带 usage 的记录（无 id 那条 input=7）→ 7；但如果最后一条没有上下文则保留上一条
        assert_eq!(d.context_tokens, 7);
        assert_eq!(
            context_tokens_of(&serde_json::json!({
                "input_tokens": 10, "output_tokens": 99, "cache_creation_input_tokens": 20, "cache_read_input_tokens": 100
            })),
            130,
            "上下文不含 output"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tally_dedupe_persists_across_incremental_reads() {
        let dir = std::env::temp_dir().join(format!("va-goal-tally-inc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("t.jsonl");
        let m1 = "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5,\"cache_read_input_tokens\":100}}}\n";
        let m2 = "{\"type\":\"assistant\",\"message\":{\"id\":\"m2\",\"usage\":{\"input_tokens\":1,\"cache_read_input_tokens\":300}}}\n";
        std::fs::write(&f, m1).unwrap();
        let mut off = 0u64;
        let mut last = String::new();
        let d1 = tally_new_tokens_ex(&f, &mut off, &mut last);
        assert_eq!(d1.tokens, 115);
        assert_eq!(d1.context_tokens, 110);
        // 第二次读取：同 message.id=m1 的后续内容块记录跨 offset 到达 → 不得重复计
        std::fs::write(&f, format!("{m1}{m1}")).unwrap();
        let d2 = tally_new_tokens_ex(&f, &mut off, &mut last);
        assert_eq!(d2.tokens, 0, "跨增量读取同 message.id 不应重复计");
        assert_eq!(d2.deduped, 1);
        assert_eq!(d2.model_calls, 0, "被去重的记录不是新往返");
        assert_eq!(d2.context_tokens, 0, "没有新消息时上下文不更新");
        // 再写 m2：正常计，上下文更新为该次请求的 input+cache_read
        std::fs::write(&f, format!("{m1}{m1}{m2}")).unwrap();
        let d3 = tally_new_tokens_ex(&f, &mut off, &mut last);
        assert_eq!(d3.tokens, 301);
        assert_eq!(d3.context_tokens, 301);
        assert_eq!(d3.model_calls, 1, "m2 是一次新往返");
        assert_eq!(d3.context_sum, 301);
        assert_eq!(last, "m2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 一条带 content 块的 assistant 记录（用于工具调用计数与往返归因）。
    fn assistant_line(id: &str, blocks: &str) -> String {
        format!(
            "{{\"type\":\"assistant\",\"message\":{{\"id\":\"{id}\",\"content\":[{blocks}],\"usage\":{{\"input_tokens\":10,\"cache_read_input_tokens\":90}}}}}}\n"
        )
    }

    #[test]
    fn tally_counts_tool_use_blocks_per_message() {
        let dir = std::env::temp_dir().join(format!("va-goal-tally-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("t.jsonl");
        // m1：一条消息里批量 3 个工具调用（thinking + 2 tool_use + text）
        // 同 message 后续内容块记录（同 id）里的 tool_use 不重复计
        // m3：文本消息，没有工具调用
        let content = concat!(
            "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"content\":[{\"type\":\"thinking\"},{\"type\":\"tool_use\",\"name\":\"Bash\"},{\"type\":\"tool_use\",\"name\":\"Read\"},{\"type\":\"text\"}],\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":90}}}\n",
            "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Grep\"}],\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":90}}}\n",
            "{\"type\":\"assistant\",\"message\":{\"id\":\"m3\",\"content\":[{\"type\":\"text\",\"text\":\"done\"}],\"usage\":{\"input_tokens\":5,\"cache_read_input_tokens\":0}}}\n",
        );
        std::fs::write(&f, content).unwrap();
        let mut off = 0u64;
        let mut last = String::new();
        let d = tally_new_tokens_ex(&f, &mut off, &mut last);
        assert_eq!(d.model_calls, 2, "m1 + m3 两次往返；重复块记录被去重");
        assert_eq!(d.deduped, 1);
        assert_eq!(d.tool_calls, 2, "只计 m1 首条记录里的 2 个 tool_use");
        assert_eq!(d.context_sum, 100 + 5);
        // content 为字符串或缺失 → 0
        assert_eq!(count_tool_use_blocks(None), 0);
        assert_eq!(
            count_tool_use_blocks(Some(&serde_json::json!("plain text"))),
            0
        );
        assert_eq!(
            count_tool_use_blocks(Some(&serde_json::json!([
                {"type": "tool_use"}, {"type": "text"}
            ]))),
            1
        );
        // 混合输入：assistant_line 辅助构造也应可解析
        let f2 = dir.join("t2.jsonl");
        std::fs::write(&f2, assistant_line("x", "{\"type\":\"tool_use\"}")).unwrap();
        let mut off2 = 0u64;
        let mut last2 = String::new();
        let d2 = tally_new_tokens_ex(&f2, &mut off2, &mut last2);
        assert_eq!((d2.model_calls, d2.tool_calls, d2.context_sum), (1, 1, 100));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tally_is_attributed_to_the_active_task_only() {
        let mut st = state_with(task_with_criteria(1, 1));
        let d = TallyDelta {
            model_calls: 3,
            tool_calls: 2,
            context_sum: 90_000,
            tokens: 300,
            ..Default::default()
        };
        attribute_tally_to_active_task(&mut st, &d);
        assert_eq!(st.tasks[0].model_calls, 3);
        assert_eq!(st.tasks[0].tool_calls, 2);
        assert_eq!(st.tasks[0].context_sum_tokens, 90_000);
        assert_eq!(avg_context_per_call(&st.tasks[0]), 30_000);
        // 完成任务并推进到下一个任务后，新增的往返记到新任务，旧任务数字不变
        let mut st2 = st.clone();
        st2.tasks[0].status = "achieved".into();
        st2.tasks.push(Task {
            id: "T2".into(),
            title: "t2".into(),
            status: "active".into(),
            ..Default::default()
        });
        st2.cursor = "T2".into();
        attribute_tally_to_active_task(&mut st2, &d);
        assert_eq!(st2.tasks[0].model_calls, 3, "旧任务不再增长");
        assert_eq!(st2.tasks[1].model_calls, 3, "新任务开始累计");
        // 空 delta 不写（避免无意义 +0）
        let before = st2.tasks[1].model_calls;
        attribute_tally_to_active_task(&mut st2, &TallyDelta::default());
        assert_eq!(st2.tasks[1].model_calls, before);
    }

    #[test]
    fn status_and_audit_render_token_attribution() {
        let mut st = state_with(task_with_criteria(1, 1));
        st.tasks[0].model_calls = 20;
        st.tasks[0].tool_calls = 10;
        st.tasks[0].context_sum_tokens = 1_800_000;
        st.budget.tokens_used = 1_900_000;
        let s = render_status(&st, 300);
        assert!(
            s.contains("往返：本 goal 共 20 次模型往返；工具调用 10 次；每往返工具 0.50 个；每往返平均上下文 90000 tokens"),
            "{s}"
        );
        assert!(
            s.contains("当前任务 T1：往返 20 次；工具调用 10 次；每往返平均上下文 90000 tokens"),
            "{s}"
        );
        let a = build_audit(&st, 300);
        assert_eq!(a.model_calls_total, 20);
        assert_eq!(a.tool_calls_total, 10);
        assert_eq!(a.avg_context_per_call, 90_000);
        assert!((a.tools_per_call - 0.5).abs() < 1e-9);
        let r = render_audit(&a);
        assert!(r.contains("token 归因：模型往返 20 次；工具调用 10 次；每往返工具 0.50 个；每往返平均上下文 90000 tokens"), "{r}");
        assert!(
            r.contains("往返 20 次；工具调用 10 次；每往返工具 0.50 个"),
            "{r}"
        );
        assert!(r.contains("把互不依赖的查证/编辑合并到同一轮"), "{r}");
        // 没有往返记录（旧 state）时不输出归因行，避免噪音
        let mut old = state_with(task_with_criteria(1, 1));
        old.tasks[0].model_calls = 0;
        let s2 = render_status(&old, 300);
        assert!(!s2.contains("往返：本 goal"), "{s2}");
        let a2 = build_audit(&old, 300);
        assert_eq!(a2.avg_context_per_call, 0);
        assert_eq!(a2.tools_per_call, 0.0);
    }

    #[test]
    fn insights_aggregate_call_attribution_and_suggest() {
        let dir = PathBuf::from("/tmp/goal-heavy");
        let mk = |calls: u64, tools: u64, ctx_sum: u64| {
            let mut st = state_with(task_with_criteria(1, 1));
            st.tasks[0].model_calls = calls;
            st.tasks[0].tool_calls = tools;
            st.tasks[0].context_sum_tokens = ctx_sum;
            st
        };
        let heavy = mk(10, 10, 10 * 200_000);
        let light = mk(10, 30, 10 * 40_000);
        let ins = build_insights(
            &[
                (dir.clone(), heavy),
                (PathBuf::from("/tmp/goal-light"), light),
            ],
            &[],
            300,
            5,
        );
        assert_eq!(ins.model_calls_total, 20);
        assert_eq!(ins.tool_calls_total, 40);
        assert!((ins.tools_per_call - 2.0).abs() < 1e-9);
        // 加权平均：(200k*10 + 40k*10) / 20 = 120k
        assert_eq!(ins.avg_context_per_call, 120_000);
        assert_eq!(ins.context_heavy_top[0].name, "goal-heavy");
        assert_eq!(ins.context_heavy_top[0].avg_context_per_call, 200_000);
        let r = render_insights(&ins);
        assert!(r.contains("token 归因：模型往返 20 次；工具调用 40 次；每往返工具 2.00 个；每往返平均上下文 120000 tokens"), "{r}");
        assert!(
            r.contains("每往返上下文最重") && r.contains("goal-heavy"),
            "{r}"
        );
        assert!(
            !r.contains("2. 上下文最重："),
            "200k 未超全机均值 120k 的 2 倍，不应触发最重建议: {r}"
        );
        // 最重的 goal 上下文达到全机均值 2 倍才提示：heavy 1 次 × 900k，其余 19 次 × 50k
        // → 全机均值 92.5k，900k ≥ 185k 触发
        let mut st = state_with(task_with_criteria(1, 1));
        st.tasks[0].model_calls = 1;
        st.tasks[0].tool_calls = 1;
        st.tasks[0].context_sum_tokens = 900_000;
        let st2 = mk(19, 19, 19 * 50_000);
        let ins2 = build_insights(
            &[(dir.clone(), st), (PathBuf::from("/tmp/goal-b"), st2)],
            &[],
            300,
            5,
        );
        assert_eq!(ins2.avg_context_per_call, 92_500);
        let r2 = render_insights(&ins2);
        assert!(r2.contains("每往返工具 1.00 个"), "{r2}");
        assert!(r2.contains("上下文最重：goal-heavy"), "{r2}");
        // 往返数不足 1.5/轮时给出「合并到同一轮」建议
        let mut slow = state_with(task_with_criteria(1, 1));
        slow.tasks[0].model_calls = 10;
        slow.tasks[0].tool_calls = 10; // 每往返 1.0 个
        let ins3 = build_insights(&[(dir, slow)], &[], 300, 5);
        let r3 = render_insights(&ins3);
        assert!(r3.contains("把互不依赖的查证/编辑合并到同一轮"), "{r3}");
    }

    #[test]
    fn hook_session_binding_blocks_other_tmux_session() {
        // 多会话同目录：只有绑定的 tmux 会话能驱动 goal
        assert!(
            !hook_session_matches("va-snapsnap-21a9741c", "va-snapsnap-1"),
            "旧大会话不能抢绑定"
        );
        assert!(hook_session_matches(
            "va-snapsnap-21a9741c",
            "va-snapsnap-21a9741c"
        ));
        // 旧 state（未绑定）/无 env（手动调用）放行
        assert!(hook_session_matches("", "va-snapsnap-1"));
        assert!(hook_session_matches("va-snapsnap-21a9741c", ""));
        // 同 tmux 会话内（重启/--resume/session_id 变化）仍算匹配；不同 tmux 拒绝
        assert!(hook_session_matches("va-x-1", "va-x-1"));
        assert!(!hook_session_matches("va-x-1", "va-x-2"));
        // 旧 state 反序列化：缺 bound_tmux_session 字段 → 空串（兼容）
        let v = serde_json::to_value(state_with(task_with_criteria(1, 2))).unwrap();
        let mut v2 = v.clone();
        v2.as_object_mut().unwrap().remove("bound_tmux_session");
        let old: GoalState = serde_json::from_value(v2).unwrap();
        assert_eq!(old.bound_tmux_session, "");
        assert!(hook_session_matches(&old.bound_tmux_session, "va-any-1"));
    }

    #[test]
    fn prompt_compacts_long_evidence_and_description() {
        let mut st = state_with(task_with_criteria(2, 2));
        st.tasks[0].description = "D".repeat(2000);
        for i in 0..20 {
            st.tasks[0].evidence.push(Evidence {
                ts: 100 + i,
                criterion: if i % 2 == 0 { 1 } else { 2 },
                note: format!("证据{i} ").repeat(500),
                auto: false,
            });
        }
        let p = continuation_prompt(&st, 1000);
        // 任务描述已截断到 600 字符以内（含省略号）
        assert!(
            p.contains(&format!("任务描述：{}…", "D".repeat(599))),
            "描述应截断为 599+…"
        );
        assert!(!p.contains(&"D".repeat(601)));
        // criterion 行不再贴证据全文，只标条数；已有证据按 criterion 汇总条数 + 截断摘要
        assert!(p.contains("（证据 10 条）"), "{p}");
        assert!(p.contains("已有证据（摘要）："), "{p}");
        assert!(p.contains("[c1] 10 条，最近："), "{p}");
        assert!(p.contains("[c2] 10 条，最近："), "{p}");
        assert!(p.contains('…'), "摘要应有省略号");
        // 超长证据不再让提示爆炸（完整版固定部分 ≤2900 字符；且每会话只注入一次，逐轮走 ≤1000 的紧凑版）
        let n = p.chars().count();
        assert!(n <= 2900, "提示过长：{n} 字符");
        // 关键信息（哪条未完成、validate 状态）不丢
        let mut st2 = st.clone();
        st2.tasks[0].evidence.clear();
        st2.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/a.rs:1 完成并 cargo test 通过".into(),
            auto: false,
        });
        let p2 = continuation_prompt(&st2, 1000);
        assert!(p2.contains("[x] #1"), "{p2}");
        assert!(p2.contains("[ ] #2"), "未完成标准必须可辨认：{p2}");
        assert!(p2.contains("validate"), "{p2}");
        // truncate_chars 边界
        assert_eq!(truncate_chars("abc", 3), "abc");
        assert_eq!(truncate_chars("abcd", 3), "ab…");
        assert_eq!(truncate_chars("中文中文中文", 4), "中文中…");
    }

    #[test]
    fn nudge_limit_parsing_and_transcript_sync_on_achieve() {
        // nudge 上限解析：默认 3，环境变量可覆盖，<=0 关闭保护
        assert_eq!(parse_max_nudges(None), MAX_NUDGES_DEFAULT);
        assert_eq!(parse_max_nudges(Some("5")), 5);
        assert_eq!(parse_max_nudges(Some("")), MAX_NUDGES_DEFAULT);
        assert_eq!(parse_max_nudges(Some("abc")), MAX_NUDGES_DEFAULT);
        assert_eq!(parse_max_nudges(Some("0")), 0);
        assert_eq!(parse_max_nudges(Some("-2")), 0);
        assert!(!nudge_limit_reached(0, 3));
        assert!(!nudge_limit_reached(2, 3));
        assert!(nudge_limit_reached(3, 3));
        assert!(!nudge_limit_reached(100, 0), "上限 0 关闭保护");
        // mark_progress 清零 nudge 计数
        let mut st = state_with(task_with_criteria(1, 2));
        st.nudge_no_progress_count = 3;
        mark_progress(&mut st);
        assert_eq!(st.nudge_no_progress_count, 0);
        // sync_transcript_tokens：无 hook 触发时也能盘点 transcript token 与上下文，且幂等
        let dir = std::env::temp_dir().join(format!("va-goal-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let tr = dir.join("t.jsonl");
        let m1 = "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5,\"cache_read_input_tokens\":100}}}\n";
        let m2 = "{\"type\":\"assistant\",\"message\":{\"id\":\"m2\",\"usage\":{\"input_tokens\":3,\"output_tokens\":7,\"cache_read_input_tokens\":20000}}}\n";
        std::fs::write(&tr, format!("{m1}{m1}{m2}")).unwrap();
        let mut st2 = state_with(task_with_criteria(1, 2));
        st2.transcript_path = tr.to_string_lossy().to_string();
        // 单轮直接 achieve 的 goal（turns_used=0）也应能看到真实 token
        assert_eq!(st2.budget.turns_used, 0);
        assert!(sync_transcript_tokens(&mut st2));
        assert_eq!(st2.budget.tokens_used, 115 + 20010);
        assert_eq!(st2.context_tokens, 20003);
        assert_eq!(st2.context_peak_tokens, 20003);
        assert_eq!(st2.deduped_records, 1);
        // 再调用不重复计
        assert!(!sync_transcript_tokens(&mut st2));
        assert_eq!(st2.budget.tokens_used, 115 + 20010);
        // 路径空/不存在不报错不改变
        let mut st3 = state_with(task_with_criteria(1, 2));
        st3.transcript_path = dir.join("missing.jsonl").to_string_lossy().to_string();
        assert!(!sync_transcript_tokens(&mut st3));
        assert_eq!(st3.budget.tokens_used, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_context_warning_and_rotate_blocked_hint() {
        // 纯函数：读 transcript 尾部最后一条 assistant usage 的上下文
        let dir = std::env::temp_dir().join(format!("va-ctx-warn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("t.jsonl");
        let l1 = "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5,\"cache_read_input_tokens\":100}}}\n";
        let l2 = "{\"type\":\"assistant\",\"message\":{\"id\":\"m2\",\"usage\":{\"input_tokens\":20,\"cache_creation_input_tokens\":30,\"cache_read_input_tokens\":49000,\"output_tokens\":9}}}\n";
        std::fs::write(&f, format!("{l1}{l2}")).unwrap();
        assert_eq!(current_context_from_transcript(&f), Some(49050));
        // 缺失/空文件返回 None
        assert_eq!(
            current_context_from_transcript(&dir.join("nope.jsonl")),
            None
        );
        std::fs::write(&f, "").unwrap();
        assert_eq!(current_context_from_transcript(&f), None);
        // start_context_warning：超阈值给 ⚠ 与建议；未超给当前值；None 空串
        let warn = start_context_warning(Some(500_000), 100_000);
        assert!(warn.contains("⚠ 上下文体检"), "{warn}");
        assert!(warn.contains("500000 tokens"), "{warn}");
        assert!(warn.contains("vibe-goal rotate"), "{warn}");
        let ok = start_context_warning(Some(12_000), 100_000);
        assert!(
            ok.contains("上下文体检") && ok.contains("12000 tokens") && !ok.contains("⚠"),
            "{ok}"
        );
        assert_eq!(start_context_warning(None, 100_000), "");
        // rotate 被拒文案：明确不要重试
        let err = "会话 va-x-1 有客户端连接或处于人工接管（attached=1 mode=hold），拒绝 rotate。被拒不要重试（每次重试都白烧一轮上下文）：先继续当前任务，等分离/交还自动后再 rotate。";
        assert!(err.contains("不要重试"), "{err}");
        // 完整版 prompt 的【上下文将满】段含「被拒不要重试」
        let mut st = state_with(task_with_criteria(2, 2));
        st.context_tokens = rotate_context_threshold();
        let full = continuation_prompt(&st, 1000);
        assert!(full.contains("【上下文将满】"), "{full}");
        assert!(full.contains("被拒") && full.contains("不要重试"), "{full}");
        let compact = compact_prompt(&st, 1000);
        assert!(
            compact.contains("被拒=有人连接/hold，不要重试"),
            "{compact}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finish_and_batch_evidence_end_to_end() {
        // 在临时 git 目录里走完整 goal 生命周期：plan → task-add → start →
        // 批量 evidence（多条 --criterion）→ finish（自动补阶段/自动生成 review/跑满 validate 轮数/achieve）
        let dir = std::env::temp_dir().join(format!("va-goal-finish-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let git = |args: &[&str]| {
            let _ = std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .output();
        };
        git(&["init", "-q", "."]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);
        let pre = std::env::temp_dir().join(format!("va-goal-finish-proj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pre);
        // 用独立子目录承接 state，避免修改上面 git 目录的文件指纹（a.txt 保持干净）
        std::fs::create_dir_all(pre.join(".vibe-anchor")).unwrap();
        let v = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "plan",
                    "实现 X：批量 evidence 与 cargo test 输出核对",
                    "--force"
                ])
            )
            .unwrap(),
            0
        );
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "task-add",
                    "--title",
                    "实现 X",
                    "--criteria",
                    "标准一：批量 evidence 一次写入 2 条证据;;标准二：src/a.txt:1 实测 `cargo test` 输出 3 passed",
                    "--validate",
                    "true",
                    "--methodology",
                    "standard",
                    "--kind",
                    "feat",
                    "--risk",
                    "low",
                ])
            )
            .unwrap(),
            0
        );
        assert_eq!(run(&dir, &v(&["start", "--turns", "10"])).unwrap(), 0);
        // 批量 evidence：一次调用两条 --criterion
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "evidence",
                    "--criterion",
                    "1",
                    "批量 evidence 一次写入 2 条证据：src/a.rs:1 实现，`cargo test` 输出 3 passed",
                    "--criterion",
                    "2",
                    "src/a.txt:1 实测 `cargo test` 输出 3 passed",
                ])
            )
            .unwrap(),
            0
        );
        let st = load_state(&dir).unwrap();
        assert_eq!(st.tasks[0].evidence.len(), 2, "两条证据一次写入");
        assert_eq!(st.tasks[0].evidence[0].criterion, 1);
        assert_eq!(st.tasks[0].evidence[1].criterion, 2);
        // 批量里含重复证据：整批拒绝（原子语义，不写任何一条）
        let dup = run(
            &dir,
            &v(&[
                "evidence",
                "--criterion",
                "1",
                "批量 evidence 一次写入 2 条证据：src/a.rs:1 实现，`cargo test` 输出 3 passed",
            ]),
        );
        assert!(dup.is_err(), "重复证据应被拒: {dup:?}");
        assert_eq!(load_state(&dir).unwrap().tasks[0].evidence.len(), 2);
        // finish：阶段未走完、validate 0/1 → 自动跑 validate、自动推进阶段（含 review 自动产物）、achieve
        assert_eq!(
            run(&dir, &v(&["finish", "--note", "approve：验收通过"])).unwrap(),
            0
        );
        let st = load_state(&dir).unwrap();
        assert_eq!(st.lifecycle, L_ACHIEVED, "finish 后 goal 应达成");
        assert!(
            st.tasks[0]
                .phases
                .iter()
                .all(|p| p.status_eff() == "passed"),
            "阶段应全部通过: {}",
            render_phases_line(&st.tasks[0])
        );
        assert!(st.tasks[0].validate_passes >= 1, "validate 应自动跑满轮数");
        assert!(
            goal_dir(&dir).join("review-T1.md").exists(),
            "review 产物应自动生成"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&pre);
    }

    #[test]
    fn phase_next_all_advances_and_respects_gates() {
        // 纯状态验证：phase next --all 走完所有阶段；verify 门控在 validate 未通过时拒绝
        let dir = std::env::temp_dir().join(format!("va-goal-phaseall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let v = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "plan",
                    "阶段推进：phase all 走完全部阶段 cargo test 输出 3 passed",
                    "--force"
                ])
            )
            .unwrap(),
            0
        );
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "task-add",
                    "--title",
                    "阶段推进 phase all",
                    "--criteria",
                    "c1：cargo test 输出 3 passed",
                    "--validate",
                    "true",
                    "--methodology",
                    "light",
                    "--kind",
                    "feat",
                    "--risk",
                    "low",
                ])
            )
            .unwrap(),
            0
        );
        assert_eq!(run(&dir, &v(&["start"])).unwrap(), 0);
        // light 模板：implement → verify；validate 未通过前 verify 应该被门控拦住
        let blocked = run(&dir, &v(&["phase", "next", "--all"]));
        assert!(
            blocked.is_err(),
            "verify 门控应拦住（validate 尚未通过）: {blocked:?}"
        );
        // 跑一次 validate（apply_validate_run 通过 true）后再 --all 应成功
        let mut st = load_state(&dir).unwrap();
        let idx = active_task_index(&st).unwrap();
        apply_validate_run(&mut st.tasks[idx], &dir, "true", 1);
        st.tasks[idx].validate_passes = 1;
        save_state(&dir, &st).unwrap();
        assert_eq!(run(&dir, &v(&["phase", "next", "--all"])).unwrap(), 0);
        let st = load_state(&dir).unwrap();
        assert!(
            phases_done(&st.tasks[0]),
            "全部阶段应通过: {}",
            render_phases_line(&st.tasks[0])
        );
        // 全部完成后再 --all 报错
        let again = run(&dir, &v(&["phase", "next", "--all"]));
        assert!(again.is_err(), "无可推进阶段应报错: {again:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 空备注时使用阶段要求作为备注
    #[test]
    fn slash_command_template_mentions_new_goal_commands() {
        for k in [
            "goal finish",
            "phase",
            "--all",
            "insights",
            "auto-compact",
            "批量",
            "<evidence criterion=",
        ] {
            assert!(SLASH_COMMAND.contains(k), "斜线命令模板缺少 `{k}`");
        }
    }

    #[test]
    fn prompts_guide_batch_finish_and_tag_evidence() {
        let st = state_with(task_with_criteria(2, 2));
        let cp = compact_prompt(&st, 1000);
        assert!(cp.contains("goal finish"), "{cp}");
        assert!(
            cp.contains("<evidence criterion="),
            "紧凑提示应引导标签证据：{cp}"
        );
        assert!(
            cp.contains("--criterion 2"),
            "紧凑提示应提示批量 evidence：{cp}"
        );
        assert!(cp.contains("goal achieve"), "{cp}");
        let full = continuation_prompt(&st, 1000);
        assert!(full.contains("goal finish"), "{full}");
        assert!(full.contains("phase next --all"), "{full}");
        assert!(full.contains("<evidence criterion="), "{full}");
        let h = help_text();
        assert!(h.contains("goal finish"), "help 应含 finish");
        assert!(h.contains("phase next --all"), "help 应含 phase next --all");
        assert!(h.contains("管理命令批量收尾"), "help 应说明第四层节流");
        let zh = include_str!("../README.zh-CN.md");
        assert!(
            zh.contains("管理命令批量收尾"),
            "中文 README 应含第四层说明"
        );
        assert!(zh.contains("goal finish"), "中文 README 应含 finish");
        let en = include_str!("../README.md");
        assert!(
            en.contains("Batched management commands"),
            "English README 应含第四层说明"
        );
        assert!(en.contains("goal finish"), "English README 应含 finish");
    }

    #[test]
    fn readmes_are_bilingual_and_cross_check() {
        let en = include_str!("../README.md");
        let zh = include_str!("../README.zh-CN.md");
        // 默认 README 是 English，首屏就带语言切换；中文版互相链接
        assert!(
            en.contains("[简体中文](README.zh-CN.md)"),
            "English README 应链接到中文版"
        );
        assert!(
            en.contains("Goal-driven autonomous execution for Claude Code"),
            "README.md 应为 English"
        );
        assert!(
            !en.contains("管理命令批量收尾"),
            "README.md 不应残留大段中文"
        );
        assert!(
            zh.contains("[English](README.md)"),
            "中文 README 应链接回 English"
        );
        assert!(
            zh.contains("为 Claude Code 提供目标驱动的持续执行能力"),
            "README.zh-CN.md 应为简体中文"
        );
        // 两份文件章节与关键命令对齐（English 片段, 中文片段）
        let pairs = [
            ("install.sh", "install.sh"),
            ("vibe-goal finish", "vibe-goal finish"),
            ("vibe-goal insights", "vibe-goal insights"),
            ("vibe-goal install", "vibe-goal install"),
            ("goal watchdog", "goal watchdog"),
            ("goal rotate", "goal rotate"),
            (
                "https://github.com/vibe-coding-labs/vibe-goal",
                "https://github.com/vibe-coding-labs/vibe-goal",
            ),
            ("vibe-anchor", "vibe-anchor"),
            // 开源协作文档：README 必须链到 CONTRIBUTING/SECURITY/CODE_OF_CONDUCT。
            ("CONTRIBUTING.md", "CONTRIBUTING.md"),
            ("SECURITY.md", "SECURITY.md"),
            ("CODE_OF_CONDUCT.md", "Code of Conduct"),
        ];
        for (en_needle, zh_needle) in pairs {
            assert!(en.contains(en_needle), "English README 缺: {en_needle}");
            assert!(zh.contains(zh_needle), "中文 README 缺: {zh_needle}");
        }
        // 顶层章节数量都不应明显缩水
        let en_h2 = en.lines().filter(|l| l.starts_with("## ")).count();
        let zh_h2 = zh.lines().filter(|l| l.starts_with("## ")).count();
        assert!(en_h2 >= 8, "English README 章节过少: {en_h2}");
        assert!(zh_h2 >= 8, "中文 README 章节过少: {zh_h2}");
        // 中英文 README 的顶层章节标题必须一一对应：英文标题数 == 中文标题数。
        assert_eq!(
            en_h2, zh_h2,
            "README 与 README.zh-CN 章节数不一致：{en_h2} vs {zh_h2}（中英必须同步）"
        );
    }

    #[test]
    fn compact_prompt_is_small_and_keeps_key_info() {
        // 模式解析：默认紧凑；GOAL_PROMPT=full 回退完整版；env 优先于 state
        assert!(prompt_is_compact(true, None));
        assert!(!prompt_is_compact(true, Some("full")));
        assert!(prompt_is_compact(false, Some("compact")));
        assert!(prompt_is_compact(false, None) == false);
        assert!(prompt_is_compact(true, Some("FULL")) == false);
        assert!(prompt_is_compact(true, Some("weird")));
        // 紧凑版：≤1000 字符（含三条省 token 硬规则与交付链接规则）；保留阶段/任务/待补标准/validate/预算/上下文/操作指令
        let mut st = state_with(task_with_phases(&["research", "implement", "review"]));
        st.tasks[0].validate = "cargo test".into();
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/x.rs:1 完成 cargo test 通过".into(),
            auto: false,
        });
        st.tasks[0].validate_passes = 3;
        st.context_tokens = 1234;
        st.context_peak_tokens = 5000;
        let p = compact_prompt(&st, 1000);
        let n = p.chars().count();
        assert!(n <= 1000, "紧凑提示过长：{n} 字符\n{p}");
        for needle in [
            "【vibe-goal 续跑】",
            "阶段 1/3：research",
            "任务 T1",
            "验收标准：1/2 已完成",
            "待补证据：#2",
            "validate：cargo test",
            "预算：turns",
            "上下文 1234 tokens",
            "goal evidence",
            "goal achieve",
            "goal block",
        ] {
            assert!(p.contains(needle), "紧凑提示缺少 `{needle}`：\n{p}");
        }
        // 文档落盘约定 + 省 token 硬规则：紧凑版也给，但不膨胀（≤1000）
        for needle in [
            "docs/<类别>/",
            "docs/README.md",
            "一轮内把互不依赖的查证/编辑批量发出",
            "禁止整文件 dump",
            "绝对 URL",
            "禁止只写相对路径",
        ] {
            assert!(p.contains(needle), "紧凑提示缺少 `{needle}`：\n{p}");
        }
        assert!(
            p.chars().count() <= 1000,
            "加了文档约定后紧凑提示过长：{}",
            p.chars().count()
        );
        // 不包含完整版才会有的长文（自审清单在 SessionStart 首轮给）
        assert!(!p.contains("【自审清单】"), "{p}");
        assert!(!p.contains("【省 token 规则】"), "{p}");
        // 告警仍保留：上下文超阈值 / 停滞 / 预算将尽
        st.context_tokens = rotate_context_threshold();
        let p2 = compact_prompt(&st, 1000);
        assert!(p2.contains("【上下文将满】"), "{p2}");
        assert!(p2.contains("被拒=有人连接/hold，不要重试"), "{p2}");
        // 紧凑版下超长证据/描述也不会膨胀
        let mut st3 = state_with(task_with_criteria(2, 2));
        st3.tasks[0].description = "D".repeat(2000);
        for i in 0..20 {
            st3.tasks[0].evidence.push(Evidence {
                ts: i,
                criterion: 1,
                note: format!("e{i} ").repeat(500),
                auto: false,
            });
        }
        let p3 = compact_prompt(&st3, 1000);
        assert!(p3.chars().count() < 900, "{} 字符", p3.chars().count());
        // 完整版仍可由 continuation_prompt 直接调用（SessionStart/GOAL_PROMPT=full）
        let full = continuation_prompt(&st, 1000);
        assert!(full.contains("【自审清单】"), "{full}");
        assert!(full.contains("【省 token 规则】"), "{full}");
        // 完整版 > 紧凑版（默认省一半以上）
        assert!(
            full.chars().count() > n * 2,
            "full={} compact={n}",
            full.chars().count()
        );
    }

    #[test]
    fn insights_aggregate_and_watchdog_parse() {
        // watchdog 日志行解析（纯函数）
        let (sess, act, _) = parse_watchdog_line(
            "[2026-12-27 22:49:56] /home/u/proj va-proj-1 nudged T7 — idle 673s，已投递续跑指令",
        )
        .unwrap();
        assert_eq!(sess, "va-proj-1");
        assert_eq!(act, "nudged");
        assert!(parse_watchdog_line("not a log line").is_none());
        // 临时目录构造 3 个 state
        let dir = std::env::temp_dir().join(format!("va-goal-insights-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for n in ["a", "b", "c"] {
            std::fs::create_dir_all(dir.join(n)).unwrap();
        }
        let mk = |tokens: u64, lc: &str, note: &str, ev_ts: i64, nudge: u32| {
            let mut st = state_with(Task {
                id: "T1".into(),
                title: "t".into(),
                criteria: vec!["c1".into(), "c2".into()],
                validate: "true".into(),
                status: "active".into(),
                evidence: vec![Evidence {
                    ts: ev_ts,
                    criterion: 1,
                    note: note.into(),
                    auto: false,
                }],
                ..Default::default()
            });
            st.lifecycle = lc.into();
            st.budget.tokens_used = tokens;
            st.budget.turns_used = if tokens > 0 { 2 } else { 0 };
            st.nudge_no_progress_count = nudge;
            st
        };
        let now = 2_000_000_000i64;
        let states = vec![
            (
                dir.join("a"),
                mk(3_000_000_000, "achieved", &"长".repeat(1500), now - 3600, 0),
            ),
            (
                dir.join("b"),
                mk(
                    100_000,
                    "pursuing",
                    "src/x.rs:1 完成 cargo test 通过",
                    now - 3 * 86400,
                    2,
                ),
            ),
            (dir.join("c"), mk(0, "achieved", "done", now - 100, 0)),
        ];
        let wd = vec![
            "[2026-12-27 10:00:00] /d va-a-1 nudged T1 — idle".to_string(),
            "[2026-12-27 10:10:00] /d va-a-1 nudged T1 — idle".to_string(),
            "[2026-12-27 10:20:00] /d va-b-1 rotated T1 — 超阈值".to_string(),
            "garbage line".to_string(),
        ];
        let ins = build_insights(&states, &wd, now, 2);
        assert_eq!(ins.goal_count, 3);
        assert_eq!(ins.lifecycles.get("achieved").copied(), Some(2));
        assert_eq!(ins.lifecycles.get("pursuing").copied(), Some(1));
        assert_eq!(ins.total_tokens, 3_000_100_000);
        assert_eq!(ins.token_top.len(), 2, "top 2");
        assert_eq!(ins.token_top[0].name, "a");
        assert_eq!(ins.token_top[0].tokens_used, 3_000_000_000);
        assert_eq!(ins.evidence, 3);
        assert_eq!(ins.criteria, 6);
        assert_eq!(ins.max_note_chars, 1500);
        assert_eq!(ins.goals_without_token_stats, 1, "c 无 token 统计");
        assert_eq!(ins.nudge_actions.get("nudged").copied(), Some(2));
        assert_eq!(ins.nudge_actions.get("rotated").copied(), Some(1));
        assert_eq!(ins.nudged_sessions_top[0], ("va-a-1".to_string(), 2));
        assert_eq!(ins.stale_pursuing.len(), 1);
        assert_eq!(ins.stale_pursuing[0].name, "b");
        assert!(ins.stale_pursuing[0].stale_days > 2.9);
        // 建议：证据过长 / 无 token 统计 / 停滞 pursuing
        let joined = ins.suggestions.join("\n");
        assert!(joined.contains("证据过长"), "{joined}");
        assert!(joined.contains("tokens_used=0"), "{joined}");
        assert!(joined.contains("pursuing goal 超过 1 天"), "{joined}");
        let txt = render_insights(&ins);
        assert!(txt.contains("vibe-goal insights"), "{txt}");
        assert!(txt.contains("token 消耗 TOP"), "{txt}");
        assert!(txt.contains("建议："), "{txt}");
        // nudge 热点 / rotate 热点建议在阈值触发时出现
        let mut wd2: Vec<String> = Vec::new();
        for _ in 0..12 {
            wd2.push("[2026-12-27 10:00:00] /d va-hot-1 nudged T1 — idle".to_string());
        }
        for _ in 0..4 {
            wd2.push("[2026-12-27 10:00:00] /d va-rot-1 rotated T1 — 超阈值".to_string());
        }
        let ins2 = build_insights(&states, &wd2, now, 5);
        let j2 = ins2.suggestions.join("\n");
        assert!(j2.contains("nudge 热点"), "{j2}");
        assert!(j2.contains("反复 rotate"), "{j2}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotate_threshold_env_override_and_watchdog_condition() {
        // 纯解析：缺省/非法 → 默认 100k；<=0 关闭；正数生效
        assert_eq!(parse_rotate_context_threshold(None), ROTATE_CONTEXT_TOKENS);
        assert_eq!(
            parse_rotate_context_threshold(Some("")),
            ROTATE_CONTEXT_TOKENS
        );
        assert_eq!(
            parse_rotate_context_threshold(Some("abc")),
            ROTATE_CONTEXT_TOKENS
        );
        assert_eq!(parse_rotate_context_threshold(Some("200000")), 200_000);
        assert_eq!(parse_rotate_context_threshold(Some(" 80000 ")), 80_000);
        assert_eq!(parse_rotate_context_threshold(Some("0")), u64::MAX);
        assert_eq!(parse_rotate_context_threshold(Some("-5")), u64::MAX);
        // rotate_needed 双条件互相独立：只有字节超 / 只有上下文超 都触发
        assert!(rotate_needed(ROTATE_BYTES, 0));
        assert!(rotate_needed(0, rotate_context_threshold()));
        assert!(!rotate_needed(
            ROTATE_BYTES - 1,
            rotate_context_threshold() - 1
        ));
        // 旧阈值下被放过的高上下文（324k tokens、34MiB transcript）现在必须触发 rotate
        assert!(
            rotate_needed(34 * 1024 * 1024, 324_266),
            "上轮 goal 的 324k 上下文应触发 rotate"
        );
        // 100k 阈值边界
        assert!(!rotate_needed(0, 99_999));
        assert!(rotate_needed(0, 100_000));
    }

    #[test]
    fn context_rotate_threshold_and_prompt_status() {
        // 纯函数：transcript 字节 或 上下文 token 超阈值 → 需要 rotate
        assert!(!rotate_needed(0, 0));
        assert!(!rotate_needed(ROTATE_BYTES - 1, 1000));
        assert!(rotate_needed(ROTATE_BYTES, 0), "transcript 字节超阈值");
        assert!(
            rotate_needed(0, rotate_context_threshold()),
            "上下文 token 超阈值"
        );
        assert!(!rotate_needed(0, rotate_context_threshold() - 1));
        // continuation_prompt：显示 tokens/峰值；达到阈值给【上下文将满】；未达到不给
        let mut st = state_with(task_with_criteria(2, 2));
        st.context_tokens = 1000;
        st.context_peak_tokens = 5000;
        let p = continuation_prompt(&st, 1000);
        assert!(p.contains("上下文：1000 tokens / 峰值 5000 tokens"), "{p}");
        assert!(!p.contains("【上下文将满】"), "未超阈值不该提示");
        st.context_tokens = rotate_context_threshold();
        let p2 = continuation_prompt(&st, 1000);
        assert!(p2.contains("【上下文将满】"), "{p2}");
        // render_status 显示 context 行与峰值
        let s = render_status(&st, 1000);
        assert!(s.contains("上下文："), "{s}");
        assert!(s.contains("峰值 5000 tokens"), "{s}");
        assert!(s.contains("已超阈值"), "{s}");
        // audit 效率字段
        st.budget.tokens_used = 1000;
        st.tasks[0].status = "achieved".into();
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/x.rs:1 完成并 cargo test 通过".into(),
            auto: false,
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "src/x.rs:2 实测 exit 0".into(),
            auto: false,
        });
        st.deduped_records = 7;
        let a = build_audit(&st, 1000);
        assert_eq!(a.tokens_per_evidence, 500);
        assert_eq!(a.tokens_per_task, 1000);
        assert_eq!(a.context_peak_tokens, 5000);
        assert_eq!(a.context_tokens, rotate_context_threshold());
        assert_eq!(a.deduped_records, 7);
        let txt = render_audit(&a);
        assert!(
            txt.contains("效率：每证据 500 tokens；每完成任务 1000 tokens"),
            "{txt}"
        );
        assert!(txt.contains("已去重 7 条重复记录"), "{txt}");
        let rp = render_report(&st, 1000);
        assert!(rp.contains("- 上下文："), "{rp}");
        assert!(rp.contains("每证据约 500 tokens"), "{rp}");
        // 省 token 规则写进续跑提示
        let p3 = continuation_prompt(&state_with(task_with_criteria(2, 2)), 1000);
        assert!(p3.contains("【省 token 规则】"), "{p3}");
        assert!(p3.contains("大图片/截图"), "{p3}");
        assert!(p3.contains("大输出只看尾部"), "{p3}");
    }

    #[test]
    fn budget_exhausted_detail_and_extend_semantics() {
        let mut st = state_with(task_with_criteria(1, 2));
        st.budget = Budget {
            turns_used: 5,
            turns_max: 5,
            tokens_used: 10,
            tokens_max: 0,
            minutes_max: 0,
            started_at: 0,
            ..Default::default()
        };
        let (axis, detail) = budget_exhausted_detail(&st, 1000).unwrap();
        assert_eq!(axis, "turns");
        assert!(detail.contains("turns 5/5"));
        assert!(detail.contains("tokens 10/0"));
        // extend 后如果新上限仍然耗尽 → 仍报还要 extend（不假恢复）
        st.budget.turns_max = 6;
        assert!(budget_exhausted_detail(&st, 1000).is_none());
        st.budget.turns_used = 6;
        st.budget.tokens_used = 500;
        st.budget.tokens_max = 100;
        let (axis2, _) = budget_exhausted_detail(&st, 1000).unwrap();
        assert_eq!(axis2, "turns", "turns 优先于 tokens");
        st.budget.turns_max = 100;
        let (axis3, _) = budget_exhausted_detail(&st, 1000).unwrap();
        assert_eq!(axis3, "tokens");
        // minutes
        st.budget.tokens_max = 0;
        st.budget.minutes_max = 1;
        st.budget.started_at = 1000;
        let (axis4, _) = budget_exhausted_detail(&st, 1000 + 61).unwrap();
        assert_eq!(axis4, "minutes");
        // 暂停时间不计入 minutes
        st.budget.paused_total_secs = 3600;
        assert!(budget_exhausted_detail(&st, 1000 + 61).is_none());
    }

    #[test]
    fn validate_fail_retry_backoff_and_reset() {
        // 退避纯函数：失败次数指数增长、封顶、0 次为 0
        assert_eq!(validate_retry_backoff_secs(0), 0);
        assert_eq!(validate_retry_backoff_secs(1), VALIDATE_RETRY_BASE_SECS);
        assert!(validate_retry_backoff_secs(2) > validate_retry_backoff_secs(1));
        assert_eq!(validate_retry_backoff_secs(100), VALIDATE_RETRY_MAX_SECS);
        // apply_validate 失败计数/退避，成功清零
        let mut t = task_with_criteria(2, 2);
        assert_eq!(apply_validate(&mut t, None, 1000), "failed");
        assert_eq!(t.validate_fail_count, 1);
        assert_eq!(
            t.validate_retry_after,
            1000 + validate_retry_backoff_secs(1)
        );
        assert!(validate_in_backoff(&t, 1000));
        assert_eq!(
            validate_backoff_remaining(&t, 1000),
            validate_retry_backoff_secs(1)
        );
        assert!(!validate_in_backoff(&t, t.validate_retry_after + 1));
        // 连续失败累加、退避加大
        assert_eq!(apply_validate(&mut t, None, 2000), "failed");
        assert_eq!(t.validate_fail_count, 2);
        assert!(t.validate_retry_after > 2000 + validate_retry_backoff_secs(1));
        // 成功清零
        assert_eq!(
            apply_validate(&mut t, Some("exit 0".into()), 2010),
            "passed"
        );
        assert_eq!(t.validate_fail_count, 0);
        assert_eq!(t.validate_retry_after, 0);
        assert_eq!(t.validate_passes, 1);
        // 老 state（无新字段）能反序列化默认 0
        let mut v = serde_json::to_value(&t).unwrap();
        v.as_object_mut().unwrap().remove("validate_fail_count");
        v.as_object_mut().unwrap().remove("validate_retry_after");
        let old: Task = serde_json::from_str(&v.to_string()).unwrap();
        assert_eq!(old.validate_fail_count, 0);
        assert_eq!(old.validate_retry_after, 0);
        // hook 决策：退避期跳过、窗口外允许、失败计数被清后允许
        let mut h = task_with_criteria(2, 2);
        assert!(hook_should_run_validate(&h, 1000).is_ok());
        apply_validate(&mut h, None, 1000);
        assert!(hook_should_run_validate(&h, 1001).is_err());
        assert!(hook_should_run_validate(&h, h.validate_retry_after + 1).is_ok());
        // continuation_prompt 显示重试状态 + 上次失败
        let mut st = state_with(task_with_criteria(2, 2));
        st.tasks[0].validate_fail_count = 2;
        st.tasks[0].validate_retry_after = 1000 + 600;
        st.tasks[0].last_validate_error = "`cargo test` 失败（退出码 101）：boom".into();
        let p = continuation_prompt(&st, 1000);
        assert!(p.contains("【validate 重试状态】连续失败 2 次"), "{p}");
        assert!(p.contains("退避中剩余 600s"), "{p}");
        assert!(p.contains("【validate 上次失败】"), "{p}");
    }

    #[test]
    fn validate_timeout_error_and_rounds_gate() {
        let dir = std::env::temp_dir().join(format!("va-goal-val-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // 1) 成功摘要
        let ok = run_validate_with_timeout(&dir, "echo 42 passed", 10).unwrap();
        assert!(ok.contains("exit 0"), "{ok}");
        assert!(ok.contains("42 passed"), "{ok}");
        // 2) 失败：Err 带末尾错误输出
        let err = run_validate_with_timeout(&dir, "echo boom-line >&2; exit 3", 10).unwrap_err();
        assert!(err.contains("boom-line"), "失败应带错误输出：{err}");
        assert!(err.contains("3"), "失败应带退出码：{err}");
        // 3) 超时保护：sleep 被终止并按失败处理
        let t0 = std::time::Instant::now();
        let to = run_validate_with_timeout(&dir, "sleep 30", 1).unwrap_err();
        assert!(to.contains("超时"), "{to}");
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(10),
            "超时应尽快返回"
        );
        let _ = std::fs::remove_dir_all(&dir);
        // 4) apply_validate_run 失败时记录 last_validate_error，成功时清空
        let mut t = task_with_criteria(2, 2);
        t.validate = "exit 2".into();
        let (out, summary) = apply_validate_run(
            &mut t,
            std::path::Path::new("/tmp"),
            "echo oops >&2; exit 2",
            1,
        );
        assert_eq!(out, "failed");
        assert!(summary.contains("oops"));
        assert!(
            t.last_validate_error.contains("oops"),
            "失败摘要应落到 last_validate_error"
        );
        assert_eq!(t.validate_passes, 0);
        let (out2, _) =
            apply_validate_run(&mut t, std::path::Path::new("/tmp"), "echo ok-passed", 2);
        assert_eq!(out2, "passed");
        assert!(
            t.last_validate_error.is_empty(),
            "成功应清空 last_validate_error"
        );
        assert_eq!(t.validate_passes, 1);
        // 5) 轮数门禁：0/2、1/2 拒绝，2/2 放行；无 validate 或无 criteria 放行
        assert!(validate_rounds_gate(&t).unwrap().contains("1/2"));
        t.validate_passes = 2;
        assert!(validate_rounds_gate(&t).is_none());
        let mut no_val = task_with_criteria(2, 2);
        no_val.validate.clear();
        assert!(validate_rounds_gate(&no_val).is_none());
        let mut no_crit = task_with_criteria(0, 2);
        no_crit.validate_passes = 0;
        assert!(validate_rounds_gate(&no_crit).is_none());
        // 6) continuation prompt 展示 validate 失败摘要
        let mut st = state_with(task_with_criteria(2, 2));
        st.tasks[0].last_validate_error =
            "`cargo test` 失败（退出码 101）：test a ... FAILED".into();
        let p = continuation_prompt(&st, 0);
        assert!(p.contains("【validate 上次失败】"), "{}", p);
        assert!(p.contains("test a ... FAILED"));
        // 7) Stop hook timeout 升级：旧的 15 → 130，且幂等
        let sp = std::env::temp_dir().join(format!("va-goal-settings-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&sp);
        let cmd = "'/x/vibe-goal' goal hook";
        std::fs::write(&sp, serde_json::to_string_pretty(&serde_json::json!({
            "hooks": {"Stop": [{"matcher": "", "hooks": [{"type": "command", "command": cmd, "timeout": 15}]}]}
        })).unwrap()).unwrap();
        assert!(
            add_event_hook(&sp, "Stop", "", cmd, 130).unwrap(),
            "应升级旧 timeout"
        );
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&sp).unwrap()).unwrap();
        assert_eq!(v["hooks"]["Stop"][0]["hooks"][0]["timeout"], 130);
        assert!(
            !add_event_hook(&sp, "Stop", "", cmd, 130).unwrap(),
            "已是 130 应幂等不再改"
        );
        let _ = std::fs::remove_file(&sp);
    }

    #[test]
    fn continuation_prompt_stays_compact_and_has_token_rules() {
        let st = state_with(task_with_criteria(2, 2));
        let p = continuation_prompt(&st, 1000);
        // 固定样板保持精简（每轮 block 都会注入上下文）
        let n = p.chars().count();
        assert!(n < 3000, "续跑提示过长：{n} 字符，每轮都会增加上下文成本");
        // 省 token 规则 + 高质量要求都在
        for needle in [
            "【省 token 规则】",
            "大图片/截图",
            "大输出只看尾部",
            "grep",
            "【自审清单】",
            "逐条对照",
            "回归检查",
            "边界与错误处理",
            "没有遗留 TODO",
            "goal rotate",
        ] {
            assert!(p.contains(needle), "续跑提示缺少关键指引 `{needle}`：{p}");
        }
        // 文档落盘约定：完整版与 help 都要有
        for needle in ["docs/<类别>/", "docs/README.md", "plans"] {
            assert!(p.contains(needle), "续跑提示缺少文档约定 `{needle}`：{p}");
        }
        assert!(
            p.contains("文档产物按落盘约定归位"),
            "自审清单应要求文档归位：{p}"
        );
        // help_text 说明新机制
        let h = help_text();
        assert!(h.contains("message.id 去重"), "help 应说明 token 去重");
        assert!(
            h.contains("上下文成本") && h.contains("GOAL_ROTATE_CONTEXT_TOKENS"),
            "help 应说明上下文阈值"
        );
        assert!(
            h.contains("docs/<类别>/") && h.contains("docs/archive") && h.contains("禁止平铺"),
            "help 应说明文档落盘约定"
        );
        assert!(h.contains("【省 token 规则】"), "help 应说明省 token 规则");
        // 口径统一：help / SLASH_COMMAND / 两版续跑提示用同一措辞讲批量往返与禁整文件 dump
        for needle in [
            "token ≈ 往返次数 × 每轮上下文",
            "互不依赖的查证/编辑批量发出",
            "禁止整文件 dump",
            "改完一次跑全量测试",
        ] {
            assert!(
                h.contains(needle),
                "help 缺少省 token 规则 `{needle}`：\n{h}"
            );
            assert!(
                SLASH_COMMAND.contains(needle),
                "斜线命令缺少省 token 规则 `{needle}`"
            );
            assert!(
                p.contains(needle),
                "完整续跑提示缺少省 token 规则 `{needle}`：\n{p}"
            );
            assert!(
                TOKEN_RULES_SHORT.contains(needle),
                "紧凑规则常量缺少 `{needle}`"
            );
        }
        // 交付链接规则：help / SLASH_COMMAND / 完整提示 / 紧凑常量（LINK_RULE_SHORT）四处同一要求
        for needle in ["绝对 URL", "禁止只写相对路径"] {
            for (what, hay) in [
                ("help", h),
                ("斜线命令", SLASH_COMMAND),
                ("完整续跑提示", p.as_str()),
                ("交付链接常量", LINK_RULE_SHORT),
            ] {
                assert!(hay.contains(needle), "{what} 缺少交付链接规则 `{needle}`");
            }
        }
        // audit/report 效率指标字段齐全
        let mut st2 = state_with(task_with_criteria(2, 2));
        st2.budget.tokens_used = 400;
        st2.tasks[0].status = "achieved".into();
        st2.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/a.rs:1 完成并 cargo test 通过".into(),
            auto: false,
        });
        st2.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "src/a.rs:2 实测 exit 0".into(),
            auto: false,
        });
        st2.context_peak_tokens = 2222;
        st2.deduped_records = 3;
        let a = build_audit(&st2, 1000);
        let j = serde_json::to_value(&a).unwrap();
        for k in [
            "tokens_per_evidence",
            "tokens_per_task",
            "context_peak_tokens",
            "deduped_records",
        ] {
            assert!(j.get(k).is_some(), "audit JSON 缺字段 {k}");
        }
        assert_eq!(a.tokens_per_evidence, 200);
        assert_eq!(a.tokens_per_task, 400);
        assert_eq!(a.context_peak_tokens, 2222);
        assert_eq!(a.deduped_records, 3);
        let txt = render_audit(&a);
        assert!(txt.contains("每证据 200 tokens"), "{txt}");
        assert!(txt.contains("每完成任务 400 tokens"), "{txt}");
        assert!(txt.contains("峰值 2222 tokens"), "{txt}");
        let rp = render_report(&st2, 1000);
        assert!(rp.contains("每证据约 200 tokens"), "{rp}");
        assert!(rp.contains("每完成任务约 400 tokens"), "{rp}");
        assert!(rp.contains("峰值 2222 tokens"), "{rp}");
    }

    #[test]
    fn review_freshness_verify_and_evidence_anchors() {
        // 1) 指纹解析与新鲜度纯函数
        let rv_fresh = "## 改动摘要（git）\n\n- 改动指纹：abc123\n";
        assert_eq!(
            parse_review_fingerprint(rv_fresh).as_deref(),
            Some("abc123")
        );
        assert_eq!(
            review_freshness(Some(rv_fresh), Some("abc123"), 0, 0),
            ReviewState::Fresh
        );
        assert_eq!(
            review_freshness(Some(rv_fresh), Some("def456"), 0, 0),
            ReviewState::Stale
        );
        assert_eq!(
            review_freshness(None, Some("abc"), 0, 0),
            ReviewState::Missing
        );
        // 非 git（无指纹）：mtime 退化判定
        let rv_nogit = "- 改动指纹：无（非 git 仓库）\n";
        assert_eq!(
            review_freshness(Some(rv_nogit), None, 100, 50),
            ReviewState::Legacy
        );
        assert_eq!(
            review_freshness(Some(rv_nogit), None, 100, 500),
            ReviewState::Stale
        );
        // 2) 真实 git 目录：review → 改代码 → stale → 重新 review → fresh
        let dir = std::env::temp_dir().join(format!("va-goal-rvf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let git = |args: &[&str]| {
            let _ = std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .output();
        };
        git(&["init", "-q", "."]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);
        let mut st = state_with(task_with_criteria(1, 2));
        st.tasks[0].phases = vec![Phase {
            name: "review".into(),
            status: "active".into(),
            ..Default::default()
        }];
        // 尚未 review → Missing，且 phase_gate_check 应拒绝
        assert_eq!(
            review_state_for(&dir, &st.tasks[0], "T1"),
            ReviewState::Missing
        );
        assert!(phase_gate_check(&st.tasks[0], "review", "T1", &dir, "").is_some());
        // 写 review（带当前指纹）
        std::fs::create_dir_all(goal_dir(&dir)).unwrap();
        let fp = worktree_fingerprint(&dir).unwrap();
        std::fs::write(
            goal_dir(&dir).join("review-T1.md"),
            format!("## 改动摘要（git）\n\n- 改动指纹：{fp}\n"),
        )
        .unwrap();
        assert_eq!(
            review_state_for(&dir, &st.tasks[0], "T1"),
            ReviewState::Fresh
        );
        assert!(phase_gate_check(&st.tasks[0], "review", "T1", &dir, "").is_none());
        // 改代码 → stale → phase next 被拒
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        assert_eq!(
            review_state_for(&dir, &st.tasks[0], "T1"),
            ReviewState::Stale
        );
        let msg = phase_gate_check(&st.tasks[0], "review", "T1", &dir, "").unwrap();
        assert!(msg.contains("已过期"), "{msg}");
        // 重新 review → fresh
        let fp2 = worktree_fingerprint(&dir).unwrap();
        assert_ne!(fp, fp2);
        std::fs::write(
            goal_dir(&dir).join("review-T1.md"),
            format!("## 改动摘要（git）\n\n- 改动指纹：{fp2}\n"),
        )
        .unwrap();
        assert_eq!(
            review_state_for(&dir, &st.tasks[0], "T1"),
            ReviewState::Fresh
        );
        // 3) goal verify / static_verify_checks：完整任务全 PASS；缺证据/轮数/stale 全 FAIL
        let mut st2 = state_with(task_with_criteria(2, 2));
        st2.tasks[0].phases = vec![
            Phase {
                name: "review".into(),
                status: "passed".into(),
                ..Default::default()
            },
            Phase {
                name: "verify".into(),
                status: "passed".into(),
                ..Default::default()
            },
        ];
        st2.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/goal.rs:1 实现并 cargo test 通过".into(),
            auto: false,
        });
        st2.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "src/goal.rs:2 实测 exit 0".into(),
            auto: false,
        });
        st2.tasks[0].validate_passes = 2;
        // 此时没有 review 产物 → verify 该项 FAIL（dir 有 git 且无 review-T1.md）
        let _ = std::fs::write(
            goal_dir(&dir).join("review-T1.md"),
            format!("- 改动指纹：{fp2}\n"),
        );
        let items = verify_checks(&st2, 0, &dir);
        assert!(
            items.iter().all(|i| i.pass),
            "全应 PASS：{:?}",
            items
                .iter()
                .map(|i| (&i.name, i.pass, &i.detail))
                .collect::<Vec<_>>()
        );
        // 缺一条证据 → FAIL
        st2.tasks[0].evidence.pop();
        let items2 = verify_checks(&st2, 0, &dir);
        assert!(items2.iter().any(|i| i.name == "验收证据" && !i.pass));
        // validate 轮数不足 → FAIL
        st2.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "src/goal.rs:2 实测 exit 0".into(),
            auto: false,
        });
        st2.tasks[0].validate_passes = 1;
        assert!(
            verify_checks(&st2, 0, &dir)
                .iter()
                .any(|i| i.name == "validate" && !i.pass)
        );
        // static_verify_checks（report 用）不含磁盘 review，全绿
        st2.tasks[0].validate_passes = 2;
        assert!(static_verify_checks(&st2, 0).iter().all(|i| i.pass));
        let mut st3 = state_with(task_with_criteria(2, 2));
        st3.tasks[0].validate_passes = 1;
        let rp = render_report(&st3, 0);
        assert!(rp.contains("## 验收自检"), "{}", rp);
        assert!(
            rp.contains("✗ validate"),
            "报告自检应标出 validate 未过：{}",
            rp
        );
        // 4) 证据路径锚点
        let ps =
            extract_paths("改了 src/goal.rs:123 和 ./foo/bar.sh，还有 https://x.com/a.html 不算");
        assert!(ps.contains(&"src/goal.rs".to_string()), "{:?}", ps);
        assert!(ps.contains(&"foo/bar.sh".to_string()), "{:?}", ps);
        assert!(!ps.iter().any(|p| p.contains("x.com")), "{:?}", ps);
        let miss = missing_anchors(
            "改了 src/definitely-not-exist-xyz.rs:10 并跑通",
            Path::new("/tmp"),
        );
        assert_eq!(miss, vec!["src/definitely-not-exist-xyz.rs".to_string()]);
        assert!(
            missing_anchors(
                "改了 src/goal.rs:10 并跑通",
                Path::new(env!("CARGO_MANIFEST_DIR"))
            )
            .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn report_contains_quality_summary() {
        let mut st = state_with(task_with_criteria(2, 0));
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/goal.rs:276 evidence_quality 单测通过 exit 0".into(),
            auto: false,
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "cargo test --release 输出 77 passed 0 failed".into(),
            auto: true,
        });
        let r = render_report(&st, 1000);
        assert!(r.contains("## 质量摘要（真实产出）"), "{r}");
        assert!(r.contains("证据合格率 100%"), "{r}");
        assert!(r.contains("自动记录 1 条、人工填写 1 条"), "{r}");
        assert!(r.contains("有效验收覆盖 2/2"), "{r}");
    }

    #[test]
    fn status_and_audit_show_quality_summary() {
        let mut st = state_with(task_with_criteria(2, 0));
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/goal.rs:276 evidence_quality 单测通过 exit 0".into(),
            auto: false,
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "cargo test --release 输出 76 passed 0 failed".into(),
            auto: true,
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 3,
            criterion: 1,
            note: "done".into(),
            auto: false,
        });
        st.budget.turns_used = 3;
        let stxt = render_status(&st, 1000);
        assert!(stxt.contains("质量：证据合格率"), "{stxt}");
        let a = build_audit(&st, 1000);
        assert_eq!(a.evidence_total, 3);
        assert_eq!(a.evidence_quality_pct, 66, "2/3 合格");
        assert_eq!(a.duplicate_evidence_total, 0);
        assert_eq!(a.auto_evidence, 1);
        assert_eq!(a.human_evidence, 2);
        assert_eq!(a.valid_criteria_covered, 2);
        assert_eq!(a.criteria_total, 2);
        let txt = render_audit(&a);
        assert!(txt.contains("质量摘要"), "{txt}");
        assert!(txt.contains("证据合格率 66%"), "{txt}");
    }

    #[test]
    fn audit_and_report_budget_section() {
        let mut st = state_with(Task {
            id: "T1".into(),
            title: "实现某功能".into(),
            criteria: vec!["c1".into(), "c2".into()],
            validate: "cargo test".into(),
            status: "achieved".into(),
            kind: "fix".into(),
            risk: "high".into(),
            methodology: "tdd".into(),
            phases: vec![
                Phase {
                    name: "red".into(),
                    status: "passed".into(),
                    ..Default::default()
                },
                Phase {
                    name: "review".into(),
                    status: "passed".into(),
                    ..Default::default()
                },
            ],
            evidence: vec![
                Evidence {
                    ts: 1,
                    criterion: 1,
                    note: "src/a.rs:1 实现并 cargo test passed".into(),
                    auto: false,
                },
                Evidence {
                    ts: 2,
                    criterion: 2,
                    note: "src/a.rs:2 实测 exit 0".into(),
                    auto: false,
                },
            ],
            validate_passes: 3,
            auto_achieved: false,
            ..Default::default()
        });
        st.goal_id = "g-audit".into();
        st.lifecycle = L_ACHIEVED.into();
        st.budget = Budget {
            turns_used: 4,
            turns_max: 10,
            tokens_used: 500,
            tokens_max: 1000,
            minutes_max: 60,
            started_at: 1000,
            ..Default::default()
        };
        st.history.push(HistoryEntry {
            ts: 1,
            event: "evidence".into(),
            note: "x".into(),
        });
        st.history.push(HistoryEntry {
            ts: 1,
            event: "validate-failed".into(),
            note: "T1: err".into(),
        });
        st.history.push(HistoryEntry {
            ts: 2,
            event: "rotate".into(),
            note: "rotate session".into(),
        });
        st.history.push(HistoryEntry {
            ts: 3,
            event: "task-achieved".into(),
            note: "T1".into(),
        });
        st.turns_since_progress = 2;
        let a = build_audit(&st, 1000 + 300);
        assert_eq!(a.goal_id, "g-audit");
        assert_eq!(a.turns.used, 4);
        assert_eq!(a.turns.pct, Some(40));
        assert_eq!(a.tokens.pct, Some(50));
        assert_eq!(a.minutes.used, 5);
        assert_eq!(a.minutes.pct, Some(8));
        assert_eq!(a.evidence_total, 2);
        assert_eq!(a.validate_failed_total, 1);
        assert_eq!(a.rotate_total, 1);
        assert_eq!(a.auto_achieved_tasks.len(), 0);
        assert_eq!(a.human_achieved_tasks, vec!["T1".to_string()]);
        assert_eq!(a.tasks[0].gate, "strict");
        assert_eq!(a.tasks[0].phases_passed, 2);
        assert_eq!(a.tasks[0].methodology, "tdd");
        let txt = render_audit(&a);
        assert!(txt.contains("goal audit：g-audit"), "{}", txt);
        assert!(txt.contains("轮次：4/10（40%）"), "{}", txt);
        assert!(txt.contains("token 数：500/1000（50%）"), "{}", txt);
        assert!(txt.contains("validate 失败 1 次"), "{}", txt);
        assert!(txt.contains("上下文轮换 1 次"), "{}", txt);
        assert!(
            txt.contains(
                "T1 实现某功能 [已完成] 缺陷修复/高（严格门控）；测试先行（tdd） 阶段 2/2 证据 2 validate 3/3 人工确认完成"
            ),
            "{}",
            txt
        );
        // JSON 可序列化且字段齐全
        let j = serde_json::to_value(&a).unwrap();
        assert_eq!(j["tokens"]["pct"], 50);
        assert_eq!(j["tasks"][0]["auto_achieved"], false);
        assert_eq!(j["validate_failed_total"], 1);
        // report 附录含「运行审计」段；预算数字只在「预算利用率」出现一次
        let rp = render_report(&st, 1000 + 300);
        assert!(rp.contains("### 运行审计"), "{}", rp);
        assert!(rp.contains("轮次：4/10（40%）"), "{}", rp);
        assert!(rp.contains("validate 失败 1"));
        assert!(rp.contains("人工确认完成 1 个"), "{}", rp);
        // 不限上限显示 ∞ / 不限
        st.budget = Budget::default();
        let a2 = build_audit(&st, 0);
        assert_eq!(a2.turns.pct, None);
        let txt2 = render_audit(&a2);
        assert!(txt2.contains("轮次：0/∞（不限）"), "{}", txt2);
    }

    #[test]
    fn watchdog_retrying_is_not_nudged() {
        use crate::status::State;
        // API 重试中：不投递、不 rotate，动作是 ok；确认弹窗仍是 needs-human
        let (a, n) = watchdog_state_action(State::Retrying).unwrap();
        assert_eq!(a, "ok");
        assert!(n.contains("retrying"));
        let (a2, _) = watchdog_state_action(State::Waiting).unwrap();
        assert_eq!(a2, "needs-human");
        assert!(watchdog_state_action(State::Idle).is_none());
        assert!(watchdog_state_action(State::Working).is_none());
        assert!(watchdog_state_action(State::Dead).is_none());
    }

    #[test]
    fn tag_extraction() {
        let s = "hello <task-status>achieved</task-status> <blocker>x</blocker>";
        assert_eq!(extract_tag(s, "task-status").as_deref(), Some("achieved"));
        assert_eq!(extract_tag(s, "blocker").as_deref(), Some("x"));
        let f = "```\n<task-status>achieved</task-status>\n```\nreal";
        assert!(extract_tag(&strip_code_regions(f), "task-status").is_none());
    }
    #[test]
    fn hook_dir_resolves_project_not_subdir() {
        // 临时项目目录带 state，simulate Claude cwd 在子目录：resolve_hook_dir 应回到项目根
        let root = std::env::temp_dir().join(format!("va-hookdir-{}", std::process::id()));
        let sub = root.join("src/deep");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&sub).unwrap();
        let mut st = state_with(task_with_criteria(1, 2));
        st.goal_id = "g-hookdir".into();
        st.lifecycle = L_PURSUING.into();
        save_state(&root, &st).unwrap();
        let input = HookInput {
            cwd: sub.to_string_lossy().to_string(),
            ..Default::default()
        };
        assert_eq!(resolve_hook_dir_with_env(&input, "").unwrap(), root);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rebuild_refuses_attached_or_hold_session() {
        // 不能真碰 tmux server：用 VIBE_ANCHOR_CONFIG 指向不存在 socket 也只能退化为“找不到会话”。
        // 这里改成直接测“归属校验 + 拒绝重建”的纯逻辑函数。
        let att = rebuild_guard_reason("va-x-1", 1, "auto", "/proj/a", "/proj/a").unwrap();
        assert!(att.contains("拒绝"), "{att}");
        assert!(rebuild_guard_reason("va-x-1", 0, "auto", "/proj/a", "/proj/a").is_none());
        let hold = rebuild_guard_reason("va-x-1", 0, "hold", "/proj/a", "/proj/a").unwrap();
        assert!(hold.contains("拒绝"), "{hold}");
        let att = rebuild_guard_reason("va-x-1", 2, "auto", "/proj/a", "/proj/a").unwrap();
        assert!(att.contains("拒绝"), "{att}");
        let cross = rebuild_guard_reason("va-x-1", 0, "auto", "/proj/b", "/proj/a").unwrap();
        assert!(
            cross.contains("跨项目") || cross.contains("不一致"),
            "{cross}"
        );
        assert!(rebuild_guard_reason("va-x-1", 0, "auto", "", "/proj/a").is_none());
    }

    #[test]
    fn watchdog_ranks_live_dir_match_over_stale_record() {
        let live_new = watchdog_rec_rank(true, true, true, 200);
        let stale = watchdog_rec_rank(false, false, false, 1);
        let dir_mismatch = watchdog_rec_rank(true, false, true, 300);
        assert!(live_new < dir_mismatch, "活跃且目录匹配优先于目录不一致");
        assert!(live_new < stale, "活跃记录优先于失效记录");
        // 即使 created_at 更大，目录不一致/失效也不得排在前面
        assert!(dir_mismatch > stale || dir_mismatch > live_new);
    }

    #[test]
    fn registry_get_does_not_cross_project_by_short_name() {
        let r = crate::store::Registry {
            sessions: vec![crate::store::SessionRec {
                session: "va-markdown-ren-1".into(),
                dir: "/home/u/markdown-render".into(),
                launcher: "x".into(),
                command: "x".into(),
                args: vec![],
                mode: "auto".into(),
                created_at: 1,
                last_activity: String::new(),
                last_attached_at: 0,
                active_secs: 0,
                last_sample_at: 0,
                last_state: String::new(),
            }],
        };
        assert!(
            r.get("markdown-render").is_none(),
            "短名/目录后缀不得命中，避免跨项目串台"
        );
        assert!(r.get("ren-1").is_none());
    }

    #[test]
    fn watchdog_default_scoped_to_project_only() {
        // 默认（无 --all）只看当前项目 dir
        assert!(watchdog_record_in_scope("/proj/a", "/proj/a", false));
        assert!(!watchdog_record_in_scope("/proj/b", "/proj/a", false));
        // --all 才放行其他项目
        assert!(watchdog_record_in_scope("/proj/b", "/proj/a", true));
        // 不存在的自项目目录不会误匹配别项目
        assert!(!watchdog_record_in_scope("/proj/a/sub", "/proj/a", false));
        // 词法归一化后同一目录（尾斜杠 / 重复斜杠）算同一项目
        assert!(watchdog_record_in_scope("/proj/a/", "/proj/a", false));
        assert!(watchdog_record_in_scope("/proj//a", "/proj/a", false));
        assert!(watchdog_record_in_scope("/proj/a/.", "/proj/a", false));
    }

    #[test]
    fn watchdog_scope_resolves_symlinked_dir() {
        // macOS：`/var/folders/...` 是 `/private/var/folders/...` 的 symlink。
        // 子进程 current_dir() 给出物理解析后的路径，registry 里存的是用户输入的
        // 未解析路径 —— 旧实现只比字符串，两边会互相判成「别的项目」而空转。
        let root = std::env::temp_dir().join(format!("vg-scopedir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let real = root.join("real");
        let link = root.join("link");
        std::fs::create_dir_all(&real).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        #[cfg(not(unix))]
        std::fs::create_dir_all(&link).unwrap();
        let real_s = real.to_string_lossy().to_string();
        let link_s = link.to_string_lossy().to_string();
        assert!(
            watchdog_record_in_scope(&link_s, &real_s, false),
            "symlink 与目标应视为同一目录"
        );
        assert!(watchdog_record_in_scope(&real_s, &link_s, false));
        // 子目录仍然要排除，symlink 解析不能把范围放宽到整棵子树之外的东西
        let sub = real.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(!watchdog_record_in_scope(
            &sub.to_string_lossy(),
            &real_s,
            false
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hook_dir_never_reads_other_project_via_transcript() {
        // 模拟：cwd 在项目 A 子目录；transcript_path 的 slug 拼出项目 B（含 '-' 的路径歧义）。
        // 旧实现会把 B 的 state 读进来；新实现只认 cwd 祖先（A），绝不碰 B。
        let a = std::env::temp_dir().join(format!("va-hook-a-{}", std::process::id()));
        let b = std::env::temp_dir().join(format!("va-hook-b-{}", std::process::id()));
        let sub = a.join("src/deep");
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let mut sa = state_with(task_with_criteria(1, 2));
        sa.goal_id = "g-a".into();
        sa.lifecycle = L_PURSUING.into();
        save_state(&a, &sa).unwrap();
        let mut sb = state_with(task_with_criteria(1, 2));
        sb.goal_id = "g-b".into();
        sb.lifecycle = L_PURSUING.into();
        save_state(&b, &sb).unwrap();
        // 构造一个指向 B 的 transcript_path（projects/<slug>/x.jsonl）
        let slug_b = b.to_string_lossy().replace('/', "-");
        let fake_tp = format!("/home/u/.claude/projects/{slug_b}/{}.jsonl", "sid");
        let input = HookInput {
            cwd: sub.to_string_lossy().to_string(),
            transcript_path: fake_tp,
            ..Default::default()
        };
        assert_eq!(resolve_hook_dir_with_env(&input, "").unwrap(), a);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn subdir_plan_redirects_to_project_root_state() {
        let root = std::env::temp_dir().join(format!("va-substate-{}", std::process::id()));
        let sub = root.join("src/deep");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&sub).unwrap();
        let mut st = state_with(task_with_criteria(1, 2));
        st.goal_id = "g-root".into();
        save_state(&root, &st).unwrap();
        assert_eq!(project_root_with_state(&sub), Some(root.clone()));
        // 根目录自己调用时不重定向
        assert_eq!(project_root_with_state(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn update_state_preserves_concurrent_writes() {
        let dir = std::env::temp_dir().join(format!("va-state-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = state_with(task_with_criteria(2, 0));
        st.goal_id = "g-lock".into();
        st.lifecycle = L_PURSUING.into();
        save_state(&dir, &st).unwrap();
        // 两个线程各自在锁内 update_state 不同字段（一个追加证据、一个改预算）→ 互不覆盖
        let d1 = dir.clone();
        let h1 = std::thread::spawn(move || {
            update_state(&d1, |st| {
                st.tasks[0].evidence.push(Evidence {
                    ts: 1,
                    criterion: 1,
                    note: "thread A evidence".into(),
                    auto: false,
                });
            })
            .unwrap();
        });
        let d2 = dir.clone();
        let h2 = std::thread::spawn(move || {
            update_state(&d2, |st| {
                st.budget.turns_used = 7;
            })
            .unwrap();
        });
        h1.join().unwrap();
        h2.join().unwrap();
        let back = load_state(&dir).unwrap();
        assert_eq!(back.budget.turns_used, 7);
        assert_eq!(back.tasks[0].evidence.len(), 1);
        assert!(back.tasks[0].evidence[0].note.contains("thread A"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolver_stops_at_git_boundary_not_parent_project() {
        // parent(p) 有 state；child(c) 自己的项目（.git）没有 state，c 子目录执行不得借用 parent state
        let root = std::env::temp_dir().join(format!("va-resolve-parent-{}", std::process::id()));
        let child = root.join("childproj");
        let sub = child.join("src");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&sub).unwrap();
        let mut st = state_with(task_with_criteria(1, 0));
        st.goal_id = "parent-g".into();
        save_state(&root, &st).unwrap();
        std::fs::create_dir_all(child.join(".git")).unwrap();
        assert_eq!(
            project_root_with_state(&sub),
            None,
            "越过 .git 边界不得借父项目 state"
        );
        assert_eq!(
            resolve_project_dir(&sub),
            sub,
            "无 state 的独立项目解析到自己是"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hook_respects_session_env_over_cwd() {
        let env_proj = std::env::temp_dir().join(format!("va-env-proj-{}", std::process::id()));
        let cwd_dir = std::env::temp_dir().join(format!("va-cwd-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&env_proj);
        let _ = std::fs::remove_dir_all(&cwd_dir);
        std::fs::create_dir_all(&env_proj).unwrap();
        std::fs::create_dir_all(&cwd_dir).unwrap();
        let mut se = state_with(task_with_criteria(1, 0));
        se.goal_id = "env-g".into();
        save_state(&env_proj, &se).unwrap();
        let input = HookInput {
            cwd: cwd_dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_hook_dir_with_env(&input, &env_proj.to_string_lossy()).unwrap(),
            env_proj
        );
        let _ = std::fs::remove_dir_all(&env_proj);
        let _ = std::fs::remove_dir_all(&cwd_dir);
    }

    #[test]
    fn subdir_any_command_resolves_to_project_root() {
        // 子目录（含 .git 边界内）执行 status 等任意命令都应解析到项目根 state
        let root = std::env::temp_dir().join(format!("va-resolve-any-{}", std::process::id()));
        let sub = root.join("src/sub");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let mut st = state_with(task_with_criteria(1, 0));
        st.goal_id = "root-any".into();
        save_state(&root, &st).unwrap();
        assert_eq!(resolve_project_dir(&sub), root);
        assert_eq!(resolve_project_dir(&root), root);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn e2e_two_projects_isolated_under_concurrent_ops() {
        // 端到端：两个独立项目目录同时建 goal/并发写 evidence，互不写入对方 state；
        // 子目录操作落回各自项目根，不串台。
        let a = std::env::temp_dir().join(format!("va-e2e-a-{}", std::process::id()));
        let b = std::env::temp_dir().join(format!("va-e2e-b-{}", std::process::id()));
        for d in [&a, &b] {
            let _ = std::fs::remove_dir_all(d);
            std::fs::create_dir_all(d.join(".git")).unwrap();
            std::fs::create_dir_all(d.join("sub")).unwrap();
        }

        // 项目 A、B 各自 plan/start（直接调用 goal::run，模拟 CLI）
        assert_eq!(
            crate::goal::run(
                &a,
                &["plan".into(), "项目甲：cargo test 输出 1 passed".into()]
            )
            .unwrap(),
            0
        );
        assert_eq!(
            crate::goal::run(&b, &["plan".into(), "项目乙：status 输出 2 行指标".into()]).unwrap(),
            0
        );
        for (d, title) in [(&a, "task A"), (&b, "task B")] {
            let args: Vec<String> = vec![
                "task-add".into(),
                "--title".into(),
                title.into(),
                "--criteria".into(),
                "c1：cargo test 输出 1 passed;;c2：status 输出 2 行指标".into(),
                "--validate".into(),
                "true".into(),
                "--methodology".into(),
                "light".into(),
                "--kind".into(),
                "docs".into(),
                "--risk".into(),
                "low".into(),
            ];
            assert_eq!(crate::goal::run(d, &args).unwrap(), 0);
            assert_eq!(
                crate::goal::run(d, &["start".into(), "--turns".into(), "10".into()]).unwrap(),
                0
            );
        }
        // 子目录执行：A/sub 只写 A，B/sub 只写 B
        let ev_a: Vec<String> = vec![
            "evidence".into(),
            "--criterion".into(),
            "1".into(),
            "PROJA concurrent evidence written from subdir; cargo test passed exit 0".into(),
        ];
        let ev_b: Vec<String> = vec![
            "evidence".into(),
            "--criterion".into(),
            "1".into(),
            "PROJB concurrent evidence written from subdir; cargo test passed exit 0".into(),
        ];
        let da = a.join("sub");
        let db = b.join("sub");
        let h1 = std::thread::spawn(move || {
            for i in 0..5 {
                let mut v = ev_a.clone();
                v.last_mut().unwrap().push_str(&format!(" iter {i}"));
                crate::goal::run(&da, &v).unwrap();
            }
        });
        let h2 = std::thread::spawn(move || {
            for i in 0..5 {
                let mut v = ev_b.clone();
                v.last_mut().unwrap().push_str(&format!(" iter {i}"));
                crate::goal::run(&db, &v).unwrap();
            }
        });
        h1.join().unwrap();
        h2.join().unwrap();
        let sa = load_state(&a).unwrap();
        let sb = load_state(&b).unwrap();
        assert!(sa.mission.starts_with("项目甲"), "{}", sa.mission);
        assert!(sb.mission.starts_with("项目乙"), "{}", sb.mission);
        assert_eq!(sa.tasks[0].evidence.len(), 5);
        assert_eq!(sb.tasks[0].evidence.len(), 5);
        assert!(load_state(&a.join("sub")).is_none(), "子目录不应另建 state");
        assert!(load_state(&b.join("sub")).is_none(), "子目录不应另建 state");
        assert!(
            sa.tasks[0]
                .evidence
                .iter()
                .all(|e| e.note.contains("PROJA"))
        );
        assert!(
            sb.tasks[0]
                .evidence
                .iter()
                .all(|e| e.note.contains("PROJB"))
        );
        for d in [&a, &b] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn e2e_quality_gate_reject_accept_audit() {
        // 端到端质量门禁：临时项目 plan/task/start → 敷衍/重复/无锚点证据被拒 → 真实锚点证据接受 →
        // achieve 门禁按 validate 轮数 → audit 质量摘要可算。
        let d = std::env::temp_dir().join(format!("va-quality-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".git")).unwrap();
        // 准备一个存在的源文件路径锚点
        std::fs::write(d.join("anchor.txt"), "anchor file").unwrap();
        assert_eq!(
            crate::goal::run(&d, &["plan".into(), "quality gate e2e mission".into()]).unwrap(),
            0
        );
        let args: Vec<String> = vec![
            "task-add".into(),
            "--title".into(),
            "quality task".into(),
            "--criteria".into(),
            "c1：cargo test 输出 1 passed;;c2：status 输出 2 行指标".into(),
            "--validate".into(),
            "true".into(),
            "--methodology".into(),
            "light".into(),
            "--kind".into(),
            "docs".into(),
            "--risk".into(),
            "low".into(),
            "--min-validate-rounds".into(),
            "1".into(),
        ];
        assert_eq!(crate::goal::run(&d, &args).unwrap(), 0);
        assert_eq!(
            crate::goal::run(&d, &["start".into(), "--turns".into(), "10".into()]).unwrap(),
            0
        );
        // 敷衍证据被拒
        let bad: Vec<String> = vec![
            "evidence".into(),
            "--criterion".into(),
            "1".into(),
            "done".into(),
        ];
        assert!(crate::goal::run(&d, &bad).is_err(), "敷衍证据应被拒");
        // 无真实锚点长句被拒
        let no_anchor: Vec<String> = vec![
            "evidence".into(),
            "--criterion".into(),
            "1".into(),
            "全部仔细检查和验证过并且没有发现问题".into(),
        ];
        assert!(crate::goal::run(&d, &no_anchor).is_err(), "无锚点应被拒");
        // 真实锚点证据接受
        let ok1: Vec<String> = vec![
            "evidence".into(),
            "--criterion".into(),
            "1".into(),
            "anchor.txt 存在且实测 exit 0；cargo test --release 通过".into(),
        ];
        assert_eq!(crate::goal::run(&d, &ok1).unwrap(), 0);
        // 重复证据（同 criterion / 跨 criterion）被拒
        assert!(
            crate::goal::run(&d, &ok1).is_err(),
            "同 criterion 重复应被拒"
        );
        let dup2: Vec<String> = vec![
            "evidence".into(),
            "--criterion".into(),
            "2".into(),
            "anchor.txt 存在且实测 exit 0；cargo test --release 通过".into(),
        ];
        assert!(
            crate::goal::run(&d, &dup2).is_err(),
            "跨 criterion 复贴应被拒"
        );
        // c2 用独立有效证据接受
        let ok2: Vec<String> = vec![
            "evidence".into(),
            "--criterion".into(),
            "2".into(),
            "实测 cargo test --release 输出 78 passed 0 failed exit 0".into(),
        ];
        assert_eq!(crate::goal::run(&d, &ok2).unwrap(), 0);
        // audit 质量摘要
        let st = load_state(&d).unwrap();
        let a = build_audit(&st, 1000);
        assert_eq!(a.evidence_total, 2);
        assert_eq!(a.evidence_quality_pct, 100);
        assert_eq!(a.duplicate_evidence_total, 0);
        assert!(render_audit(&a).contains("质量摘要"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn regression_validate_failure_then_recovery_flow() {
        // 回归：validate 失败 → 重试计数/退避 → 修复后通过 → 重试态清零且可验收
        let dir = std::env::temp_dir().join(format!("va-reg-valfail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = state_with(Task {
            id: "T1".into(),
            title: "retry flow".into(),
            criteria: vec!["c1".into()],
            validate: "echo boom >&2; exit 1".into(),
            status: "active".into(),
            methodology: "standard".into(),
            kind: "fix".into(),
            risk: "high".into(),
            phases: vec![
                Phase {
                    name: "research".into(),
                    status: "passed".into(),
                    ..Default::default()
                },
                Phase {
                    name: "plan".into(),
                    status: "passed".into(),
                    ..Default::default()
                },
                Phase {
                    name: "implement".into(),
                    status: "passed".into(),
                    ..Default::default()
                },
                Phase {
                    name: "review".into(),
                    status: "passed".into(),
                    ..Default::default()
                },
                Phase {
                    name: "verify".into(),
                    status: "passed".into(),
                    ..Default::default()
                },
                Phase {
                    name: "retro".into(),
                    status: "passed".into(),
                    ..Default::default()
                },
            ],
            validate_passes: 0,
            evidence: vec![Evidence {
                ts: 1,
                criterion: 1,
                note: "anchor.txt 实测输出 exit 0".into(),
                auto: false,
            }],
            ..Default::default()
        });
        st.goal_id = "g-regval".into();
        st.lifecycle = L_PURSUING.into();
        save_state(&dir, &st).unwrap();
        // 第一次失败：cmd_achieve 应报具体错误并累计 fail_count
        let err = crate::goal::run(&dir, &["achieve".into()]).unwrap_err();
        assert!(err.contains("未通过"), "{err}");
        let s1 = load_state(&dir).unwrap();
        assert_eq!(s1.tasks[0].validate_fail_count, 1, "失败计数应累加");
        assert!(s1.tasks[0].validate_retry_after > now_secs() - 5);
        // 连续第二次失败：计数 2 且退避更久
        let _ = crate::goal::run(&dir, &["achieve".into()]);
        let s2 = load_state(&dir).unwrap();
        assert_eq!(s2.tasks[0].validate_fail_count, 2);
        // 修好 validate 后手动 achieve 成功：失败计数清零、validate_passes=1
        let mut st3 = load_state(&dir).unwrap();
        st3.tasks[0].validate = "true".into();
        st3.tasks[0].min_validate_rounds = 1;
        // 清掉旧证据让 validate 自动记 c1（auto 标记）再通过
        st3.tasks[0].evidence.clear();
        save_state(&dir, &st3).unwrap();
        let _ = crate::goal::run(&dir, &["achieve".into()]);
        let s3 = load_state(&dir).unwrap();
        assert_eq!(s3.tasks[0].validate_fail_count, 0, "成功后失败计数必须清零");
        assert_eq!(s3.tasks[0].validate_retry_after, 0);
        assert_eq!(s3.tasks[0].status, "achieved", "修好后应可验收");
        assert!(
            s3.tasks[0]
                .evidence
                .iter()
                .any(|e| e.auto && e.criterion == 1),
            "自动 c1 应带 auto"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn regression_hook_auto_achieve_blocked_by_bad_or_dup_evidence() {
        // 回归：hook 自动验收门禁——重复证据/无效证据不能让任务自动完成；
        // 输入旧 state 已有重复证据时 can_auto 的条件（task_evidence_errors 非空）必须拦住。
        let dir = std::env::temp_dir().join(format!("va-reg-autoach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("anchor.txt"), "x").unwrap();
        let mut t = task_with_criteria(2, 1);
        t.methodology = "light".into();
        t.kind = "docs".into();
        t.risk = "low".into();
        t.validate = "true".into();
        t.phases = vec![
            Phase {
                name: "implement".into(),
                status: "passed".into(),
                ..Default::default()
            },
            Phase {
                name: "verify".into(),
                status: "passed".into(),
                ..Default::default()
            },
        ];
        let same = "anchor.txt 实测 exit 0";
        t.evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: same.into(),
            auto: false,
        });
        t.evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: same.into(),
            auto: false,
        });
        t.validate_passes = 1;
        let errs = task_evidence_errors(&t, &dir);
        assert!(
            errs.iter().any(|e| e.contains("重复")),
            "重复证据必须被门禁拦住：{errs:?}"
        );
        // 无锚点证据也拦
        let mut t2 = task_with_criteria(1, 1);
        t2.evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "已经全部仔细检查并验证完毕".into(),
            auto: false,
        });
        assert!(
            !task_evidence_errors(&t2, &dir).is_empty(),
            "无真实锚点必须被拦"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn regression_state_lock_and_atomic_roundtrip_under_failures() {
        // 回归：连续写 state（模拟失败重试状态变更）后 JSON 完整且无残留 tmp 文件
        let dir = std::env::temp_dir().join(format!("va-reg-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = state_with(task_with_criteria(1, 2));
        st.goal_id = "g-reglock".into();
        st.lifecycle = L_PURSUING.into();
        save_state(&dir, &st).unwrap();
        for i in 0..5 {
            update_state(&dir, |s| {
                let t = &mut s.tasks[0];
                t.validate_fail_count += 1;
                t.validate_retry_after = 1000 + i as i64 * 60;
                t.last_validate_error = format!("fail {i} exit 2");
            })
            .unwrap();
        }
        let back = load_state(&dir).unwrap();
        assert_eq!(back.tasks[0].validate_fail_count, 5);
        assert_eq!(back.tasks[0].validate_retry_after, 1000 + 4 * 60);
        // 目标目录无 tmp 残留
        let leftovers: Vec<_> = std::fs::read_dir(goal_dir(&dir))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "不应残留临时文件：{:?}", leftovers);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn action_retry_backoff_and_reset() {
        // 退避纯函数
        assert_eq!(action_retry_backoff_secs(0), 0);
        assert_eq!(action_retry_backoff_secs(1), ACTION_RETRY_BASE_SECS);
        assert!(action_retry_backoff_secs(2) > action_retry_backoff_secs(1));
        assert_eq!(action_retry_backoff_secs(100), ACTION_RETRY_MAX_SECS);
        // 状态流转：失败累加+退避窗口、成功清零
        let mut st = state_with(task_with_criteria(1, 2));
        assert!(!action_in_backoff(&st, 1000));
        let fc1 = record_action_failure(&mut st, "rotate 重建会话失败：boom", 1000);
        assert_eq!(fc1, 1);
        assert_eq!(st.action_fail_count, 1);
        assert_eq!(st.action_retry_after, 1000 + ACTION_RETRY_BASE_SECS);
        assert!(st.last_action_error.contains("boom"));
        assert!(action_in_backoff(&st, 1000 + 1));
        assert!(!action_in_backoff(&st, st.action_retry_after + 1));
        let fc2 = record_action_failure(&mut st, "again", 2000);
        assert_eq!(fc2, 2);
        assert!(st.action_retry_after > 2000 + ACTION_RETRY_BASE_SECS);
        record_action_success(&mut st);
        assert_eq!(st.action_fail_count, 0);
        assert_eq!(st.action_retry_after, 0);
        assert!(st.last_action_error.is_empty());
        // 老 state（无新字段）JSON 兼容
        let mut v = serde_json::to_value(&st).unwrap();
        v.as_object_mut().unwrap().remove("action_fail_count");
        v.as_object_mut().unwrap().remove("action_retry_after");
        v.as_object_mut().unwrap().remove("last_action_error");
        let old: GoalState = serde_json::from_str(&v.to_string()).unwrap();
        assert_eq!(old.action_fail_count, 0);
        assert_eq!(old.action_retry_after, 0);
        // status 展示重试行
        st.action_fail_count = 2;
        st.action_retry_after = 1000 + 300;
        let txt = render_status(&st, 1000);
        assert!(txt.contains("重试：动作失败 2 次"), "{txt}");
    }

    #[test]
    fn kickoff_and_human_attach_subcommands_drive_state() {
        let dir = std::env::temp_dir().join(format!(
            "vg-kickoff-{}-{}",
            std::process::id(),
            crate::util::now_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dstr = dir.to_string_lossy().to_string();
        let sv = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // 无 goal：kickoff 无输出、human-attach 无动作
        let out = run(&dir, &sv(&["kickoff", "--dir", &dstr])).unwrap();
        assert_eq!(out, 0);
        assert!(
            run(
                &dir,
                &sv(&["human-attach", "--dir", &dstr, "--session", "s"])
            )
            .is_ok()
        );
        // 建一个 pursuing 的 goal
        let mut task = task_with_criteria(1, 1);
        task.status = "active".into();
        task.title = "实现 X".into();
        let mut st = state_with(task);
        st.goal_id = "g-kick".into();
        save_state(&dir, &st).unwrap();
        assert!(kickoff_if_pursuing(&dir).unwrap().contains("实现 X"));
        // human-attach --dry-run 不改 state
        run(&dir, &sv(&["human-attach", "--dir", &dstr, "--dry-run"])).unwrap();
        assert_eq!(load_state(&dir).unwrap().lifecycle, L_PURSUING);
        // 正常 human-attach 暂停为 human-attached
        run(
            &dir,
            &sv(&["human-attach", "--dir", &dstr, "--session", "va-x-1"]),
        )
        .unwrap();
        let after = load_state(&dir).unwrap();
        assert_eq!(after.lifecycle, L_PAUSED);
        assert_eq!(after.paused_by, "human-attached");
        assert!(kickoff_if_pursuing(&dir).is_none());
        // human-detach 恢复 pursuing
        run(&dir, &sv(&["human-detach", "--dir", &dstr])).unwrap();
        assert_eq!(load_state(&dir).unwrap().lifecycle, L_PURSUING);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn goal_hook_matcher_handles_old_and_new_commands() {
        for c in [
            "'/x/vibe-goal' hook",
            "'/home/u/.local/bin/vibe-goal' hook",
            "'/x/vibe-anchor' goal hook",
            "'/home/u/.local/bin/vibe-goal' session-start",
            "'/x/vibe-anchor' goal session-start",
        ] {
            assert!(is_goal_hook_cmd(c), "应识别为 goal hook: {c}");
        }
        for c in ["echo hi", "'/usr/bin/other' hook", "vibe-anchor ensure", ""] {
            assert!(!is_goal_hook_cmd(c), "不应识别为 goal hook: {c}");
        }
        // remove_stop_hook 同时清掉 Stop 与 SessionStart（旧/新命令都清）
        let sp = std::env::temp_dir().join(format!("vg-hooks-{}.json", std::process::id()));
        std::fs::write(
            &sp,
            serde_json::to_string_pretty(&serde_json::json!({
                "hooks": {
                    "Stop": [{"matcher": "", "hooks": [{"type": "command", "command": "'/x/vibe-anchor' goal hook", "timeout": 130}]}],
                    "SessionStart": [{"matcher": "", "hooks": [{"type": "command", "command": "'/x/vibe-anchor' goal session-start", "timeout": 10}]}]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(remove_stop_hook(&sp).unwrap());
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&sp).unwrap()).unwrap();
        assert!(v["hooks"]["Stop"].as_array().unwrap().is_empty());
        assert!(v["hooks"]["SessionStart"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_file(&sp);
    }

    #[test]
    fn goal_state_dir_respects_override() {
        // 不设 env 时默认 ~/.local/state/vibe-goal
        let p = crate::launch::goal_state_dir();
        assert!(p.ends_with("vibe-goal"), "{}", p.display());
    }

    #[test]
    fn session_storage_isolated_by_session_id() {
        let dir = std::env::temp_dir().join(format!("vg-sess-iso-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = state_with(task_with_criteria(1, 2));
        a.goal_id = "g-a".into();
        a.mission = "会话A目标".into();
        let mut b = state_with(task_with_criteria(1, 2));
        b.goal_id = "g-b".into();
        b.mission = "会话B目标".into();
        save_state_for(&dir, "aaaa-1111", &a).unwrap();
        save_state_for(&dir, "bbbb-2222", &b).unwrap();
        // 路径按 session_id 分目录
        assert_eq!(
            state_path_for(&dir, "aaaa-1111"),
            dir.join(".vibe-anchor/goal/sessions/aaaa-1111/state.json")
        );
        assert_eq!(
            goal_dir_for(&dir, "bbbb-2222"),
            dir.join(".vibe-anchor/goal/sessions/bbbb-2222")
        );
        // 各自读回自己的 goal，互不覆盖
        assert_eq!(load_state_for(&dir, "aaaa-1111").unwrap().goal_id, "g-a");
        assert_eq!(load_state_for(&dir, "bbbb-2222").unwrap().goal_id, "g-b");
        assert!(load_state_for(&dir, "cccc-3333").is_none());
        // update_state_for 只改目标会话，锁也按会话隔离
        update_state_for(&dir, "aaaa-1111", |st| st.budget.turns_used = 9).unwrap();
        assert_eq!(
            load_state_for(&dir, "aaaa-1111").unwrap().budget.turns_used,
            9
        );
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().budget.turns_used,
            0
        );
        // with_project_lock_for 按会话持有锁并执行
        let v = with_project_lock_for(&dir, "bbbb-2222", || Ok(42)).unwrap();
        assert_eq!(v, 42);
        // 枚举项目下所有会话 state
        let all = list_session_states(&dir);
        assert_eq!(
            all.len(),
            2,
            "{:?}",
            all.iter().map(|x| &x.0).collect::<Vec<_>>()
        );
        assert!(
            all.iter()
                .any(|(s, st)| s == "aaaa-1111" && st.goal_id == "g-a")
        );
        assert!(
            all.iter()
                .any(|(s, st)| s == "bbbb-2222" && st.goal_id == "g-b")
        );
        // 线程级会话覆盖：goal_dir/load_state/save_state/update_state 都路由到覆盖的会话
        {
            let _g = apply_session_override(Some("bbbb-2222".into()));
            assert_eq!(current_session_id(), "bbbb-2222");
            assert_eq!(goal_dir(&dir), goal_dir_for(&dir, "bbbb-2222"));
            assert_eq!(load_state(&dir).unwrap().goal_id, "g-b");
            update_state(&dir, |st| st.budget.turns_used = 3).unwrap();
            assert_eq!(
                load_state_for(&dir, "bbbb-2222").unwrap().budget.turns_used,
                3
            );
            assert_eq!(
                load_state_for(&dir, "aaaa-1111").unwrap().budget.turns_used,
                9
            );
        }
        // 覆盖撤销后不残留
        assert_eq!(current_session_id(), "");
        // 会话 ID 规范化：空 → default；非法字符转 '_'；不越界
        assert_eq!(normalize_session_id(""), "default");
        assert_eq!(normalize_session_id("  "), "default");
        assert_eq!(normalize_session_id("../x/y"), ".._x_y");
        assert_eq!(normalize_session_id(".."), "default");
        assert_eq!(normalize_session_id("."), "default");
        assert_eq!(
            goal_dir_for(&dir, ""),
            dir.join(".vibe-anchor/goal/sessions/default")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_state_migrates_to_owner_session_only() {
        let dir = std::env::temp_dir().join(format!("vg-sess-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let gd = root_goal_dir(&dir);
        std::fs::create_dir_all(&gd).unwrap();
        let mut old = state_with(task_with_criteria(1, 0));
        old.goal_id = "g-legacy".into();
        old.session_id = "owner-1234".into();
        old.lifecycle = L_PURSUING.into();
        std::fs::write(
            gd.join("state.json"),
            serde_json::to_string_pretty(&old).unwrap(),
        )
        .unwrap();
        std::fs::write(gd.join("report.md"), "legacy report\n").unwrap();
        // 其他会话访问：既读不到旧 goal，也不动旧文件
        assert!(load_state_for(&dir, "other-9999").is_none());
        assert!(
            gd.join("state.json").is_file(),
            "非归属会话不得迁移旧 state"
        );
        // 归属会话首次访问：迁移到 sessions/<sid>/，旧文件被移走，文档产物一并迁移
        let got = load_state_for(&dir, "owner-1234").unwrap();
        assert_eq!(got.goal_id, "g-legacy");
        assert_eq!(got.session_id, "owner-1234");
        assert!(
            !gd.join("state.json").exists(),
            "迁移后旧 state.json 应移除"
        );
        assert_eq!(
            state_path_for(&dir, "owner-1234"),
            dir.join(".vibe-anchor/goal/sessions/owner-1234/state.json")
        );
        assert!(state_path_for(&dir, "owner-1234").is_file());
        assert!(
            dir.join(".vibe-anchor/goal/sessions/owner-1234/report.md")
                .is_file()
        );
        // 迁移后其他会话仍然看不到，且各自新会话落到自己的目录
        assert!(load_state_for(&dir, "other-9999").is_none());
        let mut nb = state_with(task_with_criteria(1, 0));
        nb.goal_id = "g-other".into();
        nb.session_id = "other-9999".into();
        save_state_for(&dir, "other-9999", &nb).unwrap();
        assert_eq!(
            load_state_for(&dir, "other-9999").unwrap().goal_id,
            "g-other"
        );
        assert_eq!(
            load_state_for(&dir, "owner-1234").unwrap().goal_id,
            "g-legacy"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hook_and_session_start_only_drive_own_session() {
        let dir = std::env::temp_dir().join(format!("vg-hook-sess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = state_with(task_with_criteria(1, 2));
        a.goal_id = "g-a".into();
        a.lifecycle = L_PURSUING.into();
        a.session_id = "aaaa-1111".into();
        // bound_tmux_session 留空以兼容宿主测试环境里任意 VIBE_ANCHOR_SESSION
        save_state_for(&dir, "aaaa-1111", &a).unwrap();
        let mut b = state_with(task_with_criteria(1, 2));
        b.goal_id = "g-b".into();
        b.lifecycle = L_PURSUING.into();
        b.session_id = "bbbb-2222".into();
        save_state_for(&dir, "bbbb-2222", &b).unwrap();
        // 会话 B 的 Stop hook：只驱动 B，不碰 A
        let input_b = HookInput {
            session_id: "bbbb-2222".into(),
            cwd: dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        let _ = cmd_hook_with_input_env(&input_b, "").unwrap();
        let sa = load_state_for(&dir, "aaaa-1111").unwrap();
        let sb = load_state_for(&dir, "bbbb-2222").unwrap();
        assert_eq!(sa.session_id, "aaaa-1111", "B 的 hook 不得重绑 A 的会话");
        assert_eq!(sa.budget.turns_used, 0, "B 的 hook 不得驱动 A 的 goal");
        assert_eq!(sa.consecutive_blocks, 0);
        assert_eq!(sb.budget.turns_used, 1, "B 的 hook 应驱动 B 自己的 goal");
        // 会话 C（同项目无 goal）的 Stop hook / SessionStart：必须直接退出，不驱动也不注入 A/B
        let input_c = HookInput {
            session_id: "cccc-3333".into(),
            cwd: dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        assert_eq!(cmd_hook_with_input_env(&input_c, "").unwrap(), 0);
        assert_eq!(session_start_context_env(&input_c, "").unwrap(), None);
        assert_eq!(
            load_state_for(&dir, "aaaa-1111").unwrap().budget.turns_used,
            0
        );
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().budget.turns_used,
            1
        );
        assert!(load_state_for(&dir, "cccc-3333").is_none());
        // A 的 SessionStart 只注入 A 的上下文
        let input_a = HookInput {
            session_id: "aaaa-1111".into(),
            cwd: dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        let ctx_a = session_start_context_env(&input_a, "").unwrap().unwrap();
        assert!(ctx_a.contains("T1"), "{ctx_a}");
        // 无 session_id 的 hook 直接退出（不能靠回退误驱动任何会话）
        let input_none = HookInput {
            cwd: dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        assert_eq!(cmd_hook_with_input_env(&input_none, "").unwrap(), 0);
        assert_eq!(session_start_context_env(&input_none, "").unwrap(), None);
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().budget.turns_used,
            1
        );
        // 两会话并行 hook 互不干扰（各自锁各自会话目录、各自计数）
        let d1 = dir.clone();
        let h1 = std::thread::spawn(move || {
            let g = apply_session_override(Some("aaaa-1111".into()));
            with_project_lock(&d1, || {
                update_state(&d1, |st| st.budget.turns_used += 1)?;
                Ok(())
            })?;
            drop(g);
            Ok::<(), String>(())
        });
        let d2 = dir.clone();
        let h2 = std::thread::spawn(move || {
            let g = apply_session_override(Some("bbbb-2222".into()));
            with_project_lock(&d2, || {
                update_state(&d2, |st| st.budget.turns_used += 1)?;
                Ok(())
            })?;
            drop(g);
            Ok::<(), String>(())
        });
        h1.join().unwrap().unwrap();
        h2.join().unwrap().unwrap();
        assert_eq!(
            load_state_for(&dir, "aaaa-1111").unwrap().budget.turns_used,
            1
        );
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().budget.turns_used,
            2
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hook_claims_rotated_cleared_session_only_same_tmux() {
        let dir = std::env::temp_dir().join(format!("vg-hook-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // rotate 后的状态：session_id 清空、handoff_pending，绑定到旧 tmux 会话 va-old-1
        let mut st = state_with(task_with_criteria(1, 1));
        st.goal_id = "g-rot".into();
        st.lifecycle = L_PURSUING.into();
        st.session_id.clear();
        st.bound_tmux_session = "va-old-1".into();
        st.handoff_pending = true;
        save_state_for(&dir, "old-sid-0001", &st).unwrap();
        // 不同 tmux 会话（即使 session_id 为空）的 hook 认领不到。
        // hook 会读宿主 VIBE_ANCHOR_SESSION：先把它固定成另一个 tmux 会话（空则设为无关值），
        // 结束后恢复，避免宿主存在/不存在该 env 时断言时好时坏。
        let _other_tmux = apply_tmux_override(Some("va-other-9".into()));
        let input_other = HookInput {
            session_id: "new-other-0002".into(),
            cwd: dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        assert_eq!(cmd_hook_with_input_env(&input_other, "").unwrap(), 0);
        assert!(!state_path_for(&dir, "new-other-0002").is_file());
        assert!(state_path_for(&dir, "old-sid-0001").is_file());
        drop(_other_tmux);
        // 同 tmux 的新会话：认领并迁移到自己的会话目录，旧目录移除
        let _g = apply_session_override(Some("new-sid-0003".into()));
        // 用 env 为空（单测 VIBE_ANCHOR_SESSION 可能未设）匹配 bound 为空时的语义：
        let claimed = claim_cleared_session_for_hook(&dir, "new-sid-0003", "va-old-1");
        assert_eq!(claimed.as_deref(), Some("old-sid-0001"));
        let got = load_state_for(&dir, "new-sid-0003").unwrap();
        assert_eq!(got.session_id, "new-sid-0003");
        assert_eq!(got.goal_id, "g-rot");
        assert!(!state_path_for(&dir, "old-sid-0001").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn cli_subcommands_isolated_by_session_id_and_clear_only_current() {
        let dir = std::env::temp_dir().join(format!("vg-cli-sess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sv = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };

        // 会话 A 与 B 在同一项目各自 plan / task-add / start，互不覆盖
        let run_a = |a: &[&str]| run(&dir, &sv(&[&["--session-id", "aaaa-1111"], a].concat()));
        let run_b = |a: &[&str]| run(&dir, &sv(&[&["--session-id=bbbb-2222"], a].concat()));
        assert_eq!(
            run_a(&["plan", "任务甲：cargo test 输出 1 passed"]).unwrap(),
            0
        );
        assert_eq!(
            run_b(&[
                "plan",
                "任务乙：src/goal.rs:1 实测 `cargo test` 输出 2 passed 与 2 行指标"
            ])
            .unwrap(),
            0
        );
        assert_eq!(
            run_a(&[
                "task-add",
                "--title",
                "TA",
                "--criteria",
                "ca：cargo test 输出 1 passed",
                "--validate",
                "true",
                "--methodology",
                "standard"
            ])
            .unwrap(),
            0
        );
        assert_eq!(
            run_b(&[
                "task-add",
                "--title",
                "TB",
                "--criteria",
                "cb：src/goal.rs:1 实测 `cargo test` 输出 2 passed",
                "--validate",
                "true",
                "--methodology",
                "standard"
            ])
            .unwrap(),
            0
        );
        assert_eq!(run_a(&["start"]).unwrap(), 0);
        assert_eq!(run_b(&["start"]).unwrap(), 0);
        let sa = load_state_for(&dir, "aaaa-1111").unwrap();
        let sb = load_state_for(&dir, "bbbb-2222").unwrap();
        assert!(sa.mission.starts_with("任务甲"), "{}", sa.mission);
        assert!(sb.mission.starts_with("任务乙"), "{}", sb.mission);
        assert_eq!(sa.session_id, "aaaa-1111");
        assert_eq!(sb.session_id, "bbbb-2222");
        assert_eq!(sa.tasks[0].title, "TA");
        assert_eq!(sb.tasks[0].title, "TB");

        // evidence / finish 各自只作用于自己的会话（先 finish B，A 仍是 pursuing 且无证据）
        assert_eq!(
            run_b(&[
                "evidence",
                "--criterion",
                "1",
                "src/goal.rs:1 实测 `cargo test` 输出 2 passed"
            ])
            .unwrap(),
            0
        );
        assert_eq!(
            load_state_for(&dir, "aaaa-1111").unwrap().tasks[0]
                .evidence
                .len(),
            0
        );
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().tasks[0]
                .evidence
                .len(),
            1
        );
        assert_eq!(run_b(&["finish"]).unwrap(), 0);
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().lifecycle,
            L_ACHIEVED
        );
        let sa = load_state_for(&dir, "aaaa-1111").unwrap();
        assert_eq!(sa.lifecycle, L_PURSUING, "B finish 不得影响 A");
        assert_eq!(sa.tasks[0].evidence.len(), 0);
        assert!(
            goal_dir_for(&dir, "bbbb-2222")
                .join("review-T1.md")
                .is_file()
        );
        assert!(
            !goal_dir_for(&dir, "aaaa-1111")
                .join("review-T1.md")
                .exists()
        );

        assert_eq!(
            run_a(&[
                "evidence",
                "--criterion",
                "1",
                "src/goal.rs:1 实测 `cargo test` 输出 1 passed"
            ])
            .unwrap(),
            0
        );
        assert_eq!(run_a(&["finish"]).unwrap(), 0);
        assert_eq!(
            load_state_for(&dir, "aaaa-1111").unwrap().lifecycle,
            L_ACHIEVED
        );
        assert!(
            goal_dir_for(&dir, "aaaa-1111")
                .join("review-T1.md")
                .is_file()
        );

        // clear 只清当前会话
        assert_eq!(
            run(&dir, &sv(&["clear", "--session-id", "bbbb-2222"])).unwrap(),
            0
        );
        assert!(!goal_dir_for(&dir, "bbbb-2222").exists());
        assert!(
            state_path_for(&dir, "aaaa-1111").is_file(),
            "clear B 不得清掉 A"
        );
        // clear 不存在的会话：不删其他会话，也不创建空目录
        assert_eq!(
            run(&dir, &sv(&["clear", "--session-id", "cccc-3333"])).unwrap(),
            0
        );
        assert!(state_path_for(&dir, "aaaa-1111").is_file());
        assert!(
            !session_goal_dir(&dir, "cccc-3333").exists(),
            "clear 不得留下空会话目录"
        );
        assert_eq!(
            run(&dir, &sv(&["clear", "--session-id", "aaaa-1111"])).unwrap(),
            0
        );
        assert!(!state_path_for(&dir, "aaaa-1111").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn pane_for(session: &str, dir: &str) -> crate::tmux::PaneInfo {
        crate::tmux::PaneInfo {
            session: session.into(),
            va_dir: dir.into(),
            va_mode: "auto".into(),
            ..Default::default()
        }
    }

    #[test]
    fn locate_goal_session_matches_by_tmux_and_refuses_ambiguity() {
        let dir = std::env::temp_dir().join(format!("vg-locate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = state_with(task_with_criteria(1, 1));
        a.goal_id = "g-a".into();
        a.lifecycle = L_PURSUING.into();
        a.bound_tmux_session = "va-a-1".into();
        save_state_for(&dir, "aaaa-1111", &a).unwrap();
        let mut b = state_with(task_with_criteria(1, 1));
        b.goal_id = "g-b".into();
        b.lifecycle = L_PURSUING.into();
        b.bound_tmux_session = "va-b-1".into();
        save_state_for(&dir, "bbbb-2222", &b).unwrap();
        // 显式 sid 精确命中（直路径）
        assert_eq!(
            locate_goal_session(&dir, "aaaa-1111", "", "").unwrap(),
            "aaaa-1111"
        );
        assert_eq!(
            locate_goal_session(&dir, "bbbb-2222", "", "").unwrap(),
            "bbbb-2222"
        );
        // 显式 sid 不存在：绝不回退到别的会话
        let e = locate_goal_session(&dir, "cccc-3333", "", "").unwrap_err();
        assert!(
            e.contains("cccc-3333") && e.contains("不会读写其他会话"),
            "{e}"
        );
        // --session 按 bound_tmux_session 定位
        assert_eq!(
            locate_goal_session(&dir, "", "va-a-1", "").unwrap(),
            "aaaa-1111"
        );
        assert_eq!(
            locate_goal_session(&dir, "", "va-b-1", "").unwrap(),
            "bbbb-2222"
        );
        // 未绑定/未知 tmux、多会话无定位 → 拒绝并列清单
        let e = locate_goal_session(&dir, "", "va-x-1", "").unwrap_err();
        assert!(
            e.contains("2 个会话") && e.contains("aaaa-1111") && e.contains("bbbb-2222"),
            "{e}"
        );
        // rotate 后 state 目录仍挂旧 sid、但 tmux 会话绑定未变：显式 sid miss 时按 tmux 兜底
        assert_eq!(
            locate_goal_session(&dir, "new-sid-9999", "va-b-1", "").unwrap(),
            "bbbb-2222"
        );
        // proc_sid 兜底
        assert_eq!(
            locate_goal_session(&dir, "", "", "aaaa-1111").unwrap(),
            "aaaa-1111"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locate_goal_session_single_refuses_other_tmux() {
        let dir = std::env::temp_dir().join(format!("vg-locate-one-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = state_with(task_with_criteria(1, 1));
        a.goal_id = "g-only".into();
        a.lifecycle = L_PURSUING.into();
        a.bound_tmux_session = "va-a-1".into();
        save_state_for(&dir, "aaaa-1111", &a).unwrap();
        // 唯一 goal 但已绑定别的 tmux 会话：不能算给当前会话
        let e = locate_goal_session(&dir, "", "va-other-1", "").unwrap_err();
        assert!(e.contains("va-a-1") && e.contains("va-other-1"), "{e}");
        // 同绑定的 tmux / 未指定 tmux（旧 CLI 兼容）仍可用
        assert_eq!(
            locate_goal_session(&dir, "", "va-a-1", "").unwrap(),
            "aaaa-1111"
        );
        assert_eq!(locate_goal_session(&dir, "", "", "").unwrap(), "aaaa-1111");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kickoff_and_human_attach_detach_are_per_session() {
        let dir = std::env::temp_dir().join(format!("vg-kick-sess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dstr = dir.to_string_lossy().to_string();
        let sv = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut ta = task_with_criteria(1, 1);
        ta.title = "任务A".into();
        let mut a = state_with(ta);
        a.goal_id = "g-a".into();
        a.lifecycle = L_PURSUING.into();
        a.stop_hook_driver = true;
        a.session_id = "aaaa-1111".into();
        a.bound_tmux_session = "va-a-1".into();
        save_state_for(&dir, "aaaa-1111", &a).unwrap();
        let mut tb = task_with_criteria(1, 1);
        tb.title = "任务B".into();
        let mut b = state_with(tb);
        b.goal_id = "g-b".into();
        b.lifecycle = L_PURSUING.into();
        b.stop_hook_driver = true;
        b.session_id = "bbbb-2222".into();
        b.bound_tmux_session = "va-b-1".into();
        save_state_for(&dir, "bbbb-2222", &b).unwrap();

        // kickoff：只输出目标会话的任务；多会话无定位不输出（不误读）
        assert!(
            kickoff_if_pursuing_for(&dir, "aaaa-1111")
                .unwrap()
                .contains("任务A")
        );
        assert!(
            kickoff_if_pursuing_for(&dir, "bbbb-2222")
                .unwrap()
                .contains("任务B")
        );
        assert!(
            !kickoff_if_pursuing_for(&dir, "aaaa-1111")
                .unwrap()
                .contains("任务B")
        );
        // CLI --session 定位：B 只出任务B
        let out = run(
            &dir,
            &sv(&["kickoff", "--dir", &dstr, "--session", "va-b-1"]),
        )
        .unwrap();
        assert_eq!(out, 0);
        // --pid 取不到时（0）不影响按 --session 定位
        // human-attach 只暂停 B，A 保持 pursuing
        run(
            &dir,
            &sv(&["human-attach", "--dir", &dstr, "--session", "va-b-1"]),
        )
        .unwrap();
        let sa = load_state_for(&dir, "aaaa-1111").unwrap();
        let sb = load_state_for(&dir, "bbbb-2222").unwrap();
        assert_eq!(sa.lifecycle, L_PURSUING, "暂停 B 不得影响 A");
        assert_eq!(sa.paused_by, "");
        assert_eq!(sb.lifecycle, L_PAUSED);
        assert_eq!(sb.paused_by, "human-attached");
        // human-detach 用 --session 只恢复 B
        run(
            &dir,
            &sv(&["human-detach", "--dir", &dstr, "--session", "va-b-1"]),
        )
        .unwrap();
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().lifecycle,
            L_PURSUING
        );
        assert_eq!(
            load_state_for(&dir, "aaaa-1111").unwrap().lifecycle,
            L_PURSUING
        );
        // human-detach 用 --session-id 指向 A：B 暂停状态不受影响
        run(
            &dir,
            &sv(&["human-attach", "--dir", &dstr, "--session-id", "bbbb-2222"]),
        )
        .unwrap();
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().lifecycle,
            L_PAUSED
        );
        assert_eq!(
            load_state_for(&dir, "aaaa-1111").unwrap().lifecycle,
            L_PURSUING
        );
        // 指向不存在会话：不误恢复 B
        run(
            &dir,
            &sv(&["human-detach", "--dir", &dstr, "--session-id", "cccc-3333"]),
        )
        .unwrap();
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().lifecycle,
            L_PAUSED
        );
        // 正确按 A 的会话 detach：只影响 A（A 本就没暂停），B 仍 paused
        run(
            &dir,
            &sv(&["human-detach", "--dir", &dstr, "--session-id", "aaaa-1111"]),
        )
        .unwrap();
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().lifecycle,
            L_PAUSED
        );
        // --session 指向别的 tmux 会话（va-x-1）时 human-attach 不暂停任何会话（B 保持 paused）
        run(
            &dir,
            &sv(&["human-detach", "--dir", &dstr, "--session-id", "bbbb-2222"]),
        )
        .unwrap();
        run(
            &dir,
            &sv(&["human-attach", "--dir", &dstr, "--session", "va-x-1"]),
        )
        .unwrap();
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().lifecycle,
            L_PURSUING
        );
        assert_eq!(
            load_state_for(&dir, "aaaa-1111").unwrap().lifecycle,
            L_PURSUING
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotate_per_session_handoff_and_refusals() {
        let dir = std::env::temp_dir().join(format!("vg-rot-sess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sv = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut a = state_with(task_with_criteria(1, 1));
        a.goal_id = "g-a".into();
        a.lifecycle = L_PURSUING.into();
        a.bound_tmux_session = "va-a-1".into();
        save_state_for(&dir, "aaaa-1111", &a).unwrap();
        let mut b = state_with(task_with_criteria(1, 1));
        b.goal_id = "g-b".into();
        b.lifecycle = L_PURSUING.into();
        b.bound_tmux_session = "va-b-1".into();
        save_state_for(&dir, "bbbb-2222", &b).unwrap();
        // 多会话且未指定会话：拒绝并列清单
        let e = run(&dir, &sv(&["rotate"])).unwrap_err();
        assert!(
            e.contains("2 个会话") && e.contains("aaaa-1111") && e.contains("bbbb-2222"),
            "{e}"
        );
        // 显式 sid 不存在：拒绝
        let e = run(&dir, &sv(&["rotate", "--session-id", "cccc-3333"])).unwrap_err();
        assert!(e.contains("cccc-3333") && e.contains("没有 goal"), "{e}");
        // 指定了不匹配的 --session（跨会话）：拒绝，不动任何 state
        let e = run(
            &dir,
            &sv(&["rotate", "--session-id", "aaaa-1111", "--session", "va-b-1"]),
        )
        .unwrap_err();
        assert!(
            e.contains("找不到会话") || e.contains("不一致") || e.contains("不在 tmux"),
            "{e}"
        );
        // 不动任何 state
        assert_eq!(
            load_state_for(&dir, "aaaa-1111").unwrap().lifecycle,
            L_PURSUING
        );
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().lifecycle,
            L_PURSUING
        );
        // handoff 写到各自会话目录
        let p = write_handoff_for(&dir, "aaaa-1111", &a, 1000).unwrap();
        assert!(
            p.ends_with(".vibe-anchor/goal/sessions/aaaa-1111/handoff.md"),
            "{}",
            p.display()
        );
        assert!(!goal_dir_for(&dir, "bbbb-2222").join("handoff.md").exists());
        // handoff_pending 时 kickoff 指向本会话的 handoff.md
        a.handoff_pending = true;
        a.stop_hook_driver = true;
        save_state_for(&dir, "aaaa-1111", &a).unwrap();
        let k = kickoff_if_pursuing_for(&dir, "aaaa-1111").unwrap();
        assert!(
            k.contains(".vibe-anchor/goal/sessions/aaaa-1111/handoff.md"),
            "{k}"
        );
        // 开工提示也带走文档落盘约定（紧凑短语版），且不显著膨胀
        assert!(
            k.contains("docs/<类别>/") && k.contains("docs/README.md"),
            "{k}"
        );
        assert!(
            k.chars().count() < 1200,
            "kickoff 过长：{}",
            k.chars().count()
        );
        let kb = kickoff_if_pursuing_for(&dir, "bbbb-2222").unwrap();
        assert!(!kb.contains("sessions/aaaa-1111"), "{kb}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watchdog_pending_expands_multiple_sessions_and_picks_own_pane() {
        let dir = std::env::temp_dir().join(format!("vg-wd-sess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dstr = dir.to_string_lossy().to_string();
        let mut a = state_with(task_with_criteria(1, 1));
        a.goal_id = "g-a".into();
        a.lifecycle = L_PURSUING.into();
        a.stop_hook_driver = true;
        a.bound_tmux_session = "va-a-1".into();
        save_state_for(&dir, "aaaa-1111", &a).unwrap();
        let mut b = state_with(task_with_criteria(1, 1));
        b.goal_id = "g-b".into();
        b.lifecycle = L_PURSUING.into();
        b.stop_hook_driver = true;
        b.bound_tmux_session = "va-b-1".into();
        save_state_for(&dir, "bbbb-2222", &b).unwrap();
        let panes = vec![
            pane_for("va-a-1", &dstr),
            pane_for("va-b-1", &dstr),
            pane_for("va-other-1", "/elsewhere"),
        ];
        let mut seen: Vec<String> = Vec::new();
        let first = watchdog_pending_sessions(&dstr, "va-a-1", &panes, &mut seen);
        assert_eq!(first.len(), 2, "同目录两个会话都要驱动（不按目录去重）");
        let mut got: Vec<(String, String, String)> = first
            .iter()
            .map(|(sid, g, p, target)| {
                (
                    sid.clone(),
                    g.goal_id.clone(),
                    p.as_ref().map(|p| p.session.clone()).unwrap_or_default() + "|" + target,
                )
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                ("aaaa-1111".into(), "g-a".into(), "va-a-1|va-a-1".into()),
                ("bbbb-2222".into(), "g-b".into(), "va-b-1|va-b-1".into()),
            ]
        );
        // 同一 registry 的第二条记录不会重复处理同一 (dir, sid)
        let second = watchdog_pending_sessions(&dstr, "va-b-1", &panes, &mut seen);
        assert!(second.is_empty(), "按 (dir, session_id) 去重");
        // pane 与 goal 绑定交叉：A 的 goal 永远选 va-a-1，不选 va-b-1
        let (pane, target) = watchdog_resolve_target("va-a-1", &dstr, "aaaa-1111", &a, &panes);
        assert_eq!(pane.unwrap().session, "va-a-1");
        assert_eq!(target, "va-a-1");
        // 绑定会话不在 tmux：pane=None 但 target 仍是绑定的会话名（不落到兄弟会话）
        let (pane, target) =
            watchdog_resolve_target("va-a-1", &dstr, "aaaa-1111", &a, &[panes[1].clone()]);
        assert!(pane.is_none());
        assert_eq!(target, "va-a-1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 从测试二进制路径出发，找到同一 target 目录下已构建的 vibe-goal CLI。
    ///
    /// cargo 把测试可执行文件放在两类位置：`target/<profile>/deps/` 或
    /// `target/<profile>/build/<pkg>/<hash>/out/`。target 目录本身不一定有 `deps/`
    /// （较新的 cargo 在树外 target 下根本不建它），所以不能靠 `deps/`+`build/` 判归属，
    /// 而是逐级向上直到找到含 `release/` 或 `debug/` 的 target 根（或目录名就叫
    /// `release|debug`），再取其中 `<profile>/vibe-goal`。找不到返回 None，由调用方报错。
    fn cli_binary_near(exe: &std::path::Path) -> Option<std::path::PathBuf> {
        let mut dir = exe.parent();
        while let Some(d) = dir {
            let name = d.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == "release" || name == "debug" {
                let bin = d.join("vibe-goal");
                if bin.is_file() {
                    return Some(bin);
                }
            }
            for prof in ["release", "debug"] {
                let bin = d.join(prof).join("vibe-goal");
                if bin.is_file() {
                    return Some(bin);
                }
            }
            dir = d.parent();
        }
        None
    }

    #[test]
    fn cli_binary_near_handles_deps_and_build_out_layouts() {
        // 两种 cargo 测试可执行文件位置都要能找到同一 profile 目录下的 CLI。
        let root = std::env::temp_dir().join(format!("vg-clibin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // 形态一：target/release/deps/<test>，target 根下有 release/。
        let prof = root.join("release");
        std::fs::create_dir_all(prof.join("deps")).unwrap();
        std::fs::write(prof.join("vibe-goal"), b"#!/bin/sh\n").unwrap();
        let from_deps = prof.join("deps/vibe_goal-abc");
        assert_eq!(cli_binary_near(&from_deps), Some(prof.join("vibe-goal")));
        // 形态二：target/release/build/pkg/hash/out/<test>（目录名直接是 release）。
        std::fs::create_dir_all(prof.join("build/pkg/hash/out")).unwrap();
        let from_out = prof.join("build/pkg/hash/out/vibe_goal-abc");
        assert_eq!(cli_binary_near(&from_out), Some(prof.join("vibe-goal")));
        // 形态三：CI 的树外形态 —— 测试文件在 target/release/build/.../out/，但 target
        // 目录下只有 release/ 一个子目录（没有 deps/）。
        let root3 = std::env::temp_dir().join(format!("vg-clibin3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root3);
        let tout = root3.join("target");
        std::fs::create_dir_all(tout.join("release/build/vibe-goal/abc/out")).unwrap();
        std::fs::write(tout.join("release/vibe-goal"), b"#!/bin/sh\n").unwrap();
        let ci_test = tout.join("release/build/vibe-goal/abc/out/vibe_goal-abc");
        assert_eq!(
            cli_binary_near(&ci_test),
            Some(tout.join("release/vibe-goal"))
        );
        // CLI 缺失时返回 None，不误报。
        std::fs::remove_file(tout.join("release/vibe-goal")).unwrap();
        assert_eq!(cli_binary_near(&ci_test), None);
        let _ = std::fs::remove_dir_all(&root3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn watchdog_simultaneously_drives_two_sessions_in_same_dir() {
        // 真命令行端到端：watchdog 在 tick 级同时驱动同目录两个 pursuing 会话，
        // 输出两条 JSON（各自 session_id），且最后一条的 action 来自耗时短的那个会话。
        // 用假 tmux 脚本（VIBE_ANCHOR_CONFIG 指向假 socket 不可用 → 改用 PATH 上的 tmux shim）。
        let root = std::env::temp_dir().join(format!("vg-wd-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("proj");
        let bin = root.join("bin");
        let cfgdir = root.join("cfg");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&cfgdir).unwrap();
        let dstr = dir.to_string_lossy().to_string();
        let bin_s = bin.to_string_lossy().to_string();
        // 允许从子 vibe-goal 进程里用 --session-id 读取的会话状态都需要先存在；
        // 这里只造 state + registry，pane 列表由假 tmux 返回。
        std::fs::write(
            root.join("panes.txt"),
            format!(
                "va-a-1\tw1\t%1\t0\t1700000000\t1700000000\t0\tnone\t0\tbash\t{d}\t80\t24\t{d}\tcc\tclaude\tauto\t\t1700000000\t1700000000\n\
                 va-b-1\tw2\t%2\t0\t1700000000\t1700000000\t0\tnone\t0\tbash\t{d}\t80\t24\t{d}\tcc\tclaude\tauto\t\t1700000000\t1700000000\n",
                d = dstr
            ),
        )
        .unwrap();
        // 假 tmux：list-panes 返回 panes 文件；capture-pane 对两个会话都是 idle；其他输出空。
        let shim = format!(
            "#!/bin/sh\ncase \"$*\" in\n *list-panes*) cat \"{r}/panes.txt\"; exit 0;;\n\
             *capture-pane*) printf '❯ \\n'; exit 0;;\n\
             *display-message*) printf '0\\n'; exit 0;;\nesac\nexit 0\n",
            r = root.display()
        );
        std::fs::write(bin.join("tmux"), shim).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perm = std::fs::metadata(bin.join("tmux")).unwrap().permissions();
            perm.set_mode(0o755);
            std::fs::set_permissions(bin.join("tmux"), perm).unwrap();
        }
        let mut a = state_with(task_with_criteria(1, 1));
        a.goal_id = "g-a".into();
        a.lifecycle = L_PURSUING.into();
        a.stop_hook_driver = true;
        a.bound_tmux_session = "va-a-1".into();
        save_state_for(&dir, "aaaa-1111", &a).unwrap();
        let mut b = state_with(task_with_criteria(1, 1));
        b.goal_id = "g-b".into();
        b.lifecycle = L_PURSUING.into();
        b.stop_hook_driver = true;
        b.bound_tmux_session = "va-b-1".into();
        save_state_for(&dir, "bbbb-2222", &b).unwrap();
        // registry 一条记录（同目录）：让旧实现按目录只处理一条会漏掉另一个会话。
        let reg = crate::store::Registry {
            sessions: vec![crate::store::SessionRec {
                session: "va-a-1".into(),
                dir: dstr.clone(),
                launcher: "cc".into(),
                command: "claude".into(),
                args: vec![],
                mode: "auto".into(),
                created_at: 100,
                last_activity: String::new(),
                last_attached_at: 0,
                active_secs: 0,
                last_sample_at: 0,
                last_state: String::new(),
            }],
        };
        std::fs::write(
            cfgdir.join("state/sessions.json"),
            serde_json::to_string(&reg).unwrap(),
        )
        .ok();
        // 用 VIBE_ANCHOR_STATE_DIR + PATH 临时环境跑子进程（release 二进制已随测试构建）。
        let exe = std::env::current_exe().unwrap();
        // current_exe 是测试二进制，不是 vibe-goal CLI；从它所在路径向上找到
        // target/<profile> 目录，再取该目录下的 vibe-goal（新版 cargo 会把单测可执行
        // 文件放进 target/<profile>/build/<pkg>/<hash>/out/，不能只看 exe 的上级目录）。
        let target_bin = cli_binary_near(&exe);
        if let Some(tb) = target_bin {
            let st_dir = root.join("state");
            std::fs::create_dir_all(&st_dir).unwrap();
            std::fs::write(
                st_dir.join("sessions.json"),
                serde_json::to_string(&reg).unwrap(),
            )
            .unwrap();
            let out = std::process::Command::new(tb)
                .args(["watchdog", "--dir", &dstr, "--auto", "--stall-secs", "600"])
                .current_dir(&dir)
                .env("VIBE_ANCHOR_STATE_DIR", &st_dir)
                .env("VIBE_GOAL_STATE_DIR", root.join("gstate"))
                .env(
                    "PATH",
                    format!("{bin_s}:{}", std::env::var("PATH").unwrap_or_default()),
                )
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .env_remove("VIBE_ANCHOR_SESSION")
                .env_remove("VIBE_ANCHOR_DIR")
                .output()
                .unwrap();
            let js: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout))
                .unwrap_or_else(|e| {
                    panic!(
                        "watchdog 输出不是 JSON：{e}\n{}",
                        String::from_utf8_lossy(&out.stdout)
                    )
                });
            let arr = js.as_array().unwrap_or_else(|| {
                // 诊断：watchdog 自报「没有 pursuing 的 goal」时把输入侧见到的目录列出来，
                // 用来区分 macOS(APFS) 与 Linux 下 dir 匹配/路径大小写差异导致的空结果。
                let entries = std::fs::read_dir(dir.join(".vibe-anchor/goal/sessions"))
                    .map(|rd| {
                        rd.flatten()
                            .map(|e| e.path().display().to_string())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                panic!(
                    "watchdog 没看到 pursuing 会话；cwd={}，请求 dir={}，sessions 目录={:?}，stdout={}，stderr={}",
                    dir.display(),
                    dstr,
                    entries,
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                )
            });
            let mut sids: Vec<String> = arr
                .iter()
                .map(|v| v["session_id"].as_str().unwrap_or("").to_string())
                .collect();
            sids.sort();
            assert_eq!(sids, vec!["aaaa-1111", "bbbb-2222"], "{js}");
            for v in arr {
                let act = v["action"].as_str().unwrap_or("");
                assert!(
                    act == "ok" || act == "nudged",
                    "存活会话只应检查/nudge，不得 rebuild：{v}"
                );
                let want = if v["session_id"] == "aaaa-1111" {
                    "va-a-1"
                } else {
                    "va-b-1"
                };
                assert_eq!(
                    v["session"], want,
                    "目标 pane 必须是自己绑定的 tmux 会话：{v}"
                );
            }
            // 各自的 nudge 计数分别 +1（不串台）
            assert_eq!(
                load_state_for(&dir, "aaaa-1111")
                    .unwrap()
                    .nudge_no_progress_count,
                1
            );
            assert_eq!(
                load_state_for(&dir, "bbbb-2222")
                    .unwrap()
                    .nudge_no_progress_count,
                1
            );
        } else {
            // 诊断：把走过的目录与候选路径列出来，便于在 CI 日志里定位真实布局。
            let mut seen: Vec<String> = Vec::new();
            let mut d = exe.parent();
            while let Some(cur) = d {
                seen.push(cur.display().to_string());
                d = cur.parent();
            }
            panic!(
                "测试二进制旁没有 release vibe-goal（exe={}，走过的目录：{}）",
                exe.display(),
                seen.join(" | ")
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn e2e_same_project_two_sessions_isolated_under_concurrent_writes() {
        // 端到端：同一项目目录里两个 Claude 会话（aaaa-1111 / bbbb-2222）各自建 goal、
        // 并发写 evidence / 并发 update_state_for / 并发 hook，互不覆盖、互不驱动、不串台。
        let dir = std::env::temp_dir().join(format!("vg-e2e-twosess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sv = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            run(
                &dir,
                &sv(&[
                    "--session-id",
                    "aaaa-1111",
                    "plan",
                    "任务甲：cargo test 输出 1 passed"
                ])
            )
            .unwrap(),
            0
        );
        assert_eq!(
            run(
                &dir,
                &sv(&[
                    "--session-id",
                    "bbbb-2222",
                    "plan",
                    "任务乙：status 输出 2 行指标"
                ])
            )
            .unwrap(),
            0
        );
        for (sid, title) in [("aaaa-1111", "任务A"), ("bbbb-2222", "任务B")] {
            assert_eq!(
                run(
                    &dir,
                    &sv(&[
                        "--session-id",
                        sid,
                        "task-add",
                        "--title",
                        title,
                        "--criteria",
                        "c1：cargo test 输出 1 passed;;c2：status 输出 2 行指标",
                        "--validate",
                        "true",
                        "--methodology",
                        "light",
                        "--kind",
                        "docs",
                        "--risk",
                        "low"
                    ])
                )
                .unwrap(),
                0
            );
            assert_eq!(run(&dir, &sv(&["--session-id", sid, "start"])).unwrap(), 0);
        }
        // 各自状态目录独立，没有共享/默认目录
        assert!(state_path_for(&dir, "aaaa-1111").is_file());
        assert!(state_path_for(&dir, "bbbb-2222").is_file());
        assert!(!dir.join(".vibe-anchor/goal/state.json").exists());
        assert!(!session_goal_dir(&dir, "default").exists());

        // 并发：两个会话各 10 次 evidence（criterion 1）+ 各 20 次 update_state_for（turns_used 计数）
        let mut handles = Vec::new();
        for (sid, tag) in [("aaaa-1111", "A"), ("bbbb-2222", "B")] {
            let d = dir.clone();
            let sid_s = sid.to_string();
            handles.push(std::thread::spawn(move || {
                let g = apply_session_override(Some(sid_s.clone()));
                for i in 0..10 {
                    let note = format!("{tag} iter {i}: src/goal.rs:1 实测 cargo test exit 0");
                    run(&d, &sv(&["evidence", "--criterion", "1", note.as_str()])).unwrap();
                }
                for _ in 0..20 {
                    update_state_for(&d, &sid_s, |st| {
                        st.budget.turns_used += 1;
                    })
                    .unwrap();
                }
                drop(g);
            }));
        }
        // 并发 hook：A/B 各自 Stop hook 各跑 5 次，只加自己的 turns_used、不碰对方
        for (sid, _tag) in [("aaaa-1111", "A"), ("bbbb-2222", "B")] {
            let d = dir.clone();
            let sid_s = sid.to_string();
            handles.push(std::thread::spawn(move || {
                for _ in 0..5 {
                    let input = HookInput {
                        session_id: sid_s.clone(),
                        cwd: d.to_string_lossy().to_string(),
                        ..Default::default()
                    };
                    assert_eq!(cmd_hook_with_input_env(&input, "").unwrap(), 0);
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let sa = load_state_for(&dir, "aaaa-1111").unwrap();
        let sb = load_state_for(&dir, "bbbb-2222").unwrap();
        // 两条 goal 各自仍是自己的 mission/任务/session_id（没被并发覆盖成对方的）
        assert!(sa.mission.starts_with("任务甲"), "{}", sa.mission);
        assert!(sb.mission.starts_with("任务乙"), "{}", sb.mission);
        assert_eq!(sa.tasks[0].title, "任务A");
        assert_eq!(sb.tasks[0].title, "任务B");
        assert_eq!(sa.session_id, "aaaa-1111");
        assert_eq!(sb.session_id, "bbbb-2222");
        // 并发 evidence 一条不丢：各 10 条且每条的 note 只属于自己
        assert_eq!(sa.tasks[0].evidence.len(), 10, "A evidence 丢失");
        assert_eq!(sb.tasks[0].evidence.len(), 10, "B evidence 丢失");
        for (st, tag, other) in [(&sa, "A iter", "B iter"), (&sb, "B iter", "A iter")] {
            let mut iters: Vec<i32> = Vec::new();
            for e in &st.tasks[0].evidence {
                assert!(e.note.contains(tag), "evidence 串台：{}", e.note);
                assert!(!e.note.contains(other), "混入另一会话证据：{}", e.note);
                let it = e
                    .note
                    .split_whitespace()
                    .nth(2)
                    .and_then(|s| s.trim_end_matches(':').parse::<i32>().ok())
                    .unwrap();
                iters.push(it);
            }
            iters.sort();
            assert_eq!(
                iters,
                (0..10).collect::<Vec<i32>>(),
                "{tag} evidence 有丢失/重复"
            );
        }
        // 并发计数：直接 update 20 + hook 5（hook 内还会按自身逻辑累计），两会话各自独立，
        // 互不吞掉对方的增量：至少都 >= 25 且相等（同样的操作序列）
        assert!(
            sa.budget.turns_used >= 25,
            "A turns_used={}",
            sa.budget.turns_used
        );
        assert!(
            sb.budget.turns_used >= 25,
            "B turns_used={}",
            sb.budget.turns_used
        );
        assert_eq!(sa.budget.turns_used, sb.budget.turns_used);
        // 并发后再做一次厚写（整份 save_state_for）：另一个会话的 evidence 不受影响
        save_state_for(&dir, "aaaa-1111", &sa).unwrap();
        assert_eq!(
            load_state_for(&dir, "bbbb-2222").unwrap().tasks[0]
                .evidence
                .len(),
            10
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn claim_cleared_boundaries_empty_sid_ambiguity_existing_target() {
        let dir = std::env::temp_dir().join(format!("vg-claim-edge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 空 sid 绝不认领
        assert!(claim_cleared_session_for_hook(&dir, "", "va-x-1").is_none());
        // 两个同 tmux 的空 session_id 候选 → 歧义，不认领任何一个
        for (d, gid) in [("cand-a", "g-a"), ("cand-b", "g-b")] {
            let mut st = state_with(task_with_criteria(1, 1));
            st.goal_id = gid.into();
            st.session_id.clear();
            st.bound_tmux_session = "va-x-1".into();
            save_state_for(&dir, d, &st).unwrap();
        }
        assert!(claim_cleared_session_for_hook(&dir, "new-sid-9", "va-x-1").is_none());
        assert!(!state_path_for(&dir, "new-sid-9").is_file());
        // 目标会话已有 state → 不覆盖、不认领
        let mut existing = state_with(task_with_criteria(1, 1));
        existing.goal_id = "g-existing".into();
        existing.session_id = "new-sid-9".into();
        save_state_for(&dir, "new-sid-9", &existing).unwrap();
        assert!(claim_cleared_session_for_hook(&dir, "new-sid-9", "va-x-1").is_none());
        assert_eq!(
            load_state_for(&dir, "new-sid-9").unwrap().goal_id,
            "g-existing"
        );
        // 不同 tmux 的空 sid 候选也不认领
        let mut other = state_with(task_with_criteria(1, 1));
        other.goal_id = "g-other".into();
        other.session_id.clear();
        other.bound_tmux_session = "va-x-2".into();
        save_state_for(&dir, "cand-c", &other).unwrap();
        assert!(claim_cleared_session_for_hook(&dir, "new-sid-10", "va-other-7").is_none());
        // 非空 session_id 的会话即使 tmux 匹配也不会被认领（正常会话不可抢）
        let mut live = state_with(task_with_criteria(1, 1));
        live.goal_id = "g-live".into();
        live.session_id = "live-sid-1".into();
        live.bound_tmux_session = "va-x-3".into();
        save_state_for(&dir, "live-sid-1", &live).unwrap();
        assert!(claim_cleared_session_for_hook(&dir, "new-sid-11", "va-x-3").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_residual_cleaned_when_dest_already_exists_and_docs_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("vg-legacy-res-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let gd = root_goal_dir(&dir);
        std::fs::create_dir_all(&gd).unwrap();
        // 目标会话已有（更新的）state + report；根目录遗留旧 state + 一份不冲突的 audit + 一份冲突的 report
        let mut cur = state_with(task_with_criteria(1, 0));
        cur.goal_id = "g-cur".into();
        cur.session_id = "owner-1".into();
        save_state_for(&dir, "owner-1", &cur).unwrap();
        let sd = session_goal_dir(&dir, "owner-1");
        std::fs::write(sd.join("report.md"), "new report\n").unwrap();
        let mut old = state_with(task_with_criteria(1, 0));
        old.goal_id = "g-old".into();
        old.session_id = "owner-1".into();
        std::fs::write(
            gd.join("state.json"),
            serde_json::to_string_pretty(&old).unwrap(),
        )
        .unwrap();
        std::fs::write(gd.join("report.md"), "old report\n").unwrap();
        std::fs::write(gd.join("audit.json"), "{}\n").unwrap();
        // 访问 owner：不覆盖目标 state/report，旧 state 清理，非冲突 audit 搬入
        let got = load_state_for(&dir, "owner-1").unwrap();
        assert_eq!(got.goal_id, "g-cur");
        assert!(!gd.join("state.json").exists(), "残留 legacy state 应清理");
        assert_eq!(
            std::fs::read_to_string(sd.join("report.md")).unwrap(),
            "new report\n"
        );
        assert!(sd.join("audit.json").is_file());
        // 清理后 has_goal_storage 只依赖 sessions；list_session_states 不出现重复会话
        let all = list_session_states(&dir);
        assert_eq!(all.len(), 1);
        assert!(
            all.iter()
                .any(|(s, st)| s == "owner-1" && st.goal_id == "g-cur")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_scoped_paths_appear_in_prompts_and_handoff() {
        let mut st = state_with(task_with_criteria(1, 1));
        st.session_id = "sid-abcd-1234".into();
        st.handoff_pending = true;
        push_history(&mut st, "retro", "完成");
        let hp = compact_prompt(&st, 100);
        assert!(
            hp.contains(".vibe-anchor/goal/sessions/sid-abcd-1234/handoff.md"),
            "{hp}"
        );
        assert!(!hp.contains(".vibe-anchor/goal/handoff.md"));
        let fp = continuation_prompt(&st, 100);
        assert!(
            fp.contains(".vibe-anchor/goal/sessions/sid-abcd-1234/handoff.md"),
            "{fp}"
        );
        let h = render_handoff(&st, 100);
        assert!(
            h.contains(".vibe-anchor/goal/sessions/sid-abcd-1234/archive/"),
            "{h}"
        );
        let r = render_report(&st, 100);
        assert!(
            r.contains(".vibe-anchor/goal/sessions/sid-abcd-1234/retro.md"),
            "{r}"
        );
        let help = help_text();
        assert!(help.contains("sessions/<session_id>/handoff.md"));
        assert!(help.contains("sessions/<session_id>/report.md"));
        assert!(help.contains("sessions/<session_id>/audit.json"));
        let slash = SLASH_COMMAND;
        assert!(slash.contains(".vibe-anchor/goal/sessions/<session_id>/audit.json"));
    }
    #[test]
    fn infer_budget_from_prompt_text() {
        // 中文轮次
        let b = infer_budget_text("继续迭代 100 轮把 bug 修完");
        assert_eq!(b.turns, Some(100), "{b:?}");
        assert_eq!(b.tokens, None);
        assert_eq!(b.minutes, None);
        // 英文 iterations + 轮次词混写
        let b = infer_budget_text("最多跑 50 iterations，剩下的下次再说");
        assert_eq!(b.turns, Some(50));
        // token：m / k / 万 / 千
        let b = infer_budget_text("预算 5m tokens，别超");
        assert_eq!(b.tokens, Some(5_000_000));
        let b = infer_budget_text("最多 500k tokens");
        assert_eq!(b.tokens, Some(500_000));
        let b = infer_budget_text("花 500 万 token 以内完成");
        assert_eq!(b.tokens, Some(5_000_000));
        let b = infer_budget_text("上限 3000 万 tokens");
        assert_eq!(b.tokens, Some(30_000_000));
        // 时长：小时 / 分钟 / 天 / 小数
        let b = infer_budget_text("4h 内完成");
        assert_eq!(b.minutes, Some(240));
        let b = infer_budget_text("给我 90 分钟");
        assert_eq!(b.minutes, Some(90));
        let b = infer_budget_text("3 天时间够吗");
        assert_eq!(b.minutes, Some(3 * 24 * 60));
        let b = infer_budget_text("1.5 小时");
        assert_eq!(b.minutes, Some(90));
        // 三轴同写
        let b = infer_budget_text("100 轮、5m tokens、4 小时，做到可用即可");
        assert_eq!(
            (b.turns, b.tokens, b.minutes),
            (Some(100), Some(5_000_000), Some(240))
        );
        // 明确不识别：无数字 / 日期 / 百分比 / 版本号
        let b = infer_budget_text("要工作多长时间、花多少 token、或者接多少轮次");
        assert!(!b.any(), "{b:?}");
        let b = infer_budget_text("vibe-goal 的 2026-12-29 版本，覆盖率 100%");
        assert!(!b.any(), "日期/百分比不该被当成预算：{b:?}");
        // 文本里自带的 CLI 参数优先，且按参数解析规则换算
        let b = infer_budget_text("用 --turns 20 --tokens 2m --minutes 1h 跑");
        assert_eq!(
            (b.turns, b.tokens, b.minutes),
            (Some(20), Some(2_000_000), Some(60))
        );
    }

    #[test]
    fn plan_records_prompt_budget_and_start_inherits() {
        let dir = std::env::temp_dir().join(format!("va-goal-infer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let v = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
        assert_eq!(
            run(
                &dir,
                &v(&["plan", "整活：迭代 100 轮、5m tokens、4h 完成", "--force"])
            )
            .unwrap(),
            0
        );
        let st = load_state(&dir).unwrap();
        assert_eq!(st.budget.turns_max, 100, "plan 应识别轮次预算");
        assert_eq!(st.budget.tokens_max, 5_000_000, "plan 应识别 token 预算");
        assert_eq!(st.budget.minutes_max, 240, "plan 应识别时长预算");
        assert_eq!(st.budget.origin, "prompt", "应记录预算来源");
        let status = render_status(&st, 1000);
        assert!(status.contains("来源"), "{status}");
        // start 不带参数：沿用 plan 识别出的预算
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "task-add",
                    "--title",
                    "x",
                    "--criteria",
                    "a：cargo test 输出 1 passed",
                    "--validate",
                    "true"
                ])
            )
            .unwrap(),
            0
        );
        assert_eq!(run(&dir, &v(&["start"])).unwrap(), 0);
        let st = load_state(&dir).unwrap();
        assert_eq!(st.budget.turns_max, 100, "start 无参数应沿用提示词预算");
        assert_eq!(st.budget.tokens_max, 5_000_000);
        assert_eq!(st.budget.minutes_max, 240);
        assert_eq!(st.budget.origin, "prompt");
        // start 显式 --turns：覆盖该轴，其它轴仍沿用在计划里的识别值
        assert_eq!(
            run(&dir, &v(&["start", "--force", "--turns", "20"])).unwrap(),
            0
        );
        let st = load_state(&dir).unwrap();
        assert_eq!(st.budget.turns_max, 20, "显式参数应覆盖识别值");
        assert_eq!(st.budget.tokens_max, 5_000_000);
        // 没有预算的目标文本：plan 不设上限
        assert_eq!(
            run(&dir, &v(&["plan", "把 README 补全", "--force"])).unwrap(),
            0
        );
        let st = load_state(&dir).unwrap();
        assert_eq!(
            (
                st.budget.turns_max,
                st.budget.tokens_max,
                st.budget.minutes_max
            ),
            (0, 0, 0)
        );
        assert_ne!(st.budget.origin, "prompt");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn stop_advice_balances_progress_and_budget() {
        // 无预算上限 + 正常进展 → 不给任何提示（省 token）
        let mut st = state_with(task_with_criteria(2, 2));
        assert_eq!(stop_advice(&st, 1000), None);
        // 证据齐全 → 立刻 finish，不要为了用完预算扩大范围
        st.budget.turns_max = 100;
        for n in 1..=2 {
            st.tasks[0].evidence.push(Evidence {
                ts: 0,
                criterion: n,
                note: format!("src/goal.rs:{n} 实现并验证"),
                auto: false,
            });
        }
        assert_eq!(stop_advice(&st, 1000), Some(StopAdvice::FinishNow));
        // 预算 ≥80% 且任务没做完 → 收尾，别开新的大改动
        let mut st = state_with(task_with_criteria(2, 2));
        st.budget = Budget {
            turns_used: 8,
            turns_max: 10,
            started_at: 0,
            ..Default::default()
        };
        assert_eq!(stop_advice(&st, 1000), Some(StopAdvice::WrapUp("turns")));
        st.budget = Budget {
            tokens_used: 900,
            tokens_max: 1000,
            started_at: 0,
            ..Default::default()
        };
        assert_eq!(stop_advice(&st, 1000), Some(StopAdvice::WrapUp("tokens")));
        // 停滞 + 有预算上限 → 换方案或 block（预算有限时停滞最贵）
        let mut st = state_with(task_with_criteria(2, 2));
        st.budget.turns_max = 100;
        st.turns_since_progress = STALL_WARN_TURNS;
        assert_eq!(
            stop_advice(&st, 1000),
            Some(StopAdvice::StallWithBudget(STALL_WARN_TURNS))
        );
        // 停滞但预算无限 → 走既有停滞提示，不再重复
        st.budget.turns_max = 0;
        assert_eq!(stop_advice(&st, 1000), None);
        // 提示要出现在 compact / 完整版，且无预算时不出现
        let mut st = state_with(task_with_criteria(2, 2));
        st.budget = Budget {
            turns_used: 9,
            turns_max: 10,
            started_at: 0,
            ..Default::default()
        };
        let c = compact_prompt(&st, 1000);
        assert!(c.contains("【预算平衡】"), "{c}");
        assert!(c.contains("extend"), "应提示 extend：{c}");
        let f = continuation_prompt(&st, 1000);
        assert!(f.contains("【预算平衡】"), "{f}");
        let plain = state_with(task_with_criteria(2, 2));
        let c0 = compact_prompt(&plain, 1000);
        assert!(!c0.contains("【预算平衡】"), "无预算不该提示：{c0}");
    }

    #[test]
    fn readmes_document_prompt_budget_and_early_stop() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let needles: [(&str, &[&str]); 2] = [
            (
                "README.md",
                &[
                    "## Budgets",
                    "**When to stop.**",
                    "docs/guides/2026-12-29-budget-and-stopping.md",
                ],
            ),
            (
                "README.zh-CN.md",
                &[
                    "## 预算",
                    "早停",
                    "docs/guides/2026-12-29-budget-and-stopping.md",
                ],
            ),
        ];
        for (f, wants) in needles {
            let text = std::fs::read_to_string(root.join(f)).unwrap();
            for needle in wants {
                assert!(text.contains(needle), "{f} 缺少 `{needle}`");
            }
        }
        let changelog = std::fs::read_to_string(root.join("CHANGELOG.md")).unwrap();
        assert!(
            changelog.contains("early-stop"),
            "CHANGELOG 缺少 early-stop 条目"
        );
        assert!(
            changelog.contains("docs/guides/2026-12-29-budget-and-stopping.md")
                || changelog.contains("origin=prompt"),
            "CHANGELOG 缺少预算识别条目"
        );
    }

    #[test]
    fn slash_command_and_help_explain_when_to_stop() {
        for needle in ["何时停", "预算平衡", "早停"] {
            assert!(SLASH_COMMAND.contains(needle), "斜线命令缺少 `{needle}`");
            assert!(help_text().contains(needle), "help 缺少 `{needle}`");
        }
        // 斜线命令要说明提示词预算会被自动识别
        assert!(SLASH_COMMAND.contains("自动识别"), "{}", SLASH_COMMAND);
    }
    #[test]
    fn report_and_retro_show_budget_efficiency() {
        // 有限预算 + 提前达成：要写明利用率与早停省下的比例
        let mut st = state_with(task_with_criteria(2, 2));
        st.lifecycle = L_ACHIEVED.into();
        st.budget = Budget {
            turns_used: 40,
            turns_max: 100,
            tokens_used: 1_200_000,
            tokens_max: 5_000_000,
            minutes_max: 240,
            started_at: 0,
            ..Default::default()
        };
        st.tasks[0].status = "achieved".into();
        let r = render_report(&st, 7200);
        assert!(r.contains("## 预算利用率"), "{r}");
        assert!(r.contains("轮次：40/100（40%）"), "{}", r);
        assert!(r.contains("token 数：1200000/5000000（24%）"), "{}", r);
        assert!(r.contains("早停 60 轮（节省 60%）"), "{}", r);
        let retro = render_retro(&st, 7200);
        assert!(retro.contains("## 预算利用率"), "{retro}");
        assert!(retro.contains("早停 60 轮（节省 60%）"), "{}", retro);
        // 无预算上限：明确写「不限」而不是假装百分比
        let mut st = state_with(task_with_criteria(2, 2));
        st.lifecycle = L_ACHIEVED.into();
        st.tasks[0].status = "achieved".into();
        let r = render_report(&st, 60);
        assert!(r.contains("不限预算"), "{r}");
        assert!(!r.contains("早停"), "无上限不该有早停比例：{r}");
        // 预算耗尽且未达成：指出是哪个轴先耗尽
        let mut st = state_with(task_with_criteria(2, 2));
        st.lifecycle = L_BUDGET.into();
        st.budget = Budget {
            turns_used: 100,
            turns_max: 100,
            started_at: 0,
            ..Default::default()
        };
        let r = render_report(&st, 600);
        assert!(r.contains("轮次：100/100（100%）"), "{}", r);
        assert!(r.contains("耗尽"), "应提示耗尽轴：{}", r);
        assert!(!r.contains("早停"), "未达成不该写早停：{r}");
    }

    #[test]
    fn format_evidence_lines_truncates_and_wraps() {
        // 空输入不 panic，返回空 Vec
        assert!(format_evidence_lines("   ", 100, "  ").is_empty());
        assert!(format_evidence_lines("", 100, "").is_empty());
        // 多句换行：每行带缩进，且不出现一整行挤在一起
        let multi =
            "改了 src/a.rs:10 crash 处理。cargo test 通过 3/3。tests/e2e.sh 9 passed 0 failed。";
        let lines = format_evidence_lines(multi, 200, "  ");
        assert!(lines.len() >= 2, "{:?}", lines);
        assert!(lines.iter().all(|l| l.starts_with("  ")), "{:?}", lines);
        assert!(lines.iter().any(|l| l.contains("src/a.rs:10")));
        assert!(lines.iter().any(|l| l.contains("cargo test")));
        // 超长证据：受 max_chars 约束，截断处带省略号与原文位置说明
        let long: String = (1..=40)
            .map(|i| format!("第{i}步跑 cargo test 检查 src/x.rs:{i} 并通过。"))
            .collect();
        let lines = format_evidence_lines(&long, 120, "  ");
        assert!(lines.len() >= 2, "{:?}", lines);
        assert!(lines.iter().any(|l| l.contains("已截断")), "{:?}", lines);
        for l in &lines {
            let body = l.strip_prefix("  ").unwrap_or(l);
            assert!(body.chars().count() <= 140, "行过长：{l}");
        }
        // 单句超长（无句末标点）也会被截断并带省略号，不会无限长
        let one = "x".repeat(500);
        let lines = format_evidence_lines(&one, 100, "");
        assert!(
            lines.iter().all(|l| l.chars().count() <= 140),
            "{:?}",
            lines
        );
        assert!(lines.iter().any(|l| l.contains('…')));
        // 代码围栏内原样保留
        let fenced = "```\nlet a = 1。\n```";
        let lines = format_evidence_lines(fenced, 200, "");
        assert!(lines.iter().any(|l| l.contains("```")), "{:?}", lines);
    }

    #[test]
    fn dedup_evidence_notes_by_fingerprint() {
        let notes = [
            "src/a.rs:10 单测通过。",
            "src/a.rs:10 单测通过", // 标点/空白差异 → 同指纹
            "src/b.rs:20 实测 exit 0",
            "   ",
        ];
        let uniq = dedup_evidence_notes(notes.iter().copied());
        assert_eq!(uniq.len(), 3, "{:?}", uniq);
        assert_eq!(uniq[0], "src/a.rs:10 单测通过。");
        assert_eq!(uniq[1], "src/b.rs:20 实测 exit 0");
        assert_eq!(uniq[2], "   ", "空指纹不误合并");
    }

    #[test]
    fn report_conclusion_first_and_clear_structure() {
        let mut st = state_with(task_with_criteria(2, 2));
        st.tasks[0].description = "实现核心功能并补齐测试。".into();
        for n in 1..=2 {
            st.tasks[0].evidence.push(Evidence {
                ts: n as i64,
                criterion: n as usize,
                note: format!("src/x.rs:{n} 实现并 cargo test 通过"),
                auto: false,
            });
        }
        st.tasks[0].validate_passes = 2;
        st.tasks[0].status = "achieved".into();
        st.lifecycle = L_ACHIEVED.into();
        let r = render_report(&st, 100);
        // 第一个二级标题就是「## 结论」，其后紧跟正文段落（不是要点列表）
        let h2s: Vec<&str> = r.lines().filter(|l| l.starts_with("## ")).collect();
        assert_eq!(
            h2s.first().copied(),
            Some("## 结论"),
            "第一个二级标题应为 ## 结论：{:?}",
            h2s
        );
        assert_eq!(
            h2s,
            vec![
                "## 结论",
                "## 关键结果",
                "## 验证",
                "## 附录",
                "## 文档产物位置"
            ],
            "{:?}",
            h2s
        );
        let concl_start = r.find("## 结论").unwrap();
        let kr_start = r.find("## 关键结果").unwrap();
        let concl_body = &r[concl_start + "## 结论".len()..kr_start];
        let first_line = concl_body
            .lines()
            .find(|l| !l.trim().is_empty())
            .expect("结论应有正文");
        assert!(
            !first_line.trim_start().starts_with('-'),
            "结论正文应为完整句子而非零碎要点：{first_line}"
        );
        assert!(
            first_line.contains("已完成 1 个"),
            "结论应给完成情况：{first_line}"
        );
        assert!(
            first_line.contains("验收自检全部通过"),
            "结论应说明验收是否全部通过：{first_line}"
        );
        assert!(
            !r.contains("- 事实："),
            "不应再出现「- 事实：」碎片要点：{r}"
        );
        // 关键结果：每任务一句人话（标题 + 对用户意味着什么 + 验收情况）
        let val_start = r.find("## 验证").unwrap();
        let kr_body = &r[kr_start..val_start];
        let lines: Vec<&str> = kr_body.lines().filter(|l| l.starts_with("- ")).collect();
        assert_eq!(lines.len(), 1, "每任务一行：{:?}", lines);
        assert!(lines[0].contains("T1 t"), "{:?}", lines);
        assert!(lines[0].contains("可以直接交付使用"), "{:?}", lines);
        assert!(lines[0].contains("验收情况："), "{:?}", lines);
        assert!(lines[0].contains("2/2 条验收标准有证据"), "{:?}", lines);
        // 证据明细与过程记录只在附录里出现
        let app = r.find("## 附录").unwrap();
        assert!(
            r.find("- 证据：").map(|i| i > app).unwrap_or(true),
            "证据明细只应在附录：{r}"
        );
        assert!(
            r.find("### 过程记录").map(|i| i > app).unwrap_or(true),
            "过程记录只应在附录：{r}"
        );
        assert!(
            !kr_body.contains("- 证据："),
            "关键结果不放证据流水账：{kr_body}"
        );
        // 预算利用率结论在数字行之前
        let b = r.find("### 预算利用率").expect("应有预算利用率段");
        let app_end = r.find("## 附录").expect("应有附录段");
        let sec = &r[b..app_end];
        let first = sec
            .lines()
            .skip(1)
            .find(|l| !l.trim().is_empty())
            .expect("预算段应有结论句");
        assert!(
            !first.trim_start().starts_with('-'),
            "预算先给判断句：{first}"
        );
        let turns = sec.find("- 轮次：").expect("预算段有数字行");
        assert!(
            sec.find(first).unwrap() < turns,
            "预算结论应在数字行之前：{sec}"
        );
        // 章节各只出现一次，没有旧版重复的「任务明细」「质量摘要」裸标题
        assert!(r.contains("### 质量摘要（真实产出）"), "{r}");
        assert!(!r.contains("## 质量摘要\n"), "不应出现裸 ## 质量摘要\n{r}");
        assert!(!r.contains("## 任务明细"), "任务明细已并入关键结果：{r}");
        for sec in [
            "预算利用率",
            "质量摘要",
            "验收自检",
            "方法论与阶段",
            "过程记录",
            "运行审计",
        ] {
            assert_eq!(
                r.matches(&format!("{sec}")).count() >= 1,
                true,
                "缺少 {sec}：{r}"
            );
        }
        assert_eq!(
            r.matches("### 质量摘要（真实产出）").count(),
            1,
            "质量摘要只能有一处：{r}"
        );
        assert_eq!(
            r.matches("### 验收自检").count(),
            1,
            "验收自检只能有一处：{r}"
        );
        assert_eq!(
            r.matches("### 预算利用率").count(),
            1,
            "预算利用率只能有一处：{r}"
        );
        assert_eq!(
            r.matches("轮次：").count(),
            1,
            "三轴预算数字只能出现一处：{r}"
        );
    }

    #[test]
    fn report_clear_structure_handles_unfinished_tasks() {
        let mut st = state_with(task_with_criteria(2, 0));
        st.tasks[0].description = "实现核心功能。".into();
        st.tasks[0].status = "blocked".into();
        st.tasks[0].block_reason = "等上游接口就绪".into();
        st.lifecycle = L_PURSUING.into();
        let r = render_report(&st, 100);
        let concl = &r[r.find("## 结论").unwrap()..r.find("## 关键结果").unwrap()];
        assert!(concl.contains("验收自检尚未全部通过"), "{concl}");
        assert!(concl.contains("还没完成的任务"), "{concl}");
        assert!(concl.contains("T1 t（阻塞：等上游接口就绪）"), "{concl}");
        assert!(concl.contains("先解决阻塞任务"), "{concl}");
        let kr = &r[r.find("## 关键结果").unwrap()..r.find("## 验证").unwrap()];
        assert!(kr.contains("被阻塞（等上游接口就绪）"), "{kr}");
        assert!(kr.contains("0/2 条验收标准有证据"), "{kr}");
        assert!(kr.contains("验收情况："), "{kr}");
    }

    #[test]
    fn report_evidence_is_bounded_and_deduped() {
        let mut st = state_with(task_with_criteria(1, 2));
        let long: String = (1..=40)
            .map(|i| format!("第{i}步跑 cargo test 检查 src/x.rs:{i} 并通过。"))
            .collect();
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: long.clone(),
            auto: false,
        });
        // 同标准重复证据 + 空白差异的重复
        st.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 1,
            note: format!("{long} "),
            auto: false,
        });
        // 过程记录里有同一 note 的两条 evidence 历史
        for ts in [1, 2] {
            st.history.push(HistoryEntry {
                ts,
                event: "evidence".into(),
                note: long.clone(),
            });
        }
        let r = render_report(&st, 100);
        // 超长证据被限长换行，不再是单行几百字
        let ev_lines: Vec<&str> = r
            .lines()
            .filter(|l| l.trim_start().starts_with("- 证据："))
            .collect();
        assert_eq!(ev_lines.len(), 1, "重复证据只渲染一条：{:?}", ev_lines);
        assert!(
            ev_lines[0].chars().count() < 300,
            "单条首行限长：{}",
            ev_lines[0]
        );
        assert!(r.contains("已截断"), "超长证据应注明截断：{r}");
        assert!(
            r.contains("另有 1 条重复证据已省略"),
            "重复证据应计数省略：{r}"
        );
        // 过程记录里同一 note 也只展开一次，重复条标注省略
        assert!(r.contains("（与上文重复，已省略）"), "过程记录应去重：{r}");
    }

    #[test]
    fn review_conclusion_first_and_fingerprint_still_parses() {
        let mut st = state_with(task_with_criteria(1, 2));
        st.tasks[0].methodology = "standard".into();
        let dir = Path::new("/nonexistent-dir-for-unit-test");
        let rv = render_review(&st, &st.tasks[0], dir, "approve：已核对", 100);
        // 章节顺序：结论最先，其次现状，再到改动摘要
        let c = rv.find("## 结论").expect("应有结论段");
        let s = rv.find("## 现状").expect("应有现状段");
        let g = rv.find("## 改动摘要（git）").expect("应有改动摘要");
        assert!(c < s && s < g, "结论应最先：{rv}");
        let concl = &rv[c..s];
        assert!(concl.contains("审查结论：approve：已核对"), "{concl}");
        // 现状用完整中文句子解释任务类型、风险等级、门控和方法论，而不是 kind=xx → gate=xx 的术语拼接
        let now_sec = &rv[s..g];
        assert!(
            now_sec.contains("这是一个功能开发（feat）任务"),
            "{now_sec}"
        );
        assert!(now_sec.contains("风险等级为「中（medium）」"), "{now_sec}");
        assert!(
            now_sec.contains(
                "门控等级是标准（standard）：默认强度：按标准阶段流程推进，审查和验证阶段不可跳过。"
            ),
            "{now_sec}"
        );
        assert!(
            now_sec.contains(
                "任务采用的方法是标准流程（standard）：调研→方案→实现→自审→验证→回顾（默认，中风险任务）。"
            ),
            "{now_sec}"
        );
        assert!(
            now_sec.contains("任务状态是进行中（active）。"),
            "{now_sec}"
        );
        assert!(
            !now_sec.contains("kind="),
            "现状段不再用英文术语拼接：{now_sec}"
        );
        assert!(
            !now_sec.contains("gate="),
            "现状段不再用英文术语拼接：{now_sec}"
        );
        // 不再出现重复的 [推断] 标记，审查参考改成完整说明句
        assert!(!rv.contains("[推断]"), "不应再有重复的 [推断] 标记：{rv}");
        assert!(rv.contains("## 审查参考"), "{rv}");
        assert!(
            rv.contains(
                "当前状态：1 条验收标准里有 0 条已经有证据，证据共 0 条，validate 连续通过 0 轮。"
            ),
            "{rv}"
        );
        assert!(
            rv.contains(
                "需要人工确认的是：上方审查清单的勾选项目前都还没有勾，是否通过以审查结论为准"
            ),
            "{rv}"
        );
        assert!(!rv.contains("- 事实："), "不再堆「- 事实：」要点：{rv}");
        // 指纹行仍在「## 改动摘要（git）」内，且可被 parse_review_fingerprint 解析
        let fp_sec = &rv[g..];
        assert!(
            fp_sec.contains("- 改动指纹：无（非 git 仓库）"),
            "指纹行应在改动摘要段内：{fp_sec}"
        );
        let sample = "## 改动摘要（git）\n\n- 改动指纹：deadbeef\n";
        assert_eq!(
            parse_review_fingerprint(sample).as_deref(),
            Some("deadbeef")
        );
        assert_eq!(parse_review_fingerprint(&rv), None, "非 git 时无指纹");
        // 未指定方法论也要说人话
        let st2 = state_with(task_with_criteria(1, 2));
        let rv2 = render_review(&st2, &st2.tasks[0], dir, "", 100);
        assert!(
            rv2.contains("任务没有指定方法论，按默认流程执行。"),
            "{rv2}"
        );
        assert!(rv2.contains("审查结论：（待填：approve / needs-change + 说明）"));
    }

    #[test]
    fn retro_conclusion_first_and_evidence_bounded() {
        let mut st = state_with(task_with_criteria(2, 2));
        st.tasks[0].description = "把核心逻辑和测试补齐。".into();
        st.tasks[0].status = "achieved".into();
        st.tasks[0].validate_passes = 2;
        st.tasks[0].methodology = "standard".into();
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/x.rs:1 cargo test 通过".into(),
            auto: false,
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "src/x.rs:2 cargo test 通过 2/2".into(),
            auto: false,
        });
        st.history.push(HistoryEntry {
            ts: 1,
            event: "validate-failed".into(),
            note: "T1".into(),
        });
        let rt = render_retro(&st, 200);
        // 结论一段话置顶，说清状态、完成数、耗时和卡点
        let c = rt.find("## 结论\n").expect("应有结论段");
        let b = rt.find("## 预算利用率").expect("应有预算用到率");
        let d = rt.find("## 做了什么").expect("应有做了什么");
        assert!(c < b && b < d, "复盘结论应在最前：{rt}");
        let concl = &rt[c..b];
        assert!(
            concl.contains("目标「m」目前处于「推进中」状态，1 个任务里完成了 1 个"),
            "{concl}"
        );
        assert!(
            concl.contains("过程中validate 失败 1 次"),
            "结论应点出卡点：{concl}"
        );
        assert!(concl.contains("具体见下面「卡在哪」"), "{concl}");
        // 「做了什么」每个任务是一句结果说明，不是技术证据流水账
        let sec = &rt[d..rt.find("## 卡在哪").unwrap()];
        let lines: Vec<&str> = sec.lines().filter(|l| l.starts_with("- ")).collect();
        assert_eq!(lines.len(), 1, "每任务一行结果说明：{:?}", lines);
        let l = lines[0];
        assert!(l.contains("T1 t"), "{l}");
        assert!(l.contains("已完成"), "{l}");
        assert!(l.contains("结果是把核心逻辑和测试补齐"), "{l}");
        assert!(l.contains("2/2 条验收标准有证据"), "{l}");
        assert!(l.contains("validate 连续通过 2/2 轮"), "{l}");
        assert!(!l.contains("关键证据"), "不再贴长证据流水账：{l}");
        assert!(
            !sec.contains("src/x.rs:1"),
            "证据细节不该进「做了什么」：{sec}"
        );
        // 预算利用率：结论句在数字行之前
        let turns = rt.find("- 轮次：").expect("预算段应有数字行");
        assert!(
            b < turns && turns < d,
            "预算数字应在结论之后、做了什么之前：{rt}"
        );
        let bsec = &rt[b..d];
        let first = bsec
            .lines()
            .skip(1)
            .find(|l| !l.trim().is_empty())
            .expect("预算段应有结论句");
        assert!(
            !first.trim_start().starts_with('-'),
            "预算先给判断句：{first}"
        );
        // 卡在哪：保留记录，且不再堆「- 事实：」/「- 推断：」标签
        let ksec = &rt[d..rt.find("## 下次如何避免").unwrap()];
        assert!(ksec.contains("- validate 失败过：T1"), "{ksec}");
        assert!(!ksec.contains("- 事实："), "不再堆「- 事实：」标签：{ksec}");
        assert!(!ksec.contains("- 推断："), "不再堆「- 推断：」标签：{ksec}");
        // 下次如何避免：给出可直接执行的建议
        let nsec = &rt[rt.find("## 下次如何避免").unwrap()..rt.find("## 方法论是否有效").unwrap()];
        assert!(nsec.contains("validate 失败不要连着重跑"), "{nsec}");
        assert!(!nsec.contains("- 推断（改进建议）："), "{nsec}");
        // 方法论是否有效：给出明确的「有效」判断句并说明依据
        let msec = &rt[rt.find("## 方法论是否有效").unwrap()..rt.find("## 过程统计").unwrap()];
        assert!(
            msec.contains("总体判断：方法论有效（1 个已指定方法论的任务全部有效）。"),
            "{msec}"
        );
        assert!(
            msec.contains("- T1 用标准流程（standard）（标准门控）：有效。"),
            "{msec}"
        );
        assert!(msec.contains("这个任务走完了全部阶段"), "{msec}");
    }

    #[test]
    fn retro_methodology_verdict_covers_invalid_and_neutral() {
        // 阻塞任务：方法论「无效」
        let mut st = state_with(task_with_criteria(1, 2));
        st.tasks[0].methodology = "debug".into();
        st.tasks[0].status = "blocked".into();
        st.tasks[0].block_reason = "等上游接口".into();
        let rt = render_retro(&st, 200);
        assert!(
            rt.contains(
                "总体判断：该方法论部分无效（1 个任务里 0 个有效、1 个无效、0 个无明显差异）。"
            ),
            "{rt}"
        );
        assert!(
            rt.contains("- T1 用根因调试（debug）（标准门控）：无效。"),
            "{rt}"
        );
        assert!(rt.contains("这个任务处于阻塞状态"), "{rt}");
        // 没走完阶段/证据不齐：方法论「无明显差异」
        let mut st = state_with(task_with_criteria(2, 2));
        st.tasks[0].methodology = "standard".into();
        st.tasks[0].status = "achieved".into();
        let rt = render_retro(&st, 200);
        assert!(
            rt.contains(
                "总体判断：方法论目前看不出明显效果，记为「无明显差异」（T1 用标准流程（standard）无明显差异）。"
            ),
            "{rt}"
        );
        assert!(
            rt.contains("- T1 用标准流程（standard）（标准门控）：无明显差异。"),
            "{rt}"
        );
        // 完全没指定方法论
        let st = state_with(task_with_criteria(1, 2));
        let rt = render_retro(&st, 200);
        assert!(rt.contains("本 goal 没有指定方法论"), "{rt}");
        assert!(rt.contains("无明显差异"), "{rt}");
    }

    #[test]
    fn delivery_links_derive_absolute_urls_from_remote() {
        // 各种 git remote 写法都规整成 https 根
        for (raw, want) in [
            (
                "https://github.com/vibe-coding-labs/vibe-goal.git",
                "https://github.com/vibe-coding-labs/vibe-goal",
            ),
            (
                "https://github.com/vibe-coding-labs/vibe-goal",
                "https://github.com/vibe-coding-labs/vibe-goal",
            ),
            (
                "git@github.com:vibe-coding-labs/vibe-goal.git",
                "https://github.com/vibe-coding-labs/vibe-goal",
            ),
            (
                "ssh://git@github.com/vibe-coding-labs/vibe-goal.git",
                "https://github.com/vibe-coding-labs/vibe-goal",
            ),
            (
                "git@gitlab.example.com:team/app.git",
                "https://gitlab.example.com/team/app",
            ),
        ] {
            assert_eq!(
                web_root_from_remote(raw).as_deref(),
                Some(want),
                "remote `{raw}` 应规整为 {want}"
            );
        }
        // 识别不了的不硬凑链接（宁可退回通用占位）
        for raw in [
            "",
            "  ",
            "/local/path/to/repo",
            "file:///x",
            "git@host:norepo",
        ] {
            assert!(web_root_from_remote(raw).is_none(), "不应规整 `{raw}`");
        }
        // 本仓库里推出来的绝对链接形如 https://<host>/<org>/<repo>/blob/<branch>/<path>
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        if let Some(url) = repo_absolute_url(dir, "docs/README.md") {
            assert!(url.starts_with("https://"), "{url}");
            assert!(url.contains("/blob/"), "{url}");
            assert!(url.ends_with("/docs/README.md"), "{url}");
            assert!(!url.contains("<path>"), "{url}");
        }
        // 交付链接要求段：四种交付形态都给可点开写法，并禁止相对路径
        let sec = delivery_links_section();
        assert!(sec.starts_with("### 交付链接"), "{sec}");
        for needle in [
            "绝对 URL",
            "绝对路径",
            "禁止只写相对路径",
            "/blob/",
            "http://<本机IP>:<端口>",
            "/home/<用户>/",
            "gh api",
        ] {
            assert!(sec.contains(needle), "交付链接段缺 `{needle}`：{sec}");
        }
        // 文档归位段也把「相对路径不算交付」写清楚
        let dl = docs_placement_lines(true, "docs/guides/2027-01-02-token.md");
        assert!(dl.contains("绝对 URL"), "{dl}");
        assert!(dl.contains("不算交付"), "{dl}");
    }

    #[test]
    fn delivery_summary_is_conclusion_first_and_human() {
        // 达成：四段齐全、一句话结论先回答结果怎样、关键结果用完整句子、验证方式说清靠什么证明
        let mut st = state_with(task_with_criteria(2, 2));
        st.tasks[0].title = "重写审查单".into();
        st.tasks[0].description = "审查单改为结论先行、术语说人话。".into();
        for n in 1..=2 {
            st.tasks[0].evidence.push(Evidence {
                ts: n as i64,
                criterion: n as usize,
                note: format!("src/x.rs:{n} 实现并 cargo test 通过"),
                auto: false,
            });
        }
        // 多一条冗余证据，避免触发「证据刚好持平」的复核提示（第一条用例验证的是无风险情景）
        st.tasks[0].evidence.push(Evidence {
            ts: 3,
            criterion: 1,
            note: "src/y.rs:9 回归测试覆盖边界并通过".into(),
            auto: false,
        });
        st.tasks[0].validate_passes = 2;
        st.tasks[0].status = "achieved".into();
        st.lifecycle = L_ACHIEVED.into();
        let s = render_delivery_summary(&st, 100);
        // 四段顺序固定
        let i1 = s.find("### 一句话结论").expect("缺少一句话结论段");
        let i2 = s.find("### 关键结果").expect("缺少关键结果段");
        let i3 = s.find("### 验证方式").expect("缺少验证方式段");
        let i4 = s
            .find("### 遗留风险 / 下一步")
            .expect("缺少遗留风险/下一步段");
        assert!(i1 < i2 && i2 < i3 && i3 < i4, "四段顺序不对：{s}");
        // 第五段「交付链接」：要求给用户的链接一律绝对 URL/绝对路径，禁止只给相对路径
        let i5 = s.find("### 交付链接").expect("缺少交付链接段");
        assert!(i4 < i5, "交付链接段应在遗留风险之后：{s}");
        let links = &s[i5..];
        for needle in [
            "绝对 URL",
            "绝对路径",
            "禁止只写相对路径",
            "https://github.com/",
            "/blob/",
            "http://<本机IP>:<端口>",
            "/home/<用户>/",
            "gh api",
        ] {
            assert!(links.contains(needle), "交付链接段缺 `{needle}`：{links}");
        }
        // 一句话结论：完整句子、先直接说结果怎样/能不能交付
        let concl = &s[i1..i2];
        let first = concl
            .lines()
            .skip(1)
            .find(|l| !l.trim().is_empty())
            .expect("一句话结论段应有正文");
        assert!(
            !first.trim_start().starts_with('-'),
            "结论段不应是要点碎片：{first}"
        );
        assert!(first.contains("已经达成"), "结论应直接说结果：{first}");
        assert!(
            first.contains("可以直接使用"),
            "结论应说能不能交付：{first}"
        );
        assert!(first.ends_with("。"), "结论应是完整句子：{first}");
        // 关键结果：完整句子而非零碎要点
        let kr = &s[i2..i3];
        let kr_first = kr
            .lines()
            .skip(1)
            .find(|l| !l.trim().is_empty())
            .expect("关键结果段应有正文");
        assert!(!kr_first.trim_start().starts_with('-'), "{kr_first}");
        assert!(kr_first.contains("T1「重写审查单」"), "{kr_first}");
        assert!(kr_first.contains("已经完成并验收通过"), "{kr_first}");
        assert!(kr_first.contains("2/2 条验收标准有证据"), "{kr_first}");
        assert!(!kr.contains("- 证据："), "关键结果不贴证据流水账：{kr}");
        // 验证方式：证据、validate 命令、验收自检
        let val = &s[i3..i4];
        assert!(val.contains("证据合格率"), "{val}");
        assert!(val.contains("`true`"), "应列出实际 validate 命令：{val}");
        assert!(val.contains("验收自检 1/1 个任务通过"), "{val}");
        // 达成且无风险：明确说没有遗留风险，并给出下一步
        let risk = &s[i4..];
        assert!(risk.contains("没有遗留风险"), "{risk}");
        assert!(risk.contains("下一步："), "{risk}");
        // 禁止把 checklist 的零碎要点写法带进来
        for bad in ["- 事实：", "[推断]", "✅"] {
            assert!(!s.contains(bad), "最终汇报不应含零碎要点标记 `{bad}`：{s}");
        }

        // 未达成（预算耗尽 + 一个阻塞任务）：结论说清没交付、风险/下一步点名阻塞原因
        let mut st2 = state_with(task_with_criteria(2, 2));
        st2.tasks[0].status = "blocked".into();
        st2.tasks[0].block_reason = "等上游接口就绪".into();
        st2.lifecycle = L_BUDGET.into();
        let s2 = render_delivery_summary(&st2, 100);
        let c2 = &s2[s2.find("### 一句话结论").unwrap()..s2.find("### 关键结果").unwrap()];
        assert!(c2.contains("预算耗尽"), "{c2}");
        assert!(c2.contains("完成了 0 个"), "{c2}");
        let r2 = &s2[s2.find("### 遗留风险 / 下一步").unwrap()..];
        assert!(r2.contains("被阻塞（等上游接口就绪）"), "{r2}");
        assert!(r2.contains("遗留风险："), "{r2}");
        assert!(r2.contains("goal extend"), "{r2}");
    }

    #[test]
    fn slash_and_help_require_final_delivery_report_style() {
        // SLASH_COMMAND 与 help 都要有「给用户的最终汇报」写法要求
        for needle in [
            "给用户的最终汇报",
            "一句话结论",
            "关键结果",
            "验证方式",
            "遗留风险",
            "完整中文句子",
            "禁止零碎要点",
        ] {
            assert!(
                SLASH_COMMAND.contains(needle),
                "斜线命令缺少最终汇报要求 `{needle}`"
            );
            assert!(
                help_text().contains(needle),
                "help 缺少最终汇报要求 `{needle}`"
            );
        }
        // 提示词顺序明确：先结论，再到关键结果、验证、风险
        let p = SLASH_COMMAND;
        let a = p.find("一句话结论").unwrap();
        let b = p.find("关键结果").unwrap();
        let c = p.find("验证方式").unwrap();
        let d = p.find("遗留风险").unwrap();
        assert!(
            a < b && b < c && c < d,
            "最终汇报顺序应是结论→关键结果→验证→风险"
        );
        // 最终汇报模板放在达成时的产出里：finish/achieve 共用 achieved_output 打印
        let mut st = state_with(task_with_criteria(1, 2));
        st.tasks[0].status = "achieved".into();
        st.lifecycle = L_ACHIEVED.into();
        let out = achieved_output(&st, None, Path::new("retro.md"), 100);
        assert!(out.contains("🎉 全部任务完成"), "{out}");
        assert!(out.contains("给用户的最终汇报"), "{out}");
        assert!(out.contains("### 一句话结论"), "{out}");
        assert!(out.contains("### 关键结果"), "{out}");
        assert!(out.contains("### 验证方式"), "{out}");
        assert!(out.contains("### 遗留风险 / 下一步"), "{out}");
    }

    #[test]
    fn readability_helpers_cover_cn_and_no_duplicate_id() {
        // 任务标题自带 T1 前缀时，展示用标签不重复编号
        let mut t = task_with_criteria(1, 2);
        t.id = "T1".into();
        t.title = "T1 实现核心功能".into();
        assert_eq!(title_without_id(&t), "实现核心功能");
        assert_eq!(task_label(&t), "T1 实现核心功能");
        assert_eq!(task_label_quoted(&t), "T1「实现核心功能」");
        // 标题本身不含编号时保持原样
        t.title = "实现核心功能".into();
        assert_eq!(task_label(&t), "T1 实现核心功能");
        // 只去掉和任务同号的 T 前缀，别的编号不误伤
        t.title = "T2 依赖项".into();
        assert_eq!(task_label(&t), "T1 T2 依赖项");
        // 截断优先落在子句边界，不把词从中间切断
        let long = "把报告改成先给结论再展开的写法，然后把过程记录和附录统一成中文，去掉英文枚举和重复编号，最后补上回归测试和文档说明，确保用户一眼能看懂";
        let cut = one_line_text(long, 30);
        assert_eq!(cut, "把报告改成先给结论再展开的写法…", "{cut}");
        // 子句边界过短（不足上限一半）时改用最后一个空白，仍不硬切
        let hard = "abcdefghijklmnopqrstuvwxyzabcdefghijkl";
        let c2 = one_line_text(hard, 20);
        assert!(c2.chars().count() <= 20, "{c2}");
        let mixed = "调用了 alpha beta gamma delta epsilon zeta 参数";
        let c3 = one_line_text(mixed, 20);
        assert!(
            c3.ends_with("…") && !c3.contains("eps…") && !c3.contains("delt…"),
            "空白边界截断不应切词：{c3}"
        );
        // 不需要截断时原样返回第一句
        assert_eq!(one_line_text("第一句。第二句。", 20), "第一句。");
        // 英文枚举翻成中文
        assert_eq!(ended_reason_cn("all tasks achieved"), "全部任务达成");
        assert_eq!(
            ended_reason_cn("blocked on T2: 等上游接口"),
            "任务 T2 阻塞：等上游接口"
        );
        assert_eq!(
            budget_exhausted_cn("turns", "turns 5/5, tokens 10/0, minutes 0/0"),
            "预算耗尽，先耗尽的是轮次（轮次 5/5, token 数 10/0, 分钟 0/0）"
        );
        assert_eq!(axis_cn("tokens"), "token 数");
        assert_eq!(event_cn("task-achieved(auto)"), "任务自动验收");
        assert_eq!(event_cn("rotate"), "上下文轮换");
    }

    #[test]
    fn rendered_docs_have_no_duplicate_ids_or_english_enums() {
        let mut st = state_with(task_with_criteria(1, 2));
        st.tasks[0].id = "T1".into();
        st.tasks[0].title = "T1 实现核心功能".into();
        st.tasks[0].methodology = "standard".into();
        st.tasks[0].status = "achieved".into();
        st.tasks[0].auto_achieved = true;
        st.tasks[0].validate_passes = 2;
        st.lifecycle = L_ACHIEVED.into();
        st.ended_reason = Some("all tasks achieved".into());
        st.tasks[0].evidence.push(Evidence {
            ts: 1,
            criterion: 1,
            note: "src/x.rs:1 cargo test 通过".into(),
            auto: false,
        });
        st.tasks[0].evidence.push(Evidence {
            ts: 2,
            criterion: 2,
            note: "src/x.rs:2 cargo test 通过".into(),
            auto: true,
        });
        st.history.push(HistoryEntry {
            ts: 1,
            event: "task-achieved(auto)".into(),
            note: "T1".into(),
        });
        let now = 1_700_000_000;
        let r = render_report(&st, now);
        let rt = render_retro(&st, now);
        let a = render_audit(&build_audit(&st, now));
        for (name, txt) in [("report", &r), ("retro", &rt), ("audit", &a)] {
            assert!(!txt.contains("T1 T1"), "{name} 出现重复编号：{txt}");
            assert!(
                !txt.contains("all tasks achieved"),
                "{name} 泄露英文结束原因：{txt}"
            );
            assert!(
                !txt.contains("auto 1 / human"),
                "{name} 仍有英文 auto/human：{txt}"
            );
            assert!(
                !txt.contains("人工 achieve"),
                "{name} 仍有英文 achieve：{txt}"
            );
        }
        // 报告与复盘里自动验收用中文说法
        // 报告与复盘里自动验收用中文说法
        assert!(r.contains("自动验收"), "{r}");
        let top: Vec<&str> = r.lines().take(8).collect();
        assert!(
            top.iter().any(|l| l.contains("结束原因：全部任务达成")),
            "报告头部应把结束原因翻成中文：{top:?}"
        );
        assert!(rt.contains("状态"), "{rt}");
        // 审计统计行用中文「上下文轮换」
        assert!(
            a.contains("上下文轮换 1 次") || a.contains("上下文轮换 0 次"),
            "{a}"
        );
        assert!(!a.contains("rotate 1 次"), "{a}");
    }

    #[test]
    fn history_notes_and_status_are_human_readable() {
        // 过程记录里的内部格式（英文阶段名/绝对路径/c1）都要翻成中文说法
        let mut st = state_with(task_with_criteria(1, 2));
        st.session_id = "sid-cn-1".into();
        st.history.push(HistoryEntry {
            ts: 1,
            event: "phase-passed".into(),
            note: "T2 implement -> review".into(),
        });
        st.history.push(HistoryEntry {
            ts: 2,
            event: "phase-passed".into(),
            note: "T2 retro -> done".into(),
        });
        st.history.push(HistoryEntry {
            ts: 3,
            event: "retro".into(),
            note: "/home/someone/proj/.vibe-anchor/goal/sessions/sid-cn-1/retro.md".into(),
        });
        st.history.push(HistoryEntry {
            ts: 4,
            event: "evidence".into(),
            note: "T2 c2: src/x.rs:1 cargo test 通过".into(),
        });
        st.history.push(HistoryEntry {
            ts: 5,
            event: "validate-passed".into(),
            note: "T3（连续 1 轮）自动记 c1：cargo test 通过".into(),
        });
        st.history.push(HistoryEntry {
            ts: 6,
            event: "review".into(),
            note: "T4: approve：T4 文档已更新".into(),
        });
        st.history.push(HistoryEntry {
            ts: 7,
            event: "review".into(),
            note: "T1: （auto）goal finish 自动生成审查产物".into(),
        });
        st.history.push(HistoryEntry {
            ts: 8,
            event: "phase-skipped".into(),
            note: "T2 verify: 低风险跳过".into(),
        });
        let now = 1_700_000_000;
        let r = render_report(&st, now);
        for bad in [
            "implement -> review",
            "retro -> done",
            "/home/someone",
            "c2:",
            "自动记 c1",
            "（auto）",
            "verify: ",
        ] {
            assert!(!r.contains(bad), "过程记录仍有内部格式 {bad:?}：{r}");
        }
        assert!(r.contains("实现 → 审查"), "{r}");
        assert!(r.contains("回顾 → 全部完成"), "{r}");
        assert!(
            r.contains(".vibe-anchor/goal/sessions/sid-cn-1/retro.md"),
            "{r}"
        );
        assert!(r.contains("第 2 条验收标准"), "{r}");
        assert!(r.contains("T4：approve：T4 文档已更新"), "{r}");
        assert!(r.contains("跳过验证阶段，原因：低风险跳过"), "{r}");

        // status 里的阶段进度用中文，当前任务不用英文 cursor:
        let s = render_status(&st, now);
        assert!(!s.contains("✓research"), "status 阶段仍是英文：{s}");
        assert!(!s.contains("✓implement"), "status 阶段仍是英文：{s}");
        assert!(!s.contains("cursor:"), "status 仍有英文 cursor：{s}");
        assert!(s.contains("当前任务：T1"), "{s}");
        // 复盘里人工完成方式与报告一致
        let mut st2 = state_with(task_with_criteria(1, 2));
        st2.tasks[0].status = "achieved".into();
        st2.tasks[0].auto_achieved = false;
        let rt = render_retro(&st2, now);
        assert!(!rt.contains("人工收尾"), "复盘仍写人工收尾：{rt}");
        assert!(rt.contains("人工确认完成"), "{rt}");
    }

    #[test]
    fn docs_suggested_path_does_not_repeat_task_id_for_cn_title() {
        let st = state_with(task_with_criteria(1, 2));
        let mut t = task_with_criteria(2, 2);
        t.id = "T4".into();
        t.kind = "docs".into();
        t.title = "T4 文档更新：把可读性指南同步为最终实现".into();
        let p = docs_suggested_path(&st, Some(&t), 100);
        assert!(
            p.starts_with("docs/guides/") && p.ends_with("-t4.md"),
            "{p}"
        );
    }
    /// 三条要求的目标，任务全部承接 → 覆盖结果里每条都「已承接」且有证据。
    #[test]
    fn mission_coverage_all_three_requirements_covered() {
        let mut st = state_with(Task {
            id: "T1".into(),
            title: "验收标准门禁".into(),
            criteria: vec!["criteria_audit 拒绝笼统标准：cargo test 输出 3 passed".into()],
            ..Default::default()
        });
        st.mission = "1. 验收标准要可判定，笼统条目直接拒绝；2. 证据要可复核，必须带文件与行号；3. 交付前质询证据与标准是否对得上。".into();
        st.tasks = vec![
            Task {
                id: "T1".into(),
                title: "验收标准门禁".into(),
                description: "criteria_audit 拒绝笼统标准".into(),
                criteria: vec!["criteria_audit 拒绝笼统标准：cargo test 输出 3 passed".into()],
                ..Default::default()
            },
            Task {
                id: "T2".into(),
                title: "证据锚点".into(),
                description: "证据要可复核，必须带文件与行号".into(),
                criteria: vec!["evidence_quality 要求文件:行号：src/goal.rs:1".into()],
                ..Default::default()
            },
            Task {
                id: "T3".into(),
                title: "交付前质询".into(),
                description: "交付前质询证据与标准是否对得上".into(),
                criteria: vec!["quorum_gate 拦住对不上的证据：cargo test 输出 2 passed".into()],
                ..Default::default()
            },
        ];
        let cov = mission_coverage(&st);
        assert_eq!(cov.len(), 3, "三条要求应各成一条：{cov:?}");
        assert!(
            cov.iter().all(|c| c.covered()),
            "三条都应有任务承接：{cov:?}"
        );
        let line = mission_coverage_line(&st);
        assert!(line.contains("全部有任务承接"), "{line}");
        assert!(!line.contains("没有任务承接"), "{line}");
    }

    /// 缺一条：三条要求里第 3 条没有任何任务承接，要点名它并说明「没有任务承接」。
    #[test]
    fn mission_coverage_flags_one_missing_requirement() {
        let mut st = state_with(Task::default());
        st.mission = "1. 验收标准要可判定，笼统条目直接拒绝；2. 证据要可复核，必须带文件与行号；3. 交付前质询证据与标准是否对得上。".into();
        st.tasks = vec![
            Task {
                id: "T1".into(),
                title: "验收标准门禁".into(),
                description: "criteria_audit 拒绝笼统标准".into(),
                criteria: vec!["criteria_audit 拒绝笼统标准：cargo test 输出 3 passed".into()],
                ..Default::default()
            },
            Task {
                id: "T2".into(),
                title: "证据锚点".into(),
                description: "证据要可复核，必须带文件与行号".into(),
                criteria: vec!["evidence_quality 要求文件:行号：src/goal.rs:1".into()],
                ..Default::default()
            },
        ];
        let cov = mission_coverage(&st);
        let missing: Vec<&MissionCoverage> = cov.iter().filter(|c| !c.covered()).collect();
        assert_eq!(missing.len(), 1, "应只缺一条：{cov:?}");
        assert!(
            missing[0].segment.contains("交付前质询"),
            "{}",
            missing[0].segment
        );
        let line = mission_coverage_line(&st);
        assert!(line.contains("没有任务承接"), "{line}");
        assert!(line.contains("交付前质询"), "要点名缺的那条：{line}");
    }

    /// 2 条要求只承接 1 条：报告结论与 verify 都点名缺的那条；补齐任务后结论改成全部承接。
    #[test]
    fn mission_coverage_two_requirements_one_covered_then_fixed() {
        let dir = std::env::temp_dir().join(format!("va-mcov-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let v = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };
        assert_eq!(
            run(&dir, &v(&["plan", "目标一：证据要可复核，必须带文件与行号；目标二：交付前质询证据与标准是否对得上", "--force"])).unwrap(),
            0
        );
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "task-add",
                    "--title",
                    "证据锚点",
                    "--desc",
                    "证据要可复核，必须带文件与行号",
                    "--criteria",
                    "evidence_quality 要求文件:行号：src/goal.rs:1",
                    "--validate",
                    "true",
                    "--methodology",
                    "light",
                    "--kind",
                    "docs",
                    "--risk",
                    "low"
                ])
            )
            .unwrap(),
            0
        );
        // 只承接第 1 条：start 应被目标覆盖门禁拒绝，并点名缺的那条
        let err = run(&dir, &v(&["start"])).unwrap_err();
        assert!(err.contains("目标覆盖未通过"), "{err}");
        assert!(err.contains("交付前质询"), "要点名缺的那条：{err}");
        // 补齐第 2 条的任务后 start 放行
        assert_eq!(
            run(
                &dir,
                &v(&[
                    "task-add",
                    "--title",
                    "交付前质询",
                    "--desc",
                    "交付前质询证据与标准是否对得上",
                    "--criteria",
                    "quorum_gate 拦住对不上的证据：cargo test 输出 2 passed",
                    "--validate",
                    "true",
                    "--methodology",
                    "light",
                    "--kind",
                    "docs",
                    "--risk",
                    "low"
                ])
            )
            .unwrap(),
            0
        );
        assert_eq!(run(&dir, &v(&["start"])).unwrap(), 0);
        let st = load_state(&dir).unwrap();
        // 报告结论：全部承接
        let report = render_report_with_dir(&st, 1000, &dir);
        assert!(
            report.contains("2 条要求已全部有任务承接") || report.contains("已全部有任务承接"),
            "报告结论应说全部承接：{report}"
        );
        // 缺的那条补齐前：报告结论要点名（用同一条 goal 去掉第 2 个任务验证）
        let mut st2 = st.clone();
        st2.tasks.retain(|t| t.id == "T1");
        let report2 = render_report_with_dir(&st2, 1000, &dir);
        assert!(
            report2.contains("没有任务承接") && report2.contains("交付前质询"),
            "报告结论应点名缺的那条：{report2}"
        );
        // verify：在同一目录里把第 2 个任务删掉后跑 verify，应 FAIL 并点名
        assert_eq!(run(&dir, &v(&["task-rm", "T2"])).unwrap(), 0);
        let out = run(&dir, &v(&["verify"]));
        // verify 只在各项都通过时返回 0；这里阶段/证据没过必然非 0，只看输出里的目标覆盖行
        let _ = out;
        let st3 = load_state(&dir).unwrap();
        let line = mission_coverage_line(&st3);
        assert!(
            line.contains("没有任务承接") && line.contains("交付前质询"),
            "verify 用的同一措辞应点名缺的那条：{line}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 历史目标回归（真机回放）：本机 5 个真实 goal 的 mission 与任务原样搬进来，
    /// 这 5 个 goal 都已经把要求做完了——覆盖判定不许在其中任何一条上判「没有任务承接」。
    /// 这些文本是从真实会话 state 里摘出来的（去掉本机路径与个人信息），
    /// 用它们守住误伤率：新增主题组或收紧阈值只要把其中一条判成空转，这个测试就会红。
    #[test]
    fn mission_coverage_does_not_false_alarm_on_past_goals() {
        // (goal 简述, mission, [(任务标题, 任务描述)…])，全部为真实历史数据
        let cases: Vec<(&str, &str, Vec<(&str, &str)>)> = vec![
            (
                "预算识别与早停",
                "继续迭代完善 vibe-goal 的自动化迭代能力：(1) 识别用户提示词里自带的预算（要工作多久 / 花多少 token / 迭代多少轮），自动转成 goal 预算；(2) 当用户给了 100 轮但 20 轮就达成时，怎么判断「什么时候停」——既不半途而废，也不空转烧 token，把这套平衡方法论写进 skill/提示层；(3) 落地实现 + 测试 + 文档。",
                vec![
                    (
                        "从目标文本自动识别预算并让 start 沿用",
                        "新增纯函数 infer_budget_text 从用户目标文本识别轮次/token/时长预算（中文：100 轮、迭代 20 次、5m tokens、4 小时），plan 记录到 state，start 无参数时沿用",
                    ),
                    (
                        "Stop/续跑提示加入预算平衡与早停方法论",
                        "在续跑提示（compact 与完整版）加入【预算平衡】一行判定：任务已全达成时直接收尾，预算用够 80% 且任务没收尾时优先收尾",
                    ),
                    (
                        "收尾报告呈现预算利用率与早停效益",
                        "在 goal 达成时的交付报告与复盘中加入「预算利用率」段：各轴已用/总量与早停省下的轮次",
                    ),
                    (
                        "文档：预算识别与何时停方法论",
                        "新建 docs/guides 下的预算识别与早停文档，并在 docs/README.md 补索引",
                    ),
                ],
            ),
            (
                "官网重做",
                "官网第二轮：1) 用户是傻子也能一眼看到重点——首屏必须一句话说死这是什么/给谁/解决什么，重点信息要压倒性地突出；2) 信息传递表现太保守——要用更大胆的图形、动效、对比、数据可视化把主张砸到脸上，而不是温和的点缀",
                vec![
                    (
                        "首屏只说一件事：单一主张与压倒性层级",
                        "现在的首屏是 kicker + 两行标题 + 长副标题 + 两个按钮 + 三条徽标 + 装饰轨道并列，读者没有一个能被抓住的主张。改成一句话说死这是什么/给谁/解决什么，标题与副标题拉开层级",
                    ),
                    (
                        "加一条人人看得懂的痛点到结果对照带",
                        "在中段前插入一条大字对照：左边是大家现在的处境，右边是 vibe-goal 的产出（带验收证据的交付），用对比把主张砸出来",
                    ),
                    (
                        "整个站点换成大字号与高对比的传单式骨架",
                        "现在所有区块是同一套小字号卡片节奏，读者扫不出层级。改成传单式骨架：每个区块一个巨大编号与大字论点，高对比配色",
                    ),
                    (
                        "把主张做成会动的数据可视化",
                        "把证据门控、连续两轮 validate、拒绝率、每轮消耗这些抽象说法变成会动的可视化——数字滚动、进度条与对比图",
                    ),
                    (
                        "重拍三档截图并更新设计文档",
                        "用新一轮的视觉效果重生成 docs/design 的三张截图，设计文档补上重点优先的层级规则",
                    ),
                ],
            ),
            (
                "仓库转为公开",
                "把当前仓库 vibe-coding-labs/vibe-goal 从私有改为 public：公开前完成密钥/凭据/内网信息审计并修复；补齐开源元数据；发布 v0.1.0 Release 供 install.sh release 模式使用；切换可见性并以匿名身份核验。",
                vec![
                    (
                        "审计并修复公开前的敏感信息",
                        "全仓库（工作区 + 全部提交历史）扫描密钥/凭据/token/私钥/内网 IP/个人邮箱/本机路径；修复所有可被匿名访问泄露的内容；补一个可重复运行的审计脚本/测试防回归",
                    ),
                    (
                        "补齐开源元数据与文档",
                        "对齐已公开仓库的做法：GitHub 仓库 description/topics/homepage 与 README 状态表、License 声明",
                    ),
                    (
                        "发布 v0.1.0 Release 与发布流水线",
                        "让 install.sh release 模式可用：新增 release 工作流（tag 触发，多平台 tar.gz 产物）",
                    ),
                    (
                        "切换仓库为 public 并匿名核验",
                        "把仓库改为 public；核验匿名可访问 README/LICENSE 与 Release 下载链接",
                    ),
                ],
            ),
            (
                "日志与轮转",
                "1. 继续完善我们的工具，看下把所有的操作记录、运行记录，我们都要有完整的日志能够查看；2. 当然是需要考虑轮转与磁盘占用大小的限制的",
                vec![
                    (
                        "统一结构化操作/运行日志（goal.log 采集）",
                        "新增 state 目录下的 goal.log（JSON Lines）：在 run() 入口统一记录每次子命令、参数、退出码与耗时，所有操作记录与运行记录都能查看",
                    ),
                    (
                        "vibe-goal logs 查看命令（可读/过滤/JSON/watchdog）",
                        "新增 logs 子命令：默认显示当前项目最近 50 条 goal.log 记录（合并读取轮转分片，从新到旧），支持 grep 过滤与 JSON 输出",
                    ),
                    (
                        "日志轮转、磁盘上限与 archive 清理",
                        "配置里提供轮转与占用上限：goal.log 按大小轮转、保留 N 份、超过磁盘上限时清理最旧分片",
                    ),
                    (
                        "日志与轮转文档、帮助与 README 更新",
                        "更新 README 状态表与「日志与轮转」章节，更新 help 输出中的 logs 用法",
                    ),
                ],
            ),
        ];
        for (name, mission, raw_tasks) in cases {
            let mut st = state_with(Task::default());
            st.mission = mission.to_string();
            st.tasks = raw_tasks
                .iter()
                .enumerate()
                .map(|(i, (title, desc))| Task {
                    id: format!("T{}", i + 1),
                    title: (*title).to_string(),
                    description: (*desc).to_string(),
                    ..Default::default()
                })
                .collect();
            let cov = mission_coverage(&st);
            assert!(!cov.is_empty(), "{name}：应能切出要求片段");
            let missing: Vec<&MissionCoverage> = cov.iter().filter(|c| !c.covered()).collect();
            assert!(
                missing.is_empty(),
                "{name}：已达成 goal 被误判空转：{:?}",
                missing
                    .iter()
                    .map(|c| c.segment.clone())
                    .collect::<Vec<_>>()
            );
            let line = mission_coverage_line(&st);
            assert!(line.contains("全部有任务承接"), "{name}：{line}");
        }
    }

    /// 覆盖率空转识别要敏感：真实存在「任务做了但目标要求没落地」时，必须点名。
    #[test]
    fn mission_coverage_points_at_real_gap() {
        let mut st = state_with(Task::default());
        st.mission =
            "把官网首屏改成一屏一件事，并补一版会动的数据可视化；同时给 README 增加安装截图。"
                .into();
        st.tasks = vec![Task {
            id: "T1".into(),
            title: "首屏只说一件事：单一主张与压倒性层级".into(),
            description: "首屏改成一屏一句话说清这是什么/给谁/解决什么".into(),
            ..Default::default()
        }];
        let cov = mission_coverage(&st);
        let missing: Vec<&MissionCoverage> = cov.iter().filter(|c| !c.covered()).collect();
        assert!(!missing.is_empty(), "应点名未承接的要求：{cov:?}");
        let segs: Vec<&str> = missing.iter().map(|c| c.segment.as_str()).collect();
        assert!(
            segs.iter().any(|s| s.contains("数据可视化")),
            "缺数据可视化那条应被点名：{segs:?}"
        );
    }

    /// 读 goal.log（含轮转分片）并解析成 JSON 对象列表。
    fn goal_log_entries(path: &Path) -> Vec<serde_json::Value> {
        let mut out = Vec::new();
        for line in crate::events::read_all_lines(path) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) {
                out.push(v);
            }
        }
        out
    }

    fn log_str<'a>(v: &'a serde_json::Value, k: &str) -> &'a str {
        v.get(k).and_then(|x| x.as_str()).unwrap_or("")
    }

    #[test]
    fn goal_log_cmd_events_cover_subcommands_and_sanitize_argv() {
        let root = std::env::temp_dir().join(format!("vg-goallog-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        std::fs::write(proj.join("src/a.txt"), "line1\nline2\nline3\n").unwrap();
        let _lg = crate::goallog::with_log_path_for_tests(root.join("goal.log"));
        let _cfg = crate::goallog::with_log_config_for_tests(crate::config::Logging {
            goal_log_mb: 0,
            max_total_mb: 0,
            ..Default::default()
        });
        let _sid = apply_session_override(Some("s1".into()));
        let _tmx = apply_tmux_override(Some(String::new()));
        let sv = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mission = "补齐 vibe goal 操作日志测试覆盖";
        let criteria = "goal.log 的 cmd 事件含 outcome 与 duration_ms 字段，单测覆盖 3 个口径;;history 事件按顺序记录 plan-created 与 task-added 及 started，cargo test 输出 passed";
        let steps: Vec<(Vec<&str>, bool)> = vec![
            (vec!["plan", mission], true),
            (
                vec![
                    "task-add",
                    "--title",
                    "补齐 vibe goal 操作日志测试覆盖",
                    "--desc",
                    "补齐 vibe goal 操作日志测试覆盖",
                    "--criteria",
                    criteria,
                    "--validate",
                    "true",
                    "--methodology",
                    "light",
                    "--kind",
                    "docs",
                    "--risk",
                    "low",
                    "--rounds",
                    "2",
                ],
                true,
            ),
            (vec!["start", "--turns", "3"], true),
            (
                vec![
                    "evidence",
                    "--criterion",
                    "1",
                    "src/a.txt:1 验证 goal.log 的 cmd 事件含 outcome 与 duration_ms 与 session_id 字段，cargo test 输出 passed 3 条",
                    "--criterion",
                    "2",
                    "src/a.txt:2 验证 history 事件按顺序记录 plan-created 与 task-added 及 started，exit 0",
                ],
                true,
            ),
            (vec!["phase", "list"], true),
            (
                vec![
                    "extend",
                    "--turns",
                    "6",
                    "--token",
                    "abc123",
                    "--api-key=sk-xyz",
                    "--password",
                    "hunter2",
                ],
                true,
            ),
            (vec!["logs", "--help"], true),
            (vec!["bogus"], false),
            (vec!["achieve"], false),
            (vec!["rotate"], false),
            (vec!["finish"], true),
        ];
        let mut expect_cmds: Vec<&str> = Vec::new();
        for (args, should_ok) in &steps {
            expect_cmds.push(args[0]);
            let res = run(&proj, &sv(args));
            match res {
                Ok(_) => assert!(*should_ok, "步骤 {args:?} 预期失败却成功"),
                Err(e) => {
                    assert!(!*should_ok, "步骤 {args:?} 预期成功却失败：{e}");
                    assert!(!e.is_empty());
                }
            }
            if args[0] == "start" {
                // 单测进程里 VIBE_ANCHOR_SESSION 可能指向真实的 tmux 会话；这里显式钉一个不存在的绑定，
                // 让后面的 rotate 在只读的 pane 查找阶段就失败，不会走到 rebuild。
                let mut st = load_state_for(&proj, "s1").unwrap();
                st.bound_tmux_session = "va-free-gtest".into();
                save_state_for(&proj, "s1", &st).unwrap();
            }
        }
        let entries = goal_log_entries(&root.join("goal.log"));
        let st = load_state_for(&proj, "s1").unwrap();
        let cmds: Vec<&str> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "cmd")
            .map(|v| log_str(v, "cmd"))
            .collect();
        assert_eq!(cmds, expect_cmds, "cmd 事件应覆盖全部子命令调用：{cmds:?}");
        let cmd_rows: Vec<&serde_json::Value> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "cmd")
            .collect();
        for (row, (args, should_ok)) in cmd_rows.iter().zip(&steps) {
            let sub = args[0];
            let outcome = log_str(row, "outcome");
            if sub == "finish" {
                assert!(
                    outcome == "ok" || outcome == "err",
                    "finish 的 outcome 应是 ok/err：{row}"
                );
            } else {
                let want = if *should_ok { "ok" } else { "err" };
                assert_eq!(outcome, want, "{sub} 的 outcome 不对：{row}");
            }
            assert!(
                row.get("duration_ms").and_then(|x| x.as_u64()).is_some(),
                "{sub} 缺 duration_ms：{row}"
            );
            assert!(
                same_dir(log_str(row, "dir"), &proj.to_string_lossy()),
                "{sub} 的 dir 应是项目目录：{row}"
            );
            assert_eq!(
                log_str(row, "goal_id"),
                st.goal_id,
                "{sub} 缺 goal_id：{row}"
            );
            assert_eq!(
                log_str(row, "session_id"),
                "s1",
                "{sub} 缺 session_id：{row}"
            );
            if outcome == "ok" {
                assert_eq!(
                    row.get("exit_code").and_then(|x| x.as_i64()),
                    Some(0),
                    "{sub}: {row}"
                );
                assert!(row.get("error").is_none(), "{sub} 成功不应带 error：{row}");
            } else {
                assert!(
                    !log_str(row, "error").is_empty(),
                    "{sub} 失败应记录 error：{row}"
                );
                assert!(
                    row.get("exit_code").is_none(),
                    "{sub} 失败不应带 exit_code：{row}"
                );
            }
        }
        // 敏感参数脱敏（argv 里不含明文）
        let extend_row = cmd_rows
            .iter()
            .find(|r| log_str(r, "cmd") == "extend")
            .unwrap();
        assert_eq!(
            log_str(extend_row, "argv_sanitized"),
            "extend --turns 6 --token *** --api-key=*** --password ***"
        );
        let all_text = crate::events::read_all_lines(&root.join("goal.log")).join("\n");
        for secret in ["abc123", "sk-xyz", "hunter2"] {
            assert!(
                !all_text.contains(secret),
                "明文敏感值 {secret} 不应写入日志"
            );
        }
        // validate 事件：achieve/finish 里的 validate 命令 `true`
        let vals: Vec<&serde_json::Value> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "validate")
            .collect();
        assert!(!vals.is_empty(), "应有 validate 事件");
        for v in &vals {
            assert_eq!(log_str(v, "cmd"), "true", "validate cmd 字段：{v}");
            assert!(
                matches!(log_str(v, "outcome"), "passed" | "failed" | "timeout"),
                "validate outcome 字段：{v}"
            );
            assert!(v.get("duration_ms").and_then(|x| x.as_u64()).is_some());
            assert!(same_dir(log_str(v, "dir"), &proj.to_string_lossy()), "{v}");
        }
        // history 事件顺序与字段
        let hist: Vec<&serde_json::Value> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "history")
            .collect();
        let hevs: Vec<&str> = hist.iter().map(|v| log_str(v, "history_event")).collect();
        let prefix = [
            "plan-created",
            "task-added",
            "auto-approved",
            "started",
            "evidence",
            "evidence",
        ];
        assert!(hevs.len() >= prefix.len(), "history 事件太少：{hevs:?}");
        assert_eq!(&hevs[..prefix.len()], &prefix, "history 顺序：{hevs:?}");
        for v in &hist {
            assert_eq!(log_str(v, "goal_id"), st.goal_id, "history 缺 goal_id：{v}");
            assert_eq!(log_str(v, "session_id"), "s1", "history 缺 session_id：{v}");
            assert!(
                same_dir(log_str(v, "dir"), &proj.to_string_lossy()),
                "history 缺 dir：{v}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn goal_log_validate_events_record_passed_failed_timeout() {
        let root = std::env::temp_dir().join(format!("vg-goallog-val-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let d = root.join("d");
        std::fs::create_dir_all(&d).unwrap();
        let _lg = crate::goallog::with_log_path_for_tests(root.join("goal.log"));
        let _cfg = crate::goallog::with_log_config_for_tests(crate::config::Logging {
            goal_log_mb: 0,
            max_total_mb: 0,
            ..Default::default()
        });
        let ok = run_validate_with_timeout(&d, "echo 42 passed", 5);
        assert!(ok.is_ok(), "echo 应成功：{ok:?}");
        let ok_s = ok.unwrap();
        assert!(
            ok_s.contains("42 passed") && ok_s.contains("exit 0"),
            "{ok_s}"
        );
        let bad = run_validate_with_timeout(&d, "echo boom-line >&2; exit 3", 5);
        assert!(bad.is_err(), "exit 3 应失败：{bad:?}");
        let bad_s = bad.unwrap_err();
        assert!(bad_s.contains("boom-line"), "{bad_s}");
        assert!(bad_s.contains("退出码"), "{bad_s}");
        let slow = run_validate_with_timeout(&d, "sleep 30", 1);
        assert!(slow.is_err(), "sleep 30 超时应失败：{slow:?}");
        let slow_s = slow.unwrap_err();
        assert!(slow_s.contains("超时（1s）已终止"), "{slow_s}");
        let entries = goal_log_entries(&root.join("goal.log"));
        let vals: Vec<&serde_json::Value> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "validate")
            .collect();
        assert_eq!(vals.len(), 3, "三次 validate 应各写一条事件：{vals:?}");
        let outcomes: Vec<&str> = vals.iter().map(|v| log_str(v, "outcome")).collect();
        assert_eq!(outcomes, vec!["passed", "failed", "timeout"]);
        let cmds: Vec<&str> = vals.iter().map(|v| log_str(v, "cmd")).collect();
        assert_eq!(
            cmds,
            vec!["echo 42 passed", "echo boom-line >&2; exit 3", "sleep 30"]
        );
        for (v, frag) in vals
            .iter()
            .zip(["42 passed", "boom-line", "超时（1s）已终止"])
        {
            assert!(
                v.get("duration_ms").and_then(|x| x.as_u64()).is_some(),
                "{v}"
            );
            assert!(same_dir(log_str(v, "dir"), &d.to_string_lossy()), "{v}");
            assert!(
                log_str(v, "summary").contains(frag),
                "summary 应含 {frag}：{v}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn goal_log_hook_decisions_turn_achieved_budget_paused() {
        let root = std::env::temp_dir().join(format!("vg-goallog-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _tmx = apply_tmux_override(Some(String::new()));
        let base_task = || Task {
            id: "T1".into(),
            title: "t".into(),
            status: "active".into(),
            ..Default::default()
        };
        // 每个 case 独立子目录、独立 goal.log，互不干扰
        let cases: Vec<(&str, GoalState, &str, &str)> = {
            let mut st_turn = state_with(base_task());
            st_turn.goal_id = "g-hook-turn".into();
            st_turn.session_id = "s1".into();
            st_turn.budget.turns_max = 5;
            let mut st_ach = state_with(base_task());
            st_ach.goal_id = "g-hook-ach".into();
            st_ach.session_id = "s1".into();
            let mut st_budget = state_with(base_task());
            st_budget.goal_id = "g-hook-budget".into();
            st_budget.session_id = "s1".into();
            st_budget.budget.turns_max = 3;
            st_budget.budget.turns_used = 3;
            let mut st_paused = state_with(base_task());
            st_paused.goal_id = "g-hook-paused".into();
            st_paused.session_id = "s1".into();
            st_paused.consecutive_blocks = 29;
            st_paused.last_progress_at = 1;
            vec![
                ("turn", st_turn, "decision=turn", ""),
                (
                    "achieved",
                    st_ach,
                    "decision=achieved",
                    "<task-status>achieved</task-status>",
                ),
                ("budget-limited", st_budget, "decision=budget-limited", ""),
                ("auto-paused", st_paused, "decision=auto-paused", ""),
            ]
        };
        for (name, mut st, _, msg) in cases {
            let sub = root.join(name);
            std::fs::create_dir_all(&sub).unwrap();
            st.tasks[0].phases.clear();
            save_state_for(&sub, "s1", &st).unwrap();
            let _lg = crate::goallog::with_log_path_for_tests(sub.join("goal.log"));
            let _cfg = crate::goallog::with_log_config_for_tests(crate::config::Logging {
                goal_log_mb: 0,
                max_total_mb: 0,
                ..Default::default()
            });
            let _sid = apply_session_override(Some("s1".into()));
            let input = HookInput {
                session_id: "s1".into(),
                transcript_path: String::new(),
                cwd: sub.to_string_lossy().to_string(),
                stop_hook_active: false,
                last_assistant_message: msg.into(),
            };
            let code = cmd_hook_with_input_env(&input, "").unwrap();
            assert_eq!(code, 0, "{name} hook 应返回 0");
            let after = load_state_for(&sub, "s1").unwrap();
            match name {
                "turn" => {
                    assert_eq!(after.lifecycle, L_PURSUING, "turn 应保持 pursuing");
                    assert_eq!(after.budget.turns_used, 1, "turn 应 +1");
                    assert!(
                        after.history.iter().any(|h| h.event == "turn")
                            || after.budget.turns_used == 1,
                        "turn 应记一次往返"
                    );
                }
                "achieved" => {
                    assert_eq!(after.lifecycle, L_ACHIEVED, "应进入 achieved");
                    assert_eq!(
                        after.ended_reason.as_deref(),
                        Some("all tasks achieved"),
                        "achieved 原因"
                    );
                    let hevs: Vec<&str> = after.history.iter().map(|h| h.event.as_str()).collect();
                    assert!(hevs.contains(&"task-achieved(tag)"), "{hevs:?}");
                    assert!(hevs.contains(&"achieved"), "{hevs:?}");
                }
                "budget-limited" => {
                    assert_eq!(after.lifecycle, L_BUDGET, "应进入 budget-limited");
                    assert!(
                        after
                            .ended_reason
                            .as_deref()
                            .unwrap_or("")
                            .contains("budget exhausted: turns"),
                        "{:?}",
                        after.ended_reason
                    );
                    let h = after
                        .history
                        .iter()
                        .find(|h| h.event == "budget-limited")
                        .expect("应有 budget-limited history");
                    assert_eq!(h.note, "turns");
                }
                "auto-paused" => {
                    assert_eq!(after.lifecycle, L_PAUSED, "应进入 paused");
                    assert!(after.budget.paused_at > 0, "应记录 paused_at");
                    assert_eq!(after.consecutive_blocks, 30, "连续 block 数应累加到 30");
                    let h = after
                        .history
                        .iter()
                        .find(|h| h.event == "auto-paused")
                        .expect("应有 auto-paused history");
                    assert!(h.note.contains("连续 30 轮无进展"), "{}", h.note);
                }
                _ => unreachable!(),
            }
            let entries = goal_log_entries(&sub.join("goal.log"));
            let hooks: Vec<&serde_json::Value> = entries
                .iter()
                .filter(|v| log_str(v, "event") == "hook")
                .collect();
            assert_eq!(
                hooks.len(),
                1,
                "{name} 应恰好写一条 hook 决策事件：{entries:?}"
            );
            let v = hooks[0];
            let want_decision = match name {
                "turn" => "turn",
                "achieved" => "achieved",
                "budget-limited" => "budget-limited",
                "auto-paused" => "auto-paused",
                _ => unreachable!(),
            };
            assert_eq!(log_str(v, "decision"), want_decision, "{name}: {v}");
            assert_eq!(log_str(v, "goal_id"), st.goal_id, "{name}: {v}");
            assert_eq!(log_str(v, "session_id"), "s1", "{name}: {v}");
            if name == "achieved" {
                // 全部任务达成后 cursor 清空
                assert_eq!(log_str(v, "cursor"), "", "{name}: {v}");
            } else {
                assert_eq!(log_str(v, "cursor"), "T1", "{name}: {v}");
            }
            assert!(
                same_dir(log_str(v, "dir"), &sub.to_string_lossy()),
                "{name}: {v}"
            );
            let detail = log_str(v, "detail");
            match name {
                "turn" => {
                    assert!(detail.contains("turn 1/5"), "{detail}");
                    assert_eq!(v.get("turns_used").and_then(|x| x.as_u64()), Some(1));
                    assert_eq!(v.get("turns_max").and_then(|x| x.as_u64()), Some(5));
                }
                "achieved" => assert!(detail.contains("全部任务已验收完成"), "{detail}"),
                "budget-limited" => {
                    assert_eq!(log_str(v, "axis"), "turns", "{v}");
                    assert!(detail.contains("budget-limited：turns"), "{detail}");
                }
                "auto-paused" => {
                    assert!(detail.contains("连续 30 轮无进展"), "{detail}");
                    assert_eq!(
                        v.get("consecutive_blocks").and_then(|x| x.as_u64()),
                        Some(30)
                    );
                }
                _ => unreachable!(),
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn goal_log_archive_event_and_prune_keep_and_size() {
        let root = std::env::temp_dir().join(format!("vg-goallog-arch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        let _lg = crate::goallog::with_log_path_for_tests(root.join("goal.log"));
        let _cfg = crate::goallog::with_log_config_for_tests(crate::config::Logging {
            goal_log_mb: 0,
            max_total_mb: 0,
            ..Default::default()
        });
        let _tmx = apply_tmux_override(Some(String::new()));
        let src = root.join("transcript.jsonl");
        std::fs::write(&src, "{\"type\":\"assistant\"}\n".repeat(20)).unwrap();
        let mut st = state_with(task_with_criteria(1, 1));
        st.goal_id = "g-arch".into();
        st.session_id = "s1".into();
        st.transcript_path = src.to_string_lossy().to_string();
        save_state_for(&proj, "s1", &st).unwrap();
        let dst = archive_transcript_for(&proj, "s1", &st, 1_700_000_000).expect("应归档成功");
        assert!(dst.is_file(), "归档文件应存在：{}", dst.display());
        assert_eq!(
            std::fs::read(&dst).unwrap(),
            std::fs::read(&src).unwrap(),
            "归档内容应等于 transcript"
        );
        assert_eq!(
            dst.parent(),
            Some(goal_dir_for(&proj, "s1").join("archive").as_path()),
            "归档应落在会话 archive 目录"
        );
        assert!(
            dst.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .starts_with("1700000000-"),
            "归档文件名应以时间戳开头：{}",
            dst.display()
        );
        // 日志里的 keep/max_bytes 来自 Config::load()（不读线程覆盖），按同一来源算期望值
        let expect = crate::config::Config::load()
            .map(|c| c.logging)
            .unwrap_or_default();
        let entries = goal_log_entries(&root.join("goal.log"));
        let arch: Vec<&serde_json::Value> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "archive")
            .collect();
        assert_eq!(arch.len(), 1, "应有一条 archive 事件：{arch:?}");
        let v = arch[0];
        assert_eq!(log_str(v, "dir"), proj.to_string_lossy(), "{v}");
        assert_eq!(log_str(v, "goal_id"), "g-arch", "{v}");
        assert_eq!(log_str(v, "session_id"), "s1", "{v}");
        assert_eq!(log_str(v, "archived"), dst.to_string_lossy(), "{v}");
        assert_eq!(
            v.get("archive_bytes").and_then(|x| x.as_u64()),
            Some(std::fs::metadata(&src).unwrap().len()),
            "{v}"
        );
        assert_eq!(
            v.get("keep").and_then(|x| x.as_u64()),
            Some(expect.archive_keep as u64),
            "{v}"
        );
        assert_eq!(
            v.get("max_bytes").and_then(|x| x.as_u64()),
            Some(expect.archive_max_bytes()),
            "{v}"
        );
        assert_eq!(v.get("removed").and_then(|x| x.as_u64()), Some(0), "{v}");
        assert_eq!(
            v.get("removed_bytes").and_then(|x| x.as_u64()),
            Some(0),
            "{v}"
        );
        assert!(log_str(v, "detail").contains("归档 transcript"), "{v}");

        // 直接测 prune_archive_dir：份数触发 / 大小触发 / 始终保留最新 1 份
        let set_mtime = |p: &Path, secs: u64| {
            let f = std::fs::File::options().write(true).open(p).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
                .unwrap();
        };
        let make_dir = |name: &str, sizes: &[(u64, usize)]| -> PathBuf {
            let ad = root.join(name);
            std::fs::create_dir_all(&ad).unwrap();
            for (secs, bytes) in sizes {
                let p = ad.join(format!("a-{secs}.bin"));
                std::fs::write(&p, vec![b'x'; *bytes]).unwrap();
                set_mtime(&p, *secs);
            }
            ad
        };
        // 份数上限：5 份 × 10B，keep=2 → 删最旧 3 份，最旧的是 mtime 最小的
        let ad = make_dir("by-count", &[(1, 10), (2, 10), (3, 10), (4, 10), (5, 10)]);
        let lg = crate::config::Logging {
            archive_keep: 2,
            archive_max_mb: 0,
            ..Default::default()
        };
        let s = prune_archive_dir(&ad, &lg);
        assert_eq!(s.files_removed, 3, "{s:?}");
        assert_eq!(s.bytes_removed, 30, "{s:?}");
        assert_eq!(s.files_kept, 2, "{s:?}");
        assert_eq!(s.bytes_kept, 20, "{s:?}");
        assert!(
            !ad.join("a-1.bin").exists() && !ad.join("a-3.bin").exists(),
            "最旧的 3 份应被删"
        );
        assert!(
            ad.join("a-4.bin").exists() && ad.join("a-5.bin").exists(),
            "最新的 2 份应保留"
        );
        // 大小上限：5 份 × 300KiB，keep=0（不按份数）max=1MiB → 删最旧 2 份到 ≤1MiB
        let kib300 = 300 * 1024;
        let ad = make_dir(
            "by-size",
            &[
                (1, kib300),
                (2, kib300),
                (3, kib300),
                (4, kib300),
                (5, kib300),
            ],
        );
        let lg = crate::config::Logging {
            archive_keep: 0,
            archive_max_mb: 1,
            ..Default::default()
        };
        let s = prune_archive_dir(&ad, &lg);
        assert_eq!(s.files_removed, 2, "{s:?}");
        assert_eq!(s.bytes_removed, (2 * kib300) as u64, "{s:?}");
        assert_eq!(s.files_kept, 3, "{s:?}");
        assert_eq!(s.bytes_kept, (3 * kib300) as u64, "{s:?}");
        assert!(ad.join("a-3.bin").exists() && ad.join("a-5.bin").exists());
        assert!(!ad.join("a-1.bin").exists() && !ad.join("a-2.bin").exists());
        // 始终保留最新 1 份：2 份 × 700KiB > 1MiB，但只删到剩 1 份
        let kib700 = 700 * 1024;
        let ad = make_dir("keep-one", &[(1, kib700), (2, kib700)]);
        let lg = crate::config::Logging {
            archive_keep: 0,
            archive_max_mb: 1,
            ..Default::default()
        };
        let s = prune_archive_dir(&ad, &lg);
        assert_eq!(s.files_removed, 1, "{s:?}");
        assert_eq!(s.files_kept, 1, "{s:?}");
        assert_eq!(s.bytes_kept, kib700 as u64, "{s:?}");
        assert!(ad.join("a-2.bin").exists(), "最新一份必须保留");
        // 单份就超上限：也不能删（至少留最新 1 份）
        let ad = make_dir("single-over", &[(1, 1_200_000)]);
        let s = prune_archive_dir(&ad, &lg);
        assert_eq!(s.files_removed, 0, "{s:?}");
        assert_eq!(s.files_kept, 1, "{s:?}");
        assert!(ad.join("a-1.bin").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn goal_log_subprocess_plan_task_add_start_writes_cmd_and_history() {
        let root = std::env::temp_dir().join(format!("vg-goallog-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let gstate = root.join("gstate");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        for d in [&proj, &gstate, &st_dir, &cfgdir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let mission = "补齐 vibe goal 操作日志的端到端测试覆盖";
        let criteria = "goal.log 的 cmd 事件含 outcome 与 duration_ms 字段，单测覆盖 3 个口径;;history 事件按顺序记录 plan-created 与 task-added 及 started，cargo test 输出 passed";
        let run_cli = |args: &[&str]| {
            let out = std::process::Command::new(&tb)
                .args(args)
                .current_dir(&proj)
                .env("VIBE_GOAL_STATE_DIR", &gstate)
                .env("VIBE_ANCHOR_STATE_DIR", &st_dir)
                .env("VIBE_ANCHOR_CONFIG", &cfg)
                .env("CLAUDE_CODE_SESSION_ID", "e2e-s1")
                .env_remove("VIBE_ANCHOR_SESSION")
                .env_remove("VIBE_ANCHOR_DIR")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "子进程 {args:?} 失败：\nstdout={}\nstderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_cli(&["plan", mission]);
        run_cli(&[
            "task-add",
            "--title",
            "补齐 vibe goal 操作日志的端到端测试覆盖",
            "--desc",
            "补齐 vibe goal 操作日志的端到端测试覆盖",
            "--criteria",
            criteria,
            "--validate",
            "true",
            "--methodology",
            "light",
            "--kind",
            "docs",
            "--risk",
            "low",
        ]);
        run_cli(&["start", "--turns", "3"]);

        let log_path = gstate.join("goal.log");
        assert!(
            log_path.is_file(),
            "goal.log 应写到 VIBE_GOAL_STATE_DIR：{}",
            log_path.display()
        );
        let entries = goal_log_entries(&log_path);
        let cmd_rows: Vec<&serde_json::Value> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "cmd")
            .collect();
        let cmds: Vec<&str> = cmd_rows.iter().map(|v| log_str(v, "cmd")).collect();
        assert_eq!(
            cmds,
            vec!["plan", "task-add", "start"],
            "cmd 事件顺序：{cmds:?}"
        );
        let st = load_state_for(&proj, "e2e-s1").unwrap();
        for (row, sub) in cmd_rows.iter().zip(["plan", "task-add", "start"]) {
            assert_eq!(log_str(row, "cmd"), sub);
            assert_eq!(log_str(row, "outcome"), "ok", "{sub}: {row}");
            assert_eq!(
                row.get("exit_code").and_then(|x| x.as_i64()),
                Some(0),
                "{sub}: {row}"
            );
            assert!(
                row.get("duration_ms").and_then(|x| x.as_u64()).is_some(),
                "{sub}: {row}"
            );
            assert!(
                same_dir(log_str(row, "dir"), &proj.to_string_lossy()),
                "{sub}: {row}"
            );
            assert_eq!(log_str(row, "goal_id"), st.goal_id, "{sub}: {row}");
            assert_eq!(log_str(row, "session_id"), "e2e-s1", "{sub}: {row}");
        }
        let hist: Vec<&serde_json::Value> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "history")
            .collect();
        let hevs: Vec<&str> = hist.iter().map(|v| log_str(v, "history_event")).collect();
        assert_eq!(
            hevs,
            vec!["plan-created", "task-added", "auto-approved", "started"],
            "history 事件顺序：{hevs:?}"
        );
        for v in &hist {
            assert_eq!(log_str(v, "goal_id"), st.goal_id, "{v}");
            assert_eq!(log_str(v, "session_id"), "e2e-s1", "{v}");
            assert!(same_dir(log_str(v, "dir"), &proj.to_string_lossy()), "{v}");
        }
        let started = hist
            .iter()
            .find(|v| log_str(v, "history_event") == "started")
            .unwrap();
        assert_eq!(log_str(started, "cursor"), "T1", "{started}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn goal_log_watchdog_e2e_records_actions_and_verbose() {
        let root = std::env::temp_dir().join(format!("vg-goallog-wd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let bin = root.join("bin");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        for d in [&proj, &bin, &st_dir, &cfgdir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let dstr = proj.to_string_lossy().to_string();
        let bin_s = bin.to_string_lossy().to_string();
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let run_wd = |tag: &str, attached: &str, verbose: bool| -> Vec<serde_json::Value> {
            let panes = root.join(format!("panes-{tag}.txt"));
            std::fs::write(
                &panes,
                format!(
                    "va-a-1\tw1\t%1\t{attached}\t1700000000\t1700000000\t0\tnone\t0\tbash\t{d}\t80\t24\t{d}\tcc\tclaude\tauto\t\t1700000000\t1700000000\n",
                    d = dstr
                ),
            )
            .unwrap();
            let shim = format!(
                "#!/bin/sh\ncase \"$*\" in\n *list-panes*) cat \"{p}\"; exit 0;;\n\
                 *capture-pane*) printf '❯ \\n'; exit 0;;\n\
                 *display-message*) printf '0\\n'; exit 0;;\nesac\nexit 0\n",
                p = panes.display()
            );
            std::fs::write(bin.join("tmux"), shim).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perm = std::fs::metadata(bin.join("tmux")).unwrap().permissions();
                perm.set_mode(0o755);
                std::fs::set_permissions(bin.join("tmux"), perm).unwrap();
            }
            let gstate = root.join(format!("gstate-{tag}"));
            let mut args: Vec<&str> =
                vec!["watchdog", "--dir", &dstr, "--auto", "--stall-secs", "600"];
            if verbose {
                args.push("--verbose");
            }
            let out = std::process::Command::new(&tb)
                .args(&args)
                .current_dir(&proj)
                .env("VIBE_ANCHOR_STATE_DIR", &st_dir)
                .env("VIBE_GOAL_STATE_DIR", &gstate)
                .env("VIBE_ANCHOR_CONFIG", &cfg)
                .env(
                    "PATH",
                    format!("{bin_s}:{}", std::env::var("PATH").unwrap_or_default()),
                )
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .env_remove("VIBE_ANCHOR_SESSION")
                .env_remove("VIBE_ANCHOR_DIR")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "watchdog 子进程失败：\nstdout={}\nstderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let js: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout))
                .unwrap_or_else(|e| {
                    panic!(
                        "watchdog 输出不是 JSON：{e}\nstdout={}\nstderr={}",
                        String::from_utf8_lossy(&out.stdout),
                        String::from_utf8_lossy(&out.stderr)
                    )
                });
            js.as_array()
                .cloned()
                .unwrap_or_else(|| panic!("watchdog 输出应为 JSON 数组：{js}"))
        };
        // 一个 pursuing 会话 + 一条 registry 记录 + 假 tmux pane（attached_count=0 → idle 可 nudge）
        let mut st = state_with(task_with_criteria(1, 1));
        st.goal_id = "g-a".into();
        st.lifecycle = L_PURSUING.into();
        st.stop_hook_driver = true;
        st.bound_tmux_session = "va-a-1".into();
        st.transcript_path = String::new();
        st.context_tokens = 0;
        save_state_for(&proj, "aaaa-1111", &st).unwrap();
        let reg = crate::store::Registry {
            sessions: vec![crate::store::SessionRec {
                session: "va-a-1".into(),
                dir: dstr.clone(),
                launcher: "cc".into(),
                command: "claude".into(),
                args: vec![],
                mode: "auto".into(),
                created_at: 100,
                last_activity: String::new(),
                last_attached_at: 0,
                active_secs: 0,
                last_sample_at: 0,
                last_state: String::new(),
            }],
        };
        std::fs::write(
            st_dir.join("sessions.json"),
            serde_json::to_string(&reg).unwrap(),
        )
        .unwrap();

        // A：attached=0、无 --verbose → nudge；默认 non-ok 动作写入 goal.log 与 watchdog 文本日志
        let arr_a = run_wd("a", "0", false);
        assert_eq!(arr_a.len(), 1, "{arr_a:?}");
        assert_eq!(arr_a[0]["action"], "nudged", "{arr_a:?}");
        assert!(
            arr_a[0]["note"]
                .as_str()
                .unwrap_or("")
                .contains("已投递续跑指令"),
            "{arr_a:?}"
        );
        assert_eq!(arr_a[0]["session_id"], "aaaa-1111");
        assert_eq!(arr_a[0]["session"], "va-a-1");
        assert_eq!(arr_a[0]["goal"], "g-a");
        assert_eq!(arr_a[0]["cursor"], "T1");
        assert_eq!(
            load_state_for(&proj, "aaaa-1111")
                .unwrap()
                .nudge_no_progress_count,
            1,
            "nudge 应记一次无进展计数"
        );
        let ga = root.join("gstate-a");
        let entries_a = goal_log_entries(&ga.join("goal.log"));
        assert!(
            entries_a.iter().any(|v| log_str(v, "event") == "cmd"
                && log_str(v, "cmd") == "watchdog"
                && log_str(v, "outcome") == "ok"),
            "应有 cmd=watchdog 事件：{entries_a:?}"
        );
        let wd_a: Vec<&serde_json::Value> = entries_a
            .iter()
            .filter(|v| log_str(v, "event") == "watchdog")
            .collect();
        assert_eq!(
            wd_a.len(),
            1,
            "默认应记录 non-ok 的 watchdog 动作：{wd_a:?}"
        );
        let v = wd_a[0];
        assert_eq!(log_str(v, "action"), "nudged", "{v}");
        assert_eq!(v.get("auto").and_then(|x| x.as_bool()), Some(true), "{v}");
        assert_eq!(log_str(v, "dir"), dstr, "{v}");
        assert_eq!(log_str(v, "goal_id"), "g-a", "{v}");
        assert_eq!(log_str(v, "session_id"), "aaaa-1111", "{v}");
        assert_eq!(log_str(v, "session"), "va-a-1", "{v}");
        assert_eq!(log_str(v, "cursor"), "T1", "{v}");
        assert!(log_str(v, "note").contains("已投递续跑指令"), "{v}");
        let text_a = std::fs::read_to_string(ga.join("goal-watchdog.log"))
            .expect("应写入 goal-watchdog.log");
        assert!(
            text_a.contains("va-a-1 nudged") && text_a.contains(&dstr),
            "看门狗文本行：{text_a}"
        );
        assert!(!ga.join("goal-watchdog.log.1").exists(), "小量日志不应轮转");

        // B：attached=1（人工接管）+ --verbose → ok 动作也记录（goal.log 与 watchdog 文本日志）
        let arr_b = run_wd("b", "1", true);
        assert_eq!(arr_b.len(), 1, "{arr_b:?}");
        assert_eq!(arr_b[0]["action"], "ok", "{arr_b:?}");
        assert!(
            arr_b[0]["note"].as_str().unwrap_or("").contains("人工接管"),
            "{arr_b:?}"
        );
        let gb = root.join("gstate-b");
        let entries_b = goal_log_entries(&gb.join("goal.log"));
        let wd_b: Vec<&serde_json::Value> = entries_b
            .iter()
            .filter(|v| log_str(v, "event") == "watchdog")
            .collect();
        assert_eq!(wd_b.len(), 1, "--verbose 应记录 ok 动作：{wd_b:?}");
        let v = wd_b[0];
        assert_eq!(log_str(v, "action"), "ok", "{v}");
        assert_eq!(log_str(v, "dir"), dstr, "{v}");
        assert_eq!(log_str(v, "goal_id"), "g-a", "{v}");
        assert_eq!(log_str(v, "session_id"), "aaaa-1111", "{v}");
        let text_b = std::fs::read_to_string(gb.join("goal-watchdog.log"))
            .expect("--verbose 应写 goal-watchdog.log");
        assert!(
            text_b.contains("va-a-1 ok") && text_b.contains(&dstr),
            "看门狗文本行：{text_b}"
        );

        // C：attached=1、无 --verbose → ok 动作默认不写 watchdog 事件，也不建 watchdog 文本日志
        let arr_c = run_wd("c", "1", false);
        assert_eq!(arr_c.len(), 1, "{arr_c:?}");
        assert_eq!(arr_c[0]["action"], "ok", "{arr_c:?}");
        let gc = root.join("gstate-c");
        let entries_c = goal_log_entries(&gc.join("goal.log"));
        assert!(
            entries_c
                .iter()
                .any(|v| log_str(v, "event") == "cmd" && log_str(v, "cmd") == "watchdog"),
            "cmd 事件应有：{entries_c:?}"
        );
        assert!(
            !entries_c.iter().any(|v| log_str(v, "event") == "watchdog"),
            "默认不应记录 ok 动作：{entries_c:?}"
        );
        assert!(
            !gc.join("goal-watchdog.log").exists(),
            "只有 ok 动作时不应创建 goal-watchdog.log"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 跑一次 `tb logs ...`（隔离的 state/config 环境），返回 (stdout, stderr, 是否成功)。
    fn run_logs_cli(
        tb: &std::path::Path,
        cwd: &std::path::Path,
        gstate: &std::path::Path,
        st_dir: &std::path::Path,
        cfg: &std::path::Path,
        args: &[&str],
    ) -> (String, String, bool) {
        let out = std::process::Command::new(tb)
            .arg("logs")
            .args(args)
            .current_dir(cwd)
            .env("VIBE_GOAL_STATE_DIR", gstate)
            .env("VIBE_ANCHOR_STATE_DIR", st_dir)
            .env("VIBE_ANCHOR_CONFIG", cfg)
            .env("CLAUDE_CODE_SESSION_ID", "logs-e2e")
            .env_remove("VIBE_ANCHOR_SESSION")
            .env_remove("VIBE_ANCHOR_DIR")
            .output()
            .unwrap();
        (
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
            out.status.success(),
        )
    }

    /// 写一份 `goal.log`（分片 `.1` + 主文件）：覆盖 6 种事件类型与另一个项目的干扰行，外加坏行。
    fn write_logs_fixture(gstate: &std::path::Path, pa: &str, pb: &str) {
        std::fs::create_dir_all(gstate).unwrap();
        let line = |v: serde_json::Value| serde_json::to_string(&v).unwrap();
        let l1 = line(serde_json::json!({
            "ts": 1700000001, "time": "2023-11-14 22:13:21", "role": "claude",
            "event": "cmd", "cmd": "plan", "sub": "plan", "outcome": "ok", "duration_ms": 12,
            "dir": pa, "goal_id": "g-1", "session_id": "s1",
            "argv_sanitized": "plan mission", "exit_code": 0
        }));
        let l2 = line(serde_json::json!({
            "ts": 1700000002, "time": "2023-11-14 22:13:22", "role": "claude",
            "event": "history", "history_event": "plan-created", "detail": "m",
            "dir": pa, "goal_id": "g-1", "session_id": "s1", "cursor": "T1"
        }));
        let l3 = line(serde_json::json!({
            "ts": 1700000003, "time": "2023-11-14 22:13:23", "role": "claude",
            "event": "validate", "outcome": "passed", "duration_ms": 42,
            "cmd": "cargo test", "detail": "42 passed", "dir": pa, "goal_id": "g-1"
        }));
        let l4 = line(serde_json::json!({
            "ts": 1700000004, "time": "2023-11-14 22:13:24", "role": "claude",
            "event": "hook", "decision": "turn", "detail": "turn 1/3",
            "dir": pa, "goal_id": "g-1", "cursor": "T1",
            "turns_used": 1, "turns_max": 3
        }));
        let l5 = line(serde_json::json!({
            "ts": 1700000005, "time": "2023-11-14 22:13:25", "role": "claude",
            "event": "watchdog", "action": "nudged", "session": "va-a-1",
            "detail": "已投递续跑指令", "dir": pa, "goal_id": "g-1", "cursor": "T1"
        }));
        let l6 = line(serde_json::json!({
            "ts": 1700000006, "time": "2023-11-14 22:13:26", "role": "claude",
            "event": "archive", "detail": "归档 transcript",
            "dir": pa, "goal_id": "g-1", "session_id": "s2"
        }));
        // 项目 B 的干扰行（session s9、cmd rotate）
        let lb1 = line(serde_json::json!({
            "ts": 1700000007, "time": "2023-11-14 22:13:27", "role": "claude",
            "event": "cmd", "cmd": "rotate", "outcome": "ok", "duration_ms": 5,
            "dir": pb, "goal_id": "g-2", "session_id": "s9", "argv_sanitized": "rotate"
        }));
        let lb2 = line(serde_json::json!({
            "ts": 1700000008, "time": "2023-11-14 22:13:28", "role": "claude",
            "event": "cmd", "cmd": "rotate", "outcome": "err", "duration_ms": 7,
            "dir": pb, "goal_id": "g-2", "session_id": "s9",
            "error": "pane 未找到", "argv_sanitized": "rotate"
        }));
        let lb3 = line(serde_json::json!({
            "ts": 1700000009, "time": "2023-11-14 22:13:29", "role": "claude",
            "event": "archive", "op": "prune", "detail": "prune 清理旧归档 2 份",
            "dir": pa, "goal_id": "g-1"
        }));
        std::fs::write(
            gstate.join("goal.log.1"),
            format!("{l1}\n{l2}\n{lb1}\n不是 JSON 的坏行\n"),
        )
        .unwrap();
        std::fs::write(
            gstate.join("goal.log"),
            format!("{l3}\n{l4}\n{l5}\n{l6}\n{lb2}\n{lb3}\n"),
        )
        .unwrap();
    }

    #[test]
    fn logs_e2e_default_merges_shards_formats_events_and_tail() {
        let root = std::env::temp_dir().join(format!("vg-logs-e2e-def-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj_a = root.join("proj-a");
        let proj_b = root.join("proj-b");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        for d in [&proj_a, &proj_b, &st_dir, &cfgdir] {
            std::fs::create_dir_all(d).unwrap();
        }
        // 给项目 A 放一份 goal state，让 resolve_project_dir 把它当作当前项目
        std::fs::create_dir_all(proj_a.join(".vibe-anchor/goal/sessions/s1")).unwrap();
        std::fs::write(
            proj_a.join(".vibe-anchor/goal/sessions/s1/state.json"),
            "{}",
        )
        .unwrap();
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let pa = proj_a.to_string_lossy().to_string();
        let pb = proj_b.to_string_lossy().to_string();

        // 1) 默认：只按当前项目过滤，合并 `.1` 分片 + 主文件（旧→新），各类事件有可读格式
        let g1 = root.join("gs-def");
        write_logs_fixture(&g1, &pa, &pb);
        let (out, err, ok) = run_logs_cli(&tb, &proj_a, &g1, &st_dir, &cfg, &["--tail", "0"]);
        assert!(ok, "logs 失败：{err}");
        let lines: Vec<&str> = out.lines().collect();
        assert!(
            lines[0].starts_with(&format!(
                "vibe-goal 日志（项目 {}；显示最近 7 条，共匹配 7 条；源：{}）",
                proj_a.display(),
                g1.join("goal.log").display()
            )),
            "表头：{out}"
        );
        assert_eq!(lines.len(), 8, "表头 + 7 条本项目记录：{out}");
        assert_eq!(
            lines[1],
            "2023-11-14 22:13:21 [cmd claude] plan ok 12ms exit=0 goal=g-1 session=s1 argv=[plan mission]",
            "{out}"
        );
        assert_eq!(
            lines[2], "2023-11-14 22:13:22 [history claude] plan-created — m goal=g-1 cursor=T1",
            "{out}"
        );
        assert_eq!(
            lines[3],
            "2023-11-14 22:13:23 [validate claude] passed 42ms cmd=[cargo test] — 42 passed goal=g-1",
            "{out}"
        );
        assert_eq!(
            lines[4],
            "2023-11-14 22:13:24 [hook claude] decision=turn — turn 1/3 goal=g-1 cursor=T1 turns=1/3",
            "{out}"
        );
        assert_eq!(
            lines[5],
            "2023-11-14 22:13:25 [watchdog claude] nudged session=va-a-1 goal=g-1 cursor=T1 — 已投递续跑指令",
            "{out}"
        );
        assert_eq!(
            lines[6], "2023-11-14 22:13:26 [archive claude] 归档 transcript",
            "{out}"
        );
        assert_eq!(
            lines[7], "2023-11-14 22:13:29 [archive claude] prune — prune 清理旧归档 2 份",
            "{out}"
        );
        assert!(
            !out.contains("g-2") && !out.contains("rotate"),
            "默认不应出现项目 B 的记录：{out}"
        );

        // 2) `--tail N` 只保留最近 N 条（默认 50 也不截断 7 条）
        let g2 = root.join("gs-tail");
        write_logs_fixture(&g2, &pa, &pb);
        let (out2, _, ok2) = run_logs_cli(&tb, &proj_a, &g2, &st_dir, &cfg, &["--tail", "2"]);
        assert!(ok2);
        let l2: Vec<&str> = out2.lines().collect();
        assert!(
            l2[0].contains("显示最近 2 条，共匹配 7 条"),
            "tail 表头：{out2}"
        );
        assert_eq!(l2.len(), 3, "{out2}");
        assert!(l2[1].contains("[archive claude] 归档 transcript"), "{out2}");
        assert!(l2[2].contains("[archive claude] prune"), "{out2}");
        let g3 = root.join("gs-def50");
        write_logs_fixture(&g3, &pa, &pb);
        let (out3, _, ok3) = run_logs_cli(&tb, &proj_a, &g3, &st_dir, &cfg, &[]);
        assert!(ok3);
        assert!(
            out3.contains("显示最近 7 条，共匹配 7 条"),
            "默认 tail=50 不截断：{out3}"
        );

        // 3) 空结果时给出清晰提示
        let empty_state = root.join("gs-empty");
        std::fs::create_dir_all(&empty_state).unwrap();
        let (out_e, _, ok_e) = run_logs_cli(&tb, &proj_a, &empty_state, &st_dir, &cfg, &[]);
        assert!(ok_e);
        assert!(
            out_e.starts_with("（没有匹配的日志："),
            "空结果提示：{out_e}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn logs_e2e_filters_json_all_and_watchdog() {
        let root = std::env::temp_dir().join(format!("vg-logs-e2e-flt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj_a = root.join("proj-a");
        let proj_b = root.join("proj-b");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        for d in [&proj_a, &proj_b, &st_dir, &cfgdir] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::create_dir_all(proj_a.join(".vibe-anchor/goal/sessions/s1")).unwrap();
        std::fs::write(
            proj_a.join(".vibe-anchor/goal/sessions/s1/state.json"),
            "{}",
        )
        .unwrap();
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let pa = proj_a.to_string_lossy().to_string();
        let pb = proj_b.to_string_lossy().to_string();

        // `--json`：原始 JSON 行（坏行跳过），可与预写行逐行解析比对
        let g1 = root.join("gs-json");
        write_logs_fixture(&g1, &pa, &pb);
        let (out, err, ok) = run_logs_cli(
            &tb,
            &proj_a,
            &g1,
            &st_dir,
            &cfg,
            &["--json", "--tail", "0", "--event", "history,archive"],
        );
        assert!(ok, "{err}");
        let jl: Vec<&str> = out.lines().collect();
        assert_eq!(jl.len(), 3, "history + 2 archive：{out}");
        let parsed: Vec<serde_json::Value> = jl
            .iter()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(parsed[0]["history_event"], "plan-created");
        assert_eq!(parsed[1]["event"], "archive");
        assert_eq!(parsed[2]["op"], "prune");
        assert!(jl.iter().all(|l| l.starts_with('{')), "原始 JSON 行：{out}");

        // `--all`：不按项目过滤 → 含项目 B 的 2 条，共 9 条（坏行跳过）
        let g2 = root.join("gs-all");
        write_logs_fixture(&g2, &pa, &pb);
        let (out2, _, ok2) =
            run_logs_cli(&tb, &proj_a, &g2, &st_dir, &cfg, &["--all", "--tail", "0"]);
        assert!(ok2);
        assert!(
            out2.starts_with("vibe-goal 日志（全部项目；显示最近 9 条，共匹配 9 条；"),
            "--all 表头：{out2}"
        );
        assert!(out2.contains("rotate ok 5ms goal=g-2 session=s9"), "{out2}");
        assert!(
            out2.contains("rotate err 7ms goal=g-2 session=s9 错误：pane 未找到"),
            "err 事件格式：{out2}"
        );

        // `--event` 逗号多选
        let g3 = root.join("gs-ev");
        write_logs_fixture(&g3, &pa, &pb);
        let (out3, _, ok3) = run_logs_cli(
            &tb,
            &proj_a,
            &g3,
            &st_dir,
            &cfg,
            &["--tail", "0", "--event", "cmd,validate"],
        );
        assert!(ok3);
        let l3: Vec<&str> = out3.lines().collect();
        assert_eq!(l3.len(), 3, "cmd(plan)+validate：{out3}");
        assert!(l3[1].contains("[cmd claude] plan ok"), "{out3}");
        assert!(l3[2].contains("[validate claude] passed"), "{out3}");

        // `--goal`：默认仍按项目过滤；加 `--all` 才跨项目
        let g4 = root.join("gs-goal");
        write_logs_fixture(&g4, &pa, &pb);
        let (out4, _, ok4) = run_logs_cli(
            &tb,
            &proj_a,
            &g4,
            &st_dir,
            &cfg,
            &["--tail", "0", "--goal", "g-2"],
        );
        assert!(ok4);
        assert!(
            out4.starts_with("（没有匹配的日志："),
            "默认按项目过滤时 g-2 不应命中：{out4}"
        );
        let g4a = root.join("gs-goal-all");
        write_logs_fixture(&g4a, &pa, &pb);
        let (out4a, _, ok4a) = run_logs_cli(
            &tb,
            &proj_a,
            &g4a,
            &st_dir,
            &cfg,
            &["--tail", "0", "--all", "--goal", "g-2"],
        );
        assert!(ok4a);
        let l4a: Vec<&str> = out4a.lines().collect();
        assert_eq!(l4a.len(), 3, "--all --goal g-2 应命中项目 B 2 条：{out4a}");
        assert!(l4a[1].contains("rotate ok 5ms goal=g-2"), "{out4a}");
        assert!(l4a[2].contains("rotate err 7ms goal=g-2"), "{out4a}");
        let g4b = root.join("gs-goal-g1");
        write_logs_fixture(&g4b, &pa, &pb);
        let (out4b, _, ok4b) = run_logs_cli(
            &tb,
            &proj_a,
            &g4b,
            &st_dir,
            &cfg,
            &["--tail", "0", "--goal", "g-1"],
        );
        assert!(ok4b);
        assert!(
            out4b.contains("显示最近 7 条，共匹配 7 条"),
            "g-1 本项目 7 条：{out4b}"
        );

        // `--session`：匹配 session_id 或 tmux 会话名（watchdog 行的 session=va-a-1）
        let g5 = root.join("gs-sess");
        write_logs_fixture(&g5, &pa, &pb);
        let (out5, _, ok5) = run_logs_cli(
            &tb,
            &proj_a,
            &g5,
            &st_dir,
            &cfg,
            &["--tail", "0", "--session", "s2"],
        );
        assert!(ok5);
        assert!(out5.contains("[archive claude] 归档 transcript"), "{out5}");
        assert_eq!(out5.lines().count(), 2, "仅 s2 的 archive：{out5}");
        let g6 = root.join("gs-sess-tmux");
        write_logs_fixture(&g6, &pa, &pb);
        let (out6, _, ok6) = run_logs_cli(
            &tb,
            &proj_a,
            &g6,
            &st_dir,
            &cfg,
            &["--tail", "0", "--session", "va-a-1"],
        );
        assert!(ok6);
        assert!(
            out6.contains("[watchdog claude] nudged session=va-a-1"),
            "{out6}"
        );
        assert_eq!(out6.lines().count(), 2, "仅 watchdog 行：{out6}");
        let g7 = root.join("gs-sess-b");
        write_logs_fixture(&g7, &pa, &pb);
        let (out7, _, ok7) = run_logs_cli(
            &tb,
            &proj_a,
            &g7,
            &st_dir,
            &cfg,
            &["--tail", "0", "--all", "--session", "s9"],
        );
        assert!(ok7);
        assert_eq!(
            out7.lines().count(),
            3,
            "--all --session s9 应命中项目 B 2 条：{out7}"
        );
        assert!(!out7.contains("plan-created"), "{out7}");

        // `--cmd`：只看 cmd 事件里的指定子命令（不匹配非 cmd 事件里的 cmd 字段）
        let g8 = root.join("gs-cmd");
        write_logs_fixture(&g8, &pa, &pb);
        let (out8, _, ok8) = run_logs_cli(
            &tb,
            &proj_a,
            &g8,
            &st_dir,
            &cfg,
            &["--tail", "0", "--all", "--cmd", "rotate"],
        );
        assert!(ok8);
        let l8: Vec<&str> = out8.lines().collect();
        assert_eq!(
            l8.len(),
            3,
            "--all --cmd rotate 应命中项目 B 的 2 条：{out8}"
        );
        assert!(!out8.contains("validate"), "非 cmd 事件不应命中：{out8}");
        let g9 = root.join("gs-cmd-plan");
        write_logs_fixture(&g9, &pa, &pb);
        let (out9, _, ok9) = run_logs_cli(
            &tb,
            &proj_a,
            &g9,
            &st_dir,
            &cfg,
            &["--tail", "0", "--cmd", "plan"],
        );
        assert!(ok9);
        assert_eq!(out9.lines().count(), 2, "只有 plan cmd：{out9}");
        assert!(out9.contains("[cmd claude] plan ok 12ms"), "{out9}");

        // `--json` + `--all` + `--tail 1`：只输出最后一条原始 JSON 行
        let g10 = root.join("gs-json1");
        write_logs_fixture(&g10, &pa, &pb);
        let (out10, _, ok10) = run_logs_cli(
            &tb,
            &proj_a,
            &g10,
            &st_dir,
            &cfg,
            &["--all", "--json", "--tail", "1"],
        );
        assert!(ok10);
        let l10: Vec<&str> = out10.lines().collect();
        assert_eq!(l10.len(), 1, "{out10}");
        let v10: serde_json::Value = serde_json::from_str(l10[0]).unwrap();
        assert_eq!(v10["op"], "prune", "{v10}");

        // `--watchdog`：文本日志（含轮转分片），默认按 dir 过滤，`--all` 全量，`--session` 过滤
        let g11 = root.join("gs-wd");
        std::fs::create_dir_all(&g11).unwrap();
        std::fs::write(
            g11.join("goal-watchdog.log.1"),
            format!("[2023-11-14 22:13:30] {pa} va-a-1 nudged T1 — 旧分片旧指令\n[2023-11-14 22:13:31] {pb} va-b-1 nudged T2 — 别的项目\n"),
        )
        .unwrap();
        std::fs::write(
            g11.join("goal-watchdog.log"),
            format!("[2023-11-14 22:13:32] {pa} va-a-1 ok T1 — 人工接管\n[2023-11-14 22:13:33] {pa} va-a-2 rotated T1 — 已轮转\n"),
        )
        .unwrap();
        let (out11, err11, ok11) = run_logs_cli(
            &tb,
            &proj_a,
            &g11,
            &st_dir,
            &cfg,
            &["--watchdog", "--tail", "0"],
        );
        assert!(ok11, "{err11}");
        let l11: Vec<&str> = out11.lines().collect();
        assert_eq!(l11.len(), 3, "应含分片与主文件里本项目 3 行：{out11}");
        assert_eq!(
            l11[0],
            format!("[2023-11-14 22:13:30] {pa} va-a-1 nudged T1 — 旧分片旧指令")
        );
        assert!(l11[1].contains("va-a-1 ok"), "{out11}");
        assert!(!out11.contains("别的项目"), "默认按 dir 过滤：{out11}");

        let (out12, _, ok12) = run_logs_cli(
            &tb,
            &proj_a,
            &g11,
            &st_dir,
            &cfg,
            &["--watchdog", "--all", "--tail", "0"],
        );
        assert!(ok12);
        let l12: Vec<&str> = out12.lines().collect();
        assert_eq!(l12.len(), 4, "--all 含项目 B：{out12}");
        assert!(out12.contains("别的项目"), "{out12}");

        let (out13, _, ok13) = run_logs_cli(
            &tb,
            &proj_a,
            &g11,
            &st_dir,
            &cfg,
            &["--watchdog", "--session", "va-a-2"],
        );
        assert!(ok13);
        let l13: Vec<&str> = out13.lines().collect();
        assert_eq!(l13.len(), 1, "--session 过滤：{out13}");
        assert!(l13[0].contains("rotated"), "{out13}");

        let (out14, _, ok14) = run_logs_cli(
            &tb,
            &proj_a,
            &g11,
            &st_dir,
            &cfg,
            &["--watchdog", "--json", "--tail", "1"],
        );
        assert!(ok14);
        let v14: serde_json::Value = serde_json::from_str(&out14).unwrap();
        assert_eq!(
            v14["path"],
            g11.join("goal-watchdog.log").to_string_lossy().as_ref(),
            "{v14}"
        );
        let files14 = v14["files"].as_array().unwrap();
        assert_eq!(files14.len(), 2, "应列出分片与主文件：{v14}");
        assert!(
            files14[0]["path"]
                .as_str()
                .unwrap()
                .ends_with("goal-watchdog.log.1")
        );
        assert_eq!(v14["lines"].as_array().unwrap().len(), 1, "{v14}");
        assert!(v14["lines"][0].as_str().unwrap().contains("va-a-2 rotated"));

        // 无看门狗日志时的空提示
        let g12 = root.join("gs-wd-empty");
        std::fs::create_dir_all(&g12).unwrap();
        let (out15, _, ok15) = run_logs_cli(&tb, &proj_a, &g12, &st_dir, &cfg, &["--watchdog"]);
        assert!(ok15);
        assert!(out15.starts_with("（没有匹配的看门狗日志："), "{out15}");

        // 非法参数/缺值给出明确报错且退出码非 0
        let (_, err_bad, ok_bad) = run_logs_cli(&tb, &proj_a, &g11, &st_dir, &cfg, &["--bogus"]);
        assert!(!ok_bad, "未知参数应失败");
        assert!(err_bad.contains("logs 未知参数：--bogus"), "{err_bad}");
        let (_, err_miss, ok_miss) =
            run_logs_cli(&tb, &proj_a, &g11, &st_dir, &cfg, &["--tail", "abc"]);
        assert!(!ok_miss, "--tail 非法值应失败");
        assert!(err_miss.contains("--tail 需要非负整数：abc"), "{err_miss}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// logs 时间/时长参数解析单测：epoch、相对时长、日期与带时间，以及非法值报错。
    #[test]
    fn logs_time_arg_parsing_unit() {
        assert_eq!(parse_relative_duration("10m"), Some(600));
        assert_eq!(parse_relative_duration("2h"), Some(7200));
        assert_eq!(parse_relative_duration("1d"), Some(86400));
        assert_eq!(parse_relative_duration("30s"), Some(30));
        assert_eq!(parse_relative_duration("abc"), None);
        assert_eq!(parse_relative_duration("10x"), None);
        assert_eq!(parse_relative_duration("m"), None);
        assert_eq!(parse_relative_duration(""), None);

        let now = 1_700_000_500i64;
        assert_eq!(
            parse_time_arg("1700000003", now, false).unwrap(),
            1700000003
        );
        assert_eq!(parse_time_arg("10m", now, false).unwrap(), now - 600);
        assert_eq!(parse_time_arg("2h", now, true).unwrap(), now - 7200);
        let d0 = parse_time_arg("2023-11-14", 0, false).unwrap();
        let d1 = parse_time_arg("2023-11-14", 0, true).unwrap();
        assert_eq!(
            d1 - d0,
            86399,
            "--until 当天 23:59:59 与 00:00:00 差 86399 秒"
        );
        let t1 = parse_time_arg("2023-11-14 22:13:21", 0, false).unwrap();
        assert_eq!(
            parse_time_arg("2023-11-14T22:13:21", 0, false).unwrap(),
            t1,
            "T 分隔与空格分隔等价"
        );
        assert_eq!(
            parse_time_arg("2023-11-14 22:13:21", 0, true).unwrap(),
            t1,
            "带具体时间时 end_of_day 不再补 23:59:59"
        );
        // 与 util::fmt_time（localtime_r）往返一致，不依赖运行机时区
        let local = crate::util::fmt_time(1700000001);
        assert_eq!(
            parse_time_arg(&local, 0, false).unwrap(),
            1700000001,
            "本地时区按 mktime 换算应与 fmt_time 往返对齐：{local}"
        );
        let local_t = local.replace(' ', "T");
        assert_eq!(
            parse_time_arg(&local_t, 0, false).unwrap(),
            1700000001,
            "{local_t}"
        );
        for bad in [
            "",
            "abc",
            "2023-13-01",
            "2023-00-01",
            "2023-11-32",
            "2023-11-14 25:00",
            "2023-1-1",
            "2023-11-14 22:1",
        ] {
            assert!(
                parse_time_arg(bad, now, false).is_err(),
                "非法时间应报错：{bad}"
            );
        }
    }

    /// `event_log_entry_line` 单测：时间/事件/角色/会话/detail/额外字段可读拼接。
    #[test]
    fn event_log_entry_line_unit() {
        let v = serde_json::json!({
            "ts": 1700000001, "time": "2023-11-14 22:13:21", "role": "claude",
            "event": "goal.human-detach", "session": "s1", "detail": "detach hook",
            "extra_n": 3, "dir": "/tmp/x"
        });
        let s = event_log_entry_line(&v);
        assert!(
            s.starts_with("2023-11-14 22:13:21 [goal.human-detach claude] session=s1 detach hook"),
            "{s}"
        );
        assert!(s.contains("dir=/tmp/x") && s.contains("extra_n=3"), "{s}");
        let v2 = serde_json::json!({"ts": 0, "event": "e", "role": "human"});
        let s2 = event_log_entry_line(&v2);
        assert_eq!(s2, "- [e human] ", "{s2}");
    }

    /// `log_entry_line` 的 cmd / validate 展示闭环：
    /// cmd 优先 sub（旧记录回退 cmd）、exit_code（数字或数字字符串）显示 `exit=N`；
    /// validate 的 timeout 展示为 `timeout（超时）`，并追加 goal/session/cursor。
    #[test]
    fn log_entry_line_cmd_sub_exit_and_validate_timeout_unit() {
        // 1) cmd：有 sub 且 exit_code=0
        let v = serde_json::json!({
            "ts": 1700000001, "time": "2023-11-14 22:13:21", "role": "claude",
            "event": "cmd", "cmd": "plan", "sub": "plan", "outcome": "ok",
            "duration_ms": 12, "exit_code": 0,
            "dir": "/p", "goal_id": "g-1", "session_id": "s1",
            "argv_sanitized": "plan mission"
        });
        let s = log_entry_line(&v);
        assert_eq!(
            s,
            "2023-11-14 22:13:21 [cmd claude] plan ok 12ms exit=0 goal=g-1 session=s1 argv=[plan mission]",
            "{s}"
        );
        // 2) sub 与 cmd 不同值时以 sub 为准
        let v_sub = serde_json::json!({
            "ts": 1, "time": "t", "role": "claude", "event": "cmd",
            "cmd": "evidence", "sub": "evidence", "outcome": "ok", "duration_ms": 3
        });
        assert!(log_entry_line(&v_sub).contains("[cmd claude] evidence ok 3ms"));
        // 3) 旧记录没有 sub：回退到 cmd
        let v_old = serde_json::json!({
            "ts": 1, "time": "t", "role": "claude", "event": "cmd",
            "cmd": "rotate", "outcome": "err", "duration_ms": 7,
            "error": "pane 未找到"
        });
        let s_old = log_entry_line(&v_old);
        assert_eq!(
            s_old, "t [cmd claude] rotate err 7ms 错误：pane 未找到",
            "{s_old}"
        );
        // 4) exit_code 为数字字符串也显示；非数字/缺失不显示
        let v_str = serde_json::json!({
            "ts": 1, "time": "t", "role": "claude", "event": "cmd",
            "cmd": "finish", "sub": "finish", "outcome": "err",
            "duration_ms": 9, "exit_code": "2", "error": "failed"
        });
        assert!(log_entry_line(&v_str).contains("finish err 9ms exit=2"));
        let v_bad = serde_json::json!({
            "ts": 1, "time": "t", "role": "claude", "event": "cmd",
            "cmd": "finish", "outcome": "ok", "duration_ms": 9, "exit_code": "n/a"
        });
        let s_bad = log_entry_line(&v_bad);
        assert!(!s_bad.contains("exit="), "非数字 exit_code 不显示：{s_bad}");
        // 5) validate：timeout 可读展示 + goal/session/cursor（有就追加，没有不追加）
        let v_to = serde_json::json!({
            "ts": 1700000010, "time": "2023-11-14 22:13:30", "role": "claude",
            "event": "validate", "outcome": "timeout", "duration_ms": 60000,
            "cmd": "cargo test", "detail": "超时被杀", "dir": "/p",
            "goal_id": "g-1", "session_id": "s1", "cursor": "T2"
        });
        let s_to = log_entry_line(&v_to);
        assert_eq!(
            s_to,
            "2023-11-14 22:13:30 [validate claude] timeout（超时） 60000ms cmd=[cargo test] — 超时被杀 goal=g-1 session=s1 cursor=T2",
            "{s_to}"
        );
        // 旧 validate 记录（无 goal/session/cursor）：与旧格式完全一致
        let v_vp = serde_json::json!({
            "ts": 1700000003, "time": "2023-11-14 22:13:23", "role": "claude",
            "event": "validate", "outcome": "passed", "duration_ms": 42,
            "cmd": "cargo test", "detail": "42 passed", "dir": "/p", "goal_id": "g-1"
        });
        assert_eq!(
            log_entry_line(&v_vp),
            "2023-11-14 22:13:23 [validate claude] passed 42ms cmd=[cargo test] — 42 passed goal=g-1",
            "{}",
            log_entry_line(&v_vp)
        );
    }

    /// `logs --event validate --json`（子进程端到端）能验证 validate 事件带 goal_id /
    /// session_id / cursor；同时验证 `logs --json` 的 cmd 事件带 `sub`（与 `cmd` 同值）。
    #[test]
    fn logs_e2e_validate_ctx_and_cmd_sub_fields() {
        let root = std::env::temp_dir().join(format!("vg-logs-e2e-t4-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        for d in [&proj, &st_dir, &cfgdir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        // 当前会话（run_logs_cli 设 CLAUDE_CODE_SESSION_ID=logs-e2e）预置 goal state
        let gdir = proj.join(".vibe-anchor/goal/sessions/logs-e2e");
        std::fs::create_dir_all(&gdir).unwrap();
        let st = serde_json::json!({
            "version": 1, "goal_id": "g-t4", "mission": "m", "lifecycle": "pursuing",
            "cursor": "T2", "session_id": "logs-e2e"
        });
        std::fs::write(gdir.join("state.json"), serde_json::to_string(&st).unwrap()).unwrap();
        let gstate = root.join("gs-t4");
        std::fs::create_dir_all(&gstate).unwrap();
        let pa = proj.to_string_lossy().to_string();
        let line = |v: serde_json::Value| serde_json::to_string(&v).unwrap();
        let lv = line(serde_json::json!({
            "ts": 1700000010, "time": "2023-11-14 22:13:30", "role": "claude",
            "event": "validate", "outcome": "timeout", "duration_ms": 60000,
            "cmd": "cargo test", "detail": "超时被杀", "dir": pa,
            "goal_id": "g-t4", "session_id": "logs-e2e", "cursor": "T2"
        }));
        let lc = line(serde_json::json!({
            "ts": 1700000011, "time": "2023-11-14 22:13:31", "role": "claude",
            "event": "cmd", "cmd": "finish", "sub": "finish", "outcome": "ok",
            "duration_ms": 9, "exit_code": 0, "dir": pa,
            "goal_id": "g-t4", "session_id": "logs-e2e", "argv_sanitized": "finish"
        }));
        // 每次调用前重置 goal.log（logs 自身会往 goal.log 追加 cmd 记录）
        let reset = || std::fs::write(gstate.join("goal.log"), format!("{lv}\n{lc}\n")).unwrap();
        // 1) --event validate --json：JSON 里有 goal_id/session_id/cursor
        reset();
        let (out, err, ok) = run_logs_cli(
            &tb,
            &proj,
            &gstate,
            &st_dir,
            &cfg,
            &["--tail", "0", "--event", "validate", "--json"],
        );
        assert!(ok, "logs 失败：{err}");
        let rows: Vec<serde_json::Value> = out
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
            .collect();
        assert_eq!(rows.len(), 1, "只应命中 validate 一条：{out}");
        assert_eq!(rows[0]["event"], "validate", "{out}");
        assert_eq!(rows[0]["goal_id"], "g-t4", "{out}");
        assert_eq!(rows[0]["session_id"], "logs-e2e", "{out}");
        assert_eq!(rows[0]["cursor"], "T2", "{out}");
        assert_eq!(rows[0]["outcome"], "timeout", "{out}");
        // 文本模式：timeout 可读展示 + goal/session/cursor
        reset();
        let (out_t, err_t, ok_t) = run_logs_cli(
            &tb,
            &proj,
            &gstate,
            &st_dir,
            &cfg,
            &["--tail", "0", "--event", "validate"],
        );
        assert!(ok_t, "logs 失败：{err_t}");
        assert!(
            out_t.contains(
                "[validate claude] timeout（超时） 60000ms cmd=[cargo test] — 超时被杀 goal=g-t4 session=logs-e2e cursor=T2"
            ),
            "{out_t}"
        );
        // 2) --json：cmd 事件带 sub，且同时保留 cmd
        reset();
        let (out_c, err_c, ok_c) = run_logs_cli(
            &tb,
            &proj,
            &gstate,
            &st_dir,
            &cfg,
            &["--tail", "0", "--event", "cmd", "--json"],
        );
        assert!(ok_c, "logs 失败：{err_c}");
        let crows: Vec<serde_json::Value> = out_c
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(crows.len(), 1, "只应命中 cmd 一条：{out_c}");
        assert_eq!(crows[0]["cmd"], "finish", "{out_c}");
        assert_eq!(crows[0]["sub"], "finish", "{out_c}");
        // 文本模式：sub 行显示 exit=0
        reset();
        let (out_ct, _, _) = run_logs_cli(
            &tb,
            &proj,
            &gstate,
            &st_dir,
            &cfg,
            &["--tail", "0", "--event", "cmd"],
        );
        assert!(
            out_ct.contains(
                "2023-11-14 22:13:31 [cmd claude] finish ok 9ms exit=0 goal=g-t4 session=logs-e2e argv=[finish]"
            ),
            "{out_ct}"
        );
        // 3) 真实调用 `vibe-goal logs --help`（经 log_cmd_and_run 写 cmd 事件）→ JSON 里有 sub 且等于 cmd
        let _ = std::fs::remove_dir_all(&gstate);
        std::fs::create_dir_all(&gstate).unwrap();
        let (_, _, ok_h) = run_logs_cli(&tb, &proj, &gstate, &st_dir, &cfg, &["--help"]);
        assert!(ok_h);
        let entries = goal_log_entries(&gstate.join("goal.log"));
        let cmd_rows: Vec<&serde_json::Value> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "cmd")
            .collect();
        assert!(!cmd_rows.is_empty(), "logs --help 应写一条 cmd 事件");
        let row = cmd_rows.last().unwrap();
        assert_eq!(log_str(row, "cmd"), "logs", "{row}");
        assert_eq!(
            log_str(row, "sub"),
            "logs",
            "cmd 事件应带 sub 且与 cmd 同值：{row}"
        );
        assert_eq!(
            row.get("exit_code").and_then(|x| x.as_i64()),
            Some(0),
            "{row}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `run_validate_with_timeout` 写入的 validate 事件带 goal_id / session_id / cursor：
    /// 项目目录有当前会话 state 时取到值；没有 state 时留空且不报错。
    #[test]
    fn validate_event_carries_goal_session_cursor_unit() {
        let root = std::env::temp_dir().join(format!("vg-val-ctx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let bare = root.join("bare");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&bare).unwrap();
        let _lg = crate::goallog::with_log_path_for_tests(root.join("goal.log"));
        let _cfg = crate::goallog::with_log_config_for_tests(crate::config::Logging {
            goal_log_mb: 0,
            max_total_mb: 0,
            ..Default::default()
        });
        let _sid = apply_session_override(Some("sess-ctx-1".into()));
        let _tmx = apply_tmux_override(Some(String::new()));
        // 预置当前会话的 goal state（goal_id/cursor 有值；session_id 留空 → 回退当前会话）
        let mut st = state_with(task_with_criteria(1, 2));
        st.goal_id = "g-val-ctx".into();
        st.cursor = "T3".into();
        st.session_id = String::new();
        save_state_for(&proj, "sess-ctx-1", &st).unwrap();
        // 1) 有 state：三个字段都取到（通过 ctx_dir 指向有 state 的项目目录）
        {
            let _ctx = crate::goallog::set_ctx_dir(&proj);
            assert!(run_validate_with_timeout(&proj, "echo ok-ctx", 5).is_ok());
        }
        // 2) 无 state：不报错，goal_id/cursor 留空，session_id 仍是当前会话
        {
            let _ctx = crate::goallog::set_ctx_dir(&bare);
            assert!(run_validate_with_timeout(&bare, "echo ok-bare", 5).is_ok());
        }
        let entries = goal_log_entries(&root.join("goal.log"));
        let vals: Vec<&serde_json::Value> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "validate")
            .collect();
        assert_eq!(vals.len(), 2, "两次 validate 各一条：{vals:?}");
        let v_with = vals[0];
        assert_eq!(log_str(v_with, "outcome"), "passed", "{v_with}");
        assert_eq!(log_str(v_with, "goal_id"), "g-val-ctx", "{v_with}");
        assert_eq!(log_str(v_with, "session_id"), "sess-ctx-1", "{v_with}");
        assert_eq!(log_str(v_with, "cursor"), "T3", "{v_with}");
        // 文本展示能看到这三字段与 passed
        let line = log_entry_line(v_with);
        assert!(
            line.contains("goal=g-val-ctx session=sess-ctx-1 cursor=T3"),
            "{line}"
        );
        let v_bare = vals[1];
        assert_eq!(log_str(v_bare, "outcome"), "passed", "{v_bare}");
        assert_eq!(log_str(v_bare, "goal_id"), "", "{v_bare}");
        assert_eq!(log_str(v_bare, "session_id"), "sess-ctx-1", "{v_bare}");
        assert_eq!(log_str(v_bare, "cursor"), "", "{v_bare}");
        let line_bare = log_entry_line(v_bare);
        assert!(
            !line_bare.contains("goal=") && !line_bare.contains("cursor="),
            "空 goal/cursor 不显示：{line_bare}"
        );
        assert!(line_bare.contains("session=sess-ctx-1"), "{line_bare}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `logs --outcome / --since / --until / --grep / --events` 子进程端到端测试。
    #[test]
    fn logs_e2e_outcome_time_grep_and_events() {
        let root = std::env::temp_dir().join(format!("vg-logs-e2e-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj_a = root.join("proj-a");
        let proj_b = root.join("proj-b");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        for d in [&proj_a, &proj_b, &st_dir, &cfgdir] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::create_dir_all(proj_a.join(".vibe-anchor/goal/sessions/s1")).unwrap();
        std::fs::write(
            proj_a.join(".vibe-anchor/goal/sessions/s1/state.json"),
            "{}",
        )
        .unwrap();
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let pa = proj_a.to_string_lossy().to_string();
        let pb = proj_b.to_string_lossy().to_string();

        let g1 = root.join("gs-new");
        write_logs_fixture(&g1, &pa, &pb);
        // 追加一条 timeout 的 validate（ts=1700000010，本项目）用于多选过滤
        {
            use std::io::Write as _;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(g1.join("goal.log"))
                .unwrap();
            let l = serde_json::to_string(&serde_json::json!({
                "ts": 1700000010, "time": "2023-11-14 22:13:30", "role": "claude",
                "event": "validate", "outcome": "timeout", "duration_ms": 60000,
                "cmd": "cargo test", "detail": "超时被杀", "dir": pa, "goal_id": "g-1"
            }))
            .unwrap();
            writeln!(f, "{l}").unwrap();
        }
        // 每次调用前重置 fixture：logs 自身也会往 goal.log 追加一条 cmd 记录，
        // 不重置会污染后续查询的匹配结果。
        let reset_g1 = |g: &std::path::Path| {
            let _ = std::fs::remove_dir_all(g);
            write_logs_fixture(g, &pa, &pb);
            use std::io::Write as _;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(g.join("goal.log"))
                .unwrap();
            let l = serde_json::to_string(&serde_json::json!({
                "ts": 1700000010, "time": "2023-11-14 22:13:30", "role": "claude",
                "event": "validate", "outcome": "timeout", "duration_ms": 60000,
                "cmd": "cargo test", "detail": "超时被杀", "dir": pa, "goal_id": "g-1"
            }))
            .unwrap();
            writeln!(f, "{l}").unwrap();
        };
        let run_g1 = |args: &[&str]| {
            reset_g1(&g1);
            run_logs_cli(&tb, &proj_a, &g1, &st_dir, &cfg, args)
        };

        // 1) --outcome err：只保留 err 记录（本项目内的 lb2 属于项目 B，故默认应为空；用 --all 看）
        let (out1, err1, ok1) = run_g1(&["--all", "--tail", "0", "--outcome", "err"]);
        assert!(ok1, "{err1}");
        let l1: Vec<&str> = out1.lines().collect();
        assert_eq!(l1.len(), 2, "应只保留 err 一条：{out1}");
        assert!(
            l1[1].contains("rotate err 7ms goal=g-2 session=s9"),
            "{out1}"
        );
        assert!(!out1.contains("plan ok"), "ok 记录应被过滤：{out1}");

        // 逗号多选 err,timeout
        let (out2, err2, ok2) = run_g1(&["--all", "--tail", "0", "--outcome", "err,timeout"]);
        assert!(ok2, "{err2}");
        let l2: Vec<&str> = out2.lines().collect();
        assert_eq!(l2.len(), 3, "err + timeout 各一条：{out2}");
        assert!(out2.contains("rotate err"), "{out2}");
        assert!(out2.contains("timeout（超时） 60000ms"), "{out2}");
        assert!(!out2.contains("passed"), "passed 应被过滤：{out2}");
        let (out2b, _, _) = run_g1(&["--tail", "0", "--outcome", "timeout"]);
        assert_eq!(out2b.lines().count(), 2, "本项目 timeout 1 条：{out2b}");
        assert!(
            out2b.contains("[validate claude] timeout（超时） 60000ms cmd=[cargo test]"),
            "{out2b}"
        );

        // 2) --since / --until：闭区间 [1700000003, 1700000005] → validate(passed) + hook + watchdog
        let (out3, err3, ok3) = run_g1(&[
            "--tail",
            "0",
            "--since",
            "1700000003",
            "--until",
            "1700000005",
        ]);
        assert!(ok3, "{err3}");
        let l3: Vec<&str> = out3.lines().collect();
        assert_eq!(l3.len(), 4, "头 + 3 条：{out3}");
        assert!(out3.contains("共匹配 3 条"), "{out3}");
        assert!(out3.contains("[validate claude] passed 42ms"), "{out3}");
        assert!(out3.contains("[hook claude] decision=turn"), "{out3}");
        assert!(out3.contains("[watchdog claude] nudged"), "{out3}");
        assert!(
            !out3.contains("plan ok") && !out3.contains("归档 transcript"),
            "区间外应被过滤：{out3}"
        );
        // 边界：since=until=1700000004 只留 hook；until 早于 since 报错
        let (out3b, _, _) = run_g1(&[
            "--tail",
            "0",
            "--since",
            "1700000004",
            "--until",
            "1700000004",
        ]);
        assert_eq!(out3b.lines().count(), 2, "单点闭区间：{out3b}");
        assert!(out3b.contains("[hook claude] decision=turn"), "{out3b}");
        let (_, err3c, ok3c) = run_g1(&["--since", "1700000005", "--until", "1700000003"]);
        assert!(!ok3c, "since > until 应报错");
        assert!(err3c.contains("时间窗口无效"), "{err3c}");
        // 日期格式：取 ts=1700000004 的本地日期，--since/--until 同一天应包含该记录（按本地时区）
        let local_date = crate::util::fmt_time(1700000004)[..10].to_string();
        let (out3d, err3d, ok3d) = run_g1(&[
            "--tail",
            "0",
            "--since",
            &local_date,
            "--until",
            &local_date,
        ]);
        assert!(ok3d, "{err3d}");
        assert!(
            out3d.contains("[hook claude] decision=turn"),
            "日期窗口（{local_date}）应命中当日 hook 记录：{out3d}"
        );
        // 相对时长：--since 10m / --since 1d 相对 now 都在 fixture 的 170000000x 之后 → 0 条匹配
        let (out3e, _, _) = run_g1(&["--tail", "0", "--since", "1d"]);
        assert!(
            out3e.starts_with("（没有匹配的日志："),
            "相对时长应过滤掉旧记录：{out3e}"
        );
        // 非法时间报错
        let (_, err3f, ok3f) = run_g1(&["--since", "notatime"]);
        assert!(!ok3f, "非法 --since 应报错");
        assert!(err3f.contains("时间参数无法解析：notatime"), "{err3f}");

        // 3) --grep：对 detail/error/argv/note 等字符串字段不区分大小写子串匹配
        let (out4, err4, ok4) = run_g1(&["--tail", "0", "--grep", "PANE"]);
        assert!(ok4, "{err4}");
        assert!(
            out4.starts_with("（没有匹配的日志："),
            "项目 A 无 pane 记录，--grep 应过滤掉所有未命中行：{out4}"
        );
        let (out4b, _, _) = run_g1(&["--all", "--tail", "0", "--grep", "PANE"]);
        let lb: Vec<&str> = out4b.lines().collect();
        assert_eq!(
            lb.len(),
            2,
            "不分大小写命中 error 字段 pane 未找到：{out4b}"
        );
        assert!(
            out4b.contains("rotate err 7ms goal=g-2 session=s9"),
            "{out4b}"
        );
        let (out4c, _, _) = run_g1(&["--tail", "0", "--grep", "cargo"]);
        assert!(
            out4c.contains("[validate claude] passed 42ms cmd=[cargo test]")
                && out4c.contains("timeout"),
            "grep cmd 字段与 detail 多行命中：{out4c}"
        );
        assert!(
            !out4c.contains("[hook claude]"),
            "未命中行应被过滤：{out4c}"
        );
        // --grep 与 --outcome 组合
        let (out4d, _, _) = run_g1(&["--tail", "0", "--grep", "cargo", "--outcome", "timeout"]);
        let ld: Vec<&str> = out4d.lines().collect();
        assert_eq!(ld.len(), 2, "grep+outcome 组合只留 timeout：{out4d}");
        assert!(out4d.contains("超时被杀"), "{out4d}");

        // 4) --events：读 events.log 及轮转分片，支持 --tail/--event/--session/--json，不按 dir 过滤
        let ev = |v: serde_json::Value| serde_json::to_string(&v).unwrap();
        let e1 = ev(serde_json::json!({
            "ts": 1700000101, "time": "2023-11-14 22:15:01", "role": "claude",
            "event": "goal.human-detach", "session": "s1", "detail": "旧分片事件",
            "dir": "/other/project"
        }));
        let e2 = ev(serde_json::json!({
            "ts": 1700000102, "time": "2023-11-14 22:15:02", "role": "claude",
            "event": "goal.rotate", "session": "s2", "detail": "轮转会话",
            "result": "ok", "dir": "/other/project"
        }));
        let e3 = ev(serde_json::json!({
            "ts": 1700000103, "time": "2023-11-14 22:15:03", "role": "human",
            "event": "goal.human-attach", "session": "s1", "detail": "CPU 人工接管",
            "mode": "attach", "dir": pa
        }));
        std::fs::write(
            st_dir.join("events.log.1"),
            format!("{e1}\n不是 JSON 的坏行\n"),
        )
        .unwrap();
        std::fs::write(st_dir.join("events.log"), format!("{e2}\n{e3}\n")).unwrap();

        // 文本模式：默认 tail=50 全部，含分片，不按 dir 过滤，单行可读
        let (out5, err5, ok5) = run_g1(&["--events"]);
        assert!(ok5, "{err5}");
        let l5: Vec<&str> = out5.lines().collect();
        assert!(
            l5[0].starts_with(&format!(
                "vibe-anchor 事件日志（显示最近 3 条，共匹配 3 条；源：{}",
                st_dir.join("events.log").display()
            )),
            "events 表头：{out5}"
        );
        assert_eq!(l5.len(), 4, "头 + 3 条（跳过坏行）：{out5}");
        assert!(
            l5[1].contains("[goal.human-detach claude] session=s1 旧分片事件"),
            "{out5}"
        );
        assert!(
            l5[2].contains("[goal.rotate claude] session=s2 轮转会话"),
            "{out5}"
        );
        assert!(
            l5[3].contains("[goal.human-attach human] session=s1 CPU 人工接管"),
            "{out5}"
        );
        // 不按 dir 过滤：/other/project 的旧分片事件照样出现
        assert!(out5.contains("旧分片事件"), "{out5}");
        // 文本模式 --tail 2 只留最近 2 条
        let (out5t, _, _) = run_g1(&["--events", "--tail", "2"]);
        let l5t: Vec<&str> = out5t.lines().collect();
        assert_eq!(l5t.len(), 3, "{out5t}");
        assert!(out5t.contains("显示最近 2 条，共匹配 3 条"), "{out5t}");
        // --event / --session 过滤
        let (out5e, _, _) = run_g1(&["--events", "--event", "goal.rotate"]);
        assert!(
            out5e.contains("轮转会话") && !out5e.contains("旧分片事件"),
            "{out5e}"
        );
        assert_eq!(out5e.lines().count(), 2, "{out5e}");
        let (out5s, _, _) = run_g1(&["--events", "--session", "s1"]);
        assert!(
            out5s.lines().count() == 3,
            "s1 命中分片+主文件 2 条：{out5s}"
        );
        assert!(
            out5s.contains("旧分片事件") && out5s.contains("CPU 人工接管"),
            "{out5s}"
        );
        assert!(!out5s.contains("轮转会话"), "{out5s}");
        // --grep 在 events 上也生效（不区分大小写，匹配 detail/额外字段）
        let (out5g, _, _) = run_g1(&["--events", "--grep", "cpu"]);
        let l5g: Vec<&str> = out5g.lines().collect();
        assert_eq!(l5g.len(), 2, "grep cpu 命中 human-attach 的 CPU：{out5g}");
        // --json：返回 path/files/lines（含分片文件列表与原始 JSON 行）
        let (out5j, err5j, ok5j) = run_g1(&["--events", "--json", "--tail", "2"]);
        assert!(ok5j, "{err5j}");
        let v5j: serde_json::Value = serde_json::from_str(&out5j).unwrap();
        assert_eq!(
            v5j["path"],
            st_dir.join("events.log").to_string_lossy().as_ref(),
            "{v5j}"
        );
        let files5 = v5j["files"].as_array().unwrap();
        assert_eq!(files5.len(), 2, "应列出 .1 分片与主文件：{v5j}");
        assert!(
            files5[0]["path"]
                .as_str()
                .unwrap()
                .ends_with("events.log.1"),
            "{v5j}"
        );
        assert_eq!(
            files5[1]["path"].as_str().unwrap(),
            v5j["path"].as_str().unwrap()
        );
        let lines5 = v5j["lines"].as_array().unwrap();
        assert_eq!(lines5.len(), 2, "--tail 2 只留最近 2 条：{v5j}");
        assert!(lines5[0].as_str().unwrap().contains("轮转会话"), "{v5j}");
        assert!(
            lines5[1].as_str().unwrap().contains("CPU 人工接管"),
            "{v5j}"
        );
        // 空 events.log：明确提示且 --json 返回空 lines
        let empty_st = root.join("state-empty");
        std::fs::create_dir_all(&empty_st).unwrap();
        let (out5c, _, ok5c) = run_logs_cli(&tb, &proj_a, &g1, &empty_st, &cfg, &["--events"]);
        assert!(ok5c);
        assert!(out5c.starts_with("（没有匹配的事件日志："), "{out5c}");
        let (out5cj, _, ok5cj) =
            run_logs_cli(&tb, &proj_a, &g1, &empty_st, &cfg, &["--events", "--json"]);
        assert!(ok5cj);
        let v5cj: serde_json::Value = serde_json::from_str(&out5cj).unwrap();
        assert_eq!(v5cj["lines"].as_array().unwrap().len(), 0, "{v5cj}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `archive_transcript_with` 归档后按传入的 `[logging]` 清理旧归档：
    /// 份数触发 / 大小触发 / 始终保留最新一份，并在 archive 事件里记录 keep/max_bytes/removed。
    #[test]
    fn archive_transcript_with_prunes_by_keep_and_size_unit() {
        let root = std::env::temp_dir().join(format!("vg-arch-with-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        let _lg = crate::goallog::with_log_path_for_tests(root.join("goal.log"));
        let _cfg = crate::goallog::with_log_config_for_tests(crate::config::Logging {
            goal_log_mb: 0,
            max_total_mb: 0,
            ..Default::default()
        });
        let set_mtime = |p: &Path, secs: u64| {
            let f = std::fs::File::options().write(true).open(p).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
                .unwrap();
        };
        let archive_dir = |sid: &str| {
            root_goal_dir(&proj)
                .join("sessions")
                .join(sid)
                .join("archive")
        };
        let seed = |sid: &str, sizes: &[(u64, usize)]| {
            let ad = archive_dir(sid);
            std::fs::create_dir_all(&ad).unwrap();
            for (secs, bytes) in sizes {
                let p = ad.join(format!("old-{secs}.bin"));
                std::fs::write(&p, vec![b'o'; *bytes]).unwrap();
                set_mtime(&p, *secs);
            }
        };
        let src = root.join("transcript.jsonl");
        let mk_st = |sid: &str, gid: &str, bytes: usize| {
            std::fs::write(&src, vec![b't'; bytes]).unwrap();
            let mut st = state_with(task_with_criteria(1, 1));
            st.goal_id = gid.into();
            st.session_id = sid.into();
            st.transcript_path = src.to_string_lossy().to_string();
            st
        };
        let last_archive_event = |sid: &str| -> serde_json::Value {
            goal_log_entries(&root.join("goal.log"))
                .into_iter()
                .filter(|v| log_str(v, "event") == "archive" && log_str(v, "session_id") == sid)
                .last()
                .unwrap_or_else(|| panic!("缺少 {sid} 的 archive 事件"))
        };

        // 1) 份数触发：预置 4 份旧 10B + 新归档（40B）= 5 份，keep=2 → 删最旧 3 份
        seed("s1", &[(1, 10), (2, 10), (3, 10), (4, 10)]);
        let st1 = mk_st("s1", "g-arch2", 40);
        let lg_cnt = crate::config::Logging {
            archive_keep: 2,
            archive_max_mb: 0,
            ..Default::default()
        };
        let dst1 =
            archive_transcript_with(&proj, "s1", &st1, 1_700_000_000, &lg_cnt).expect("应归档成功");
        assert!(dst1.is_file(), "{}", dst1.display());
        assert_eq!(std::fs::read(&dst1).unwrap().len(), 40);
        let ad1 = archive_dir("s1");
        assert!(!ad1.join("old-1.bin").exists(), "最旧 old-1 应被删");
        assert!(!ad1.join("old-2.bin").exists(), "最旧 old-2 应被删");
        assert!(!ad1.join("old-3.bin").exists(), "最旧 old-3 应被删");
        assert!(ad1.join("old-4.bin").exists(), "较新 old-4 应保留");
        let v1 = last_archive_event("s1");
        assert_eq!(log_str(&v1, "goal_id"), "g-arch2", "{v1}");
        assert_eq!(log_str(&v1, "archived"), dst1.to_string_lossy(), "{v1}");
        assert_eq!(
            v1.get("archive_bytes").and_then(|x| x.as_u64()),
            Some(40),
            "{v1}"
        );
        assert_eq!(v1.get("keep").and_then(|x| x.as_u64()), Some(2), "{v1}");
        assert_eq!(
            v1.get("max_bytes").and_then(|x| x.as_u64()),
            Some(0),
            "{v1}"
        );
        assert_eq!(v1.get("removed").and_then(|x| x.as_u64()), Some(3), "{v1}");
        assert_eq!(
            v1.get("removed_bytes").and_then(|x| x.as_u64()),
            Some(30),
            "{v1}"
        );

        // 2) 大小触发：预置 2 份旧 700KiB + 新归档 700KiB = 2.05MiB > 1MiB，keep=0 → 删最旧 2 份
        let kib700 = 700 * 1024;
        seed("s2", &[(1, kib700), (2, kib700)]);
        let st2 = mk_st("s2", "g-arch3", kib700);
        let lg_size = crate::config::Logging {
            archive_keep: 0,
            archive_max_mb: 1,
            ..Default::default()
        };
        let dst2 = archive_transcript_with(&proj, "s2", &st2, 1_700_000_001, &lg_size)
            .expect("应归档成功");
        let ad2 = archive_dir("s2");
        assert!(!ad2.join("old-1.bin").exists() && !ad2.join("old-2.bin").exists());
        assert!(dst2.is_file(), "新归档应保留");
        let v2 = last_archive_event("s2");
        assert_eq!(v2.get("keep").and_then(|x| x.as_u64()), Some(0), "{v2}");
        assert_eq!(
            v2.get("max_bytes").and_then(|x| x.as_u64()),
            Some(1024 * 1024),
            "{v2}"
        );
        assert_eq!(v2.get("removed").and_then(|x| x.as_u64()), Some(2), "{v2}");
        assert_eq!(
            v2.get("removed_bytes").and_then(|x| x.as_u64()),
            Some((2 * kib700) as u64),
            "{v2}"
        );

        // 3) 始终保留最新一份：1 份旧 700KiB + 新归档 1.2MiB > 1MiB，只删得掉旧的那份
        let mib1200 = 1200 * 1024;
        seed("s3", &[(1, kib700)]);
        let st3 = mk_st("s3", "g-arch4", mib1200);
        let dst3 = archive_transcript_with(&proj, "s3", &st3, 1_700_000_002, &lg_size)
            .expect("应归档成功");
        let ad3 = archive_dir("s3");
        assert!(!ad3.join("old-1.bin").exists(), "旧归档应被删");
        assert!(dst3.is_file(), "最新归档必须保留");
        let v3 = last_archive_event("s3");
        assert_eq!(v3.get("removed").and_then(|x| x.as_u64()), Some(1), "{v3}");
        assert_eq!(
            v3.get("removed_bytes").and_then(|x| x.as_u64()),
            Some(kib700 as u64),
            "{v3}"
        );

        // 4) 单份即超限：只有新归档 1.2MiB > 1MiB，也绝不删最新一份
        let st4 = mk_st("s4", "g-arch5", mib1200);
        let dst4 = archive_transcript_with(&proj, "s4", &st4, 1_700_000_003, &lg_size)
            .expect("应归档成功");
        assert!(dst4.is_file(), "单份超限也必须保留最新一份");
        let v4 = last_archive_event("s4");
        assert_eq!(v4.get("removed").and_then(|x| x.as_u64()), Some(0), "{v4}");
        assert_eq!(
            v4.get("removed_bytes").and_then(|x| x.as_u64()),
            Some(0),
            "{v4}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 子进程 `insights` 读取轮转后的 goal-watchdog.log（`.1` 分片 + 主文件合并统计），
    /// `--json` / `--top` / 文本输出均可用。
    /// `build_log_observability` 纯函数：事件分布、cmd 成败与成功率、最慢命令 top、
    /// 错误 Top、最近 cmd 失败（最多 5 条、按时间升序），坏行/非 JSON/空行/非对象跳过；空输入全零。
    #[test]
    fn build_log_observability_unit() {
        let line = |v: serde_json::Value| serde_json::to_string(&v).unwrap();
        let lines: Vec<String> = vec![
            line(
                serde_json::json!({"ts": 100, "event": "cmd", "cmd": "plan", "outcome": "ok", "duration_ms": 10}),
            ),
            line(
                serde_json::json!({"ts": 200, "event": "cmd", "cmd": "validate", "outcome": "ok", "duration_ms": 50}),
            ),
            line(
                serde_json::json!({"ts": 300, "event": "cmd", "cmd": "finish", "outcome": "err", "duration_ms": 5, "error": "boom"}),
            ),
            line(
                serde_json::json!({"ts": 400, "event": "cmd", "cmd": "finish", "outcome": "timeout", "duration_ms": 99, "error": "boom"}),
            ),
            line(
                serde_json::json!({"ts": 500, "event": "cmd", "cmd": "rotate", "outcome": "err", "duration_ms": 7, "error": "pane 未找到"}),
            ),
            line(
                serde_json::json!({"ts": 600, "event": "cmd", "cmd": "logs", "outcome": "err", "duration_ms": 1, "error": "boom"}),
            ),
            line(
                serde_json::json!({"ts": 700, "event": "cmd", "cmd": "status", "outcome": "err", "duration_ms": 2, "error": "向上"}),
            ),
            line(
                serde_json::json!({"ts": 800, "event": "cmd", "cmd": "evidence", "outcome": "err", "duration_ms": 3, "error": "boom"}),
            ),
            line(
                serde_json::json!({"ts": 900, "event": "validate", "outcome": "passed", "duration_ms": 20}),
            ),
            line(
                serde_json::json!({"ts": 1000, "event": "history", "history_event": "plan-created"}),
            ),
            "不是 JSON 的坏行".to_string(),
            "[1,2,3]".to_string(),
            "{}".to_string(),
            String::new(),
        ];
        let obs = build_log_observability(&lines, 3);
        assert_eq!(obs.log_events.get("cmd").copied(), Some(8), "{obs:?}");
        assert_eq!(obs.log_events.get("validate").copied(), Some(1));
        assert_eq!(obs.log_events.get("history").copied(), Some(1));
        assert_eq!(
            obs.log_events.len(),
            3,
            "坏行/非对象/空行不计：{:?}",
            obs.log_events
        );
        assert_eq!(obs.cmd_outcomes.get("ok").copied(), Some(2));
        assert_eq!(obs.cmd_outcomes.get("err").copied(), Some(5));
        assert_eq!(obs.cmd_outcomes.get("timeout").copied(), Some(1));
        assert!(
            (obs.cmd_success_rate - 2.0 / 8.0).abs() < 1e-9,
            "{}",
            obs.cmd_success_rate
        );
        // slowest_cmds：按耗时降序、top=3 截断
        assert_eq!(obs.slowest_cmds.len(), 3, "{:?}", obs.slowest_cmds);
        assert_eq!(
            obs.slowest_cmds[0],
            InsightSlowCmd {
                cmd: "finish".into(),
                outcome: "timeout".into(),
                duration_ms: 99
            }
        );
        assert_eq!(obs.slowest_cmds[1].cmd, "validate");
        assert_eq!(obs.slowest_cmds[2].cmd, "plan");
        // errors_top：按次数降序再按文本升序、top=3 截断（boom×4、pane 未找到×1、向上×1）
        let errs: Vec<(String, usize)> = obs
            .errors_top
            .iter()
            .map(|e| (e.error.clone(), e.count))
            .collect();
        assert_eq!(
            errs,
            vec![
                ("boom".to_string(), 4),
                ("pane 未找到".to_string(), 1),
                ("向上".to_string(), 1)
            ],
            "{:?}",
            obs.errors_top
        );
        // recent_errors：最多 5 条、按 ts 升序（最旧在前），全部是 cmd 非 ok 记录
        assert_eq!(obs.recent_errors.len(), 5, "{:?}", obs.recent_errors);
        assert_eq!(
            obs.recent_errors[0].ts, 400,
            "只保留最近 5 条，最早的 ts=300 被挤掉"
        );
        assert_eq!(obs.recent_errors[0].cmd, "finish");
        assert_eq!(obs.recent_errors[0].outcome, "timeout");
        assert_eq!(obs.recent_errors[4].ts, 800);
        assert_eq!(obs.recent_errors[4].cmd, "evidence");
        assert!(
            obs.recent_errors[4].time.contains("-"),
            "time 由 fmt_time 填充：{}",
            obs.recent_errors[4].time
        );
        // 空输入：全默认，不 panic；top=0 时列表为空、成功率仍按 cmd 事件计数
        let empty = build_log_observability(&[], 5);
        assert!(empty.log_events.is_empty() && empty.cmd_outcomes.is_empty());
        assert_eq!(empty.cmd_success_rate, 0.0);
        assert!(
            empty.slowest_cmds.is_empty()
                && empty.errors_top.is_empty()
                && empty.recent_errors.is_empty()
        );
        let zero_top = build_log_observability(&lines, 0);
        assert!(zero_top.slowest_cmds.is_empty() && zero_top.errors_top.is_empty());
        assert_eq!(
            zero_top.recent_errors.len(),
            5,
            "recent_errors 不受 --top 控制"
        );
    }

    /// `attach_log_observability` 把统计并入 Insights（JSON 字段落位、文本「操作日志统计」段、
    /// 空 goal.log 显示 0 条），且 `build_insights` 原签名不变。
    #[test]
    fn attach_log_observability_to_insights_unit() {
        let ins = build_insights(&[], &[], 300, 5);
        let mut ins = ins;
        assert!(ins.log_events.is_empty());
        let js = serde_json::to_value(&ins).unwrap();
        for k in [
            "log_events",
            "cmd_outcomes",
            "cmd_success_rate",
            "slowest_cmds",
            "errors_top",
            "recent_errors",
        ] {
            assert!(js.get(k).is_some(), "Insights JSON 应含 {k}：{js}");
        }
        let r_empty = render_insights(&ins);
        assert!(
            r_empty.contains("操作日志统计（goal.log）：0 条"),
            "{r_empty}"
        );
        let lines = vec![
            serde_json::to_string(&serde_json::json!({"ts": 100, "event": "cmd", "cmd": "plan", "outcome": "ok", "duration_ms": 12})).unwrap(),
            serde_json::to_string(&serde_json::json!({"ts": 200, "event": "cmd", "cmd": "rotate", "outcome": "err", "duration_ms": 7, "error": "pane 未找到"})).unwrap(),
        ];
        let obs = build_log_observability(&lines, 5);
        attach_log_observability(&mut ins, obs);
        assert_eq!(ins.log_events.get("cmd").copied(), Some(2));
        assert!((ins.cmd_success_rate - 0.5).abs() < 1e-9);
        let js2 = serde_json::to_value(&ins).unwrap();
        assert_eq!(js2["cmd_outcomes"]["ok"], 1, "{js2}");
        assert_eq!(js2["slowest_cmds"][0]["cmd"], "plan", "{js2}");
        assert_eq!(js2["errors_top"][0]["error"], "pane 未找到", "{js2}");
        assert_eq!(js2["recent_errors"][0]["cmd"], "rotate", "{js2}");
        let r = render_insights(&ins);
        assert!(r.contains("操作日志统计（goal.log）："), "{r}");
        assert!(r.contains("事件分布：cmd=2"), "{r}");
        assert!(r.contains("cmd 成功率：50.0%（err=1 · ok=1）"), "{r}");
        assert!(r.contains("最慢命令：plan ok 12ms；rotate err 7ms"), "{r}");
        assert!(
            r.contains("错误 Top：") && r.contains("1. pane 未找到 ×1"),
            "{r}"
        );
        assert!(
            r.contains("最近失败：") && r.contains("rotate err 7ms — pane 未找到"),
            "{r}"
        );
    }

    #[test]
    fn insights_reads_rotated_watchdog_log_e2e() {
        let root = std::env::temp_dir().join(format!("vg-insights-rot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        let gstate = root.join("gstate");
        for d in [&proj, &st_dir, &cfgdir, &gstate] {
            std::fs::create_dir_all(d).unwrap();
        }
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\n").unwrap();
        let p = proj.to_string_lossy().to_string();
        // .1（旧分片）：va-a-1 nudged ×10、va-b-2 nudged ×3、va-c-3 rotated ×1
        let mut old = String::new();
        for i in 0..10 {
            old.push_str(&format!(
                "[2023-11-14 22:13:{i:02}] {p} va-a-1 nudged T1 — 旧分片n{i}\n"
            ));
        }
        for i in 0..3 {
            old.push_str(&format!(
                "[2023-11-14 22:14:{i:02}] {p} va-b-2 nudged T1 — 旧分片b{i}\n"
            ));
        }
        old.push_str(&format!(
            "[2023-11-14 22:15:00] {p} va-c-3 rotated T1 — 旧分片rotate\n"
        ));
        std::fs::write(gstate.join("goal-watchdog.log.1"), &old).unwrap();
        // 主文件：va-c-3 rotated ×2、va-x-9 ok ×1
        let mut main = String::new();
        main.push_str(&format!(
            "[2023-11-14 22:16:00] {p} va-c-3 rotated T1 — 新分片rotate1\n"
        ));
        main.push_str(&format!(
            "[2023-11-14 22:16:01] {p} va-c-3 rotated T1 — 新分片rotate2\n"
        ));
        main.push_str(&format!(
            "[2023-11-14 22:16:02] {p} va-x-9 ok T1 — 忽略的动作\n"
        ));
        std::fs::write(gstate.join("goal-watchdog.log"), &main).unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let run_ins = |args: &[&str]| -> String {
            let out = std::process::Command::new(&tb)
                .arg("insights")
                .args(args)
                .current_dir(&proj)
                .env("VIBE_GOAL_STATE_DIR", &gstate)
                .env("VIBE_ANCHOR_STATE_DIR", &st_dir)
                .env("VIBE_ANCHOR_CONFIG", &cfg)
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .env_remove("VIBE_ANCHOR_SESSION")
                .env_remove("VIBE_ANCHOR_DIR")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "insights 失败：\nstdout={}\nstderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        // --json：跨 .1 与主文件合并计数
        let js: serde_json::Value = serde_json::from_str(&run_ins(&["--json"])).unwrap();
        assert_eq!(js["nudge_actions"]["nudged"].as_u64(), Some(13), "{js}");
        assert_eq!(js["nudge_actions"]["rotated"].as_u64(), Some(3), "{js}");
        assert_eq!(js["nudge_actions"]["ok"].as_u64(), Some(1), "{js}");
        let nudged = js["nudged_sessions_top"].as_array().unwrap();
        assert_eq!(nudged[0][0], "va-a-1", "{js}");
        assert_eq!(nudged[0][1].as_u64(), Some(10), "{js}");
        assert_eq!(nudged[1][0], "va-b-2", "{js}");
        assert_eq!(nudged[1][1].as_u64(), Some(3), "{js}");
        let rotated = js["rotated_sessions_top"].as_array().unwrap();
        assert_eq!(
            rotated[0][0], "va-c-3",
            "旧分片+主文件的 rotate 应合并：{js}"
        );
        assert_eq!(rotated[0][1].as_u64(), Some(3), "{js}");
        let sug: Vec<String> = js["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_string())
            .collect();
        assert!(
            sug.iter()
                .any(|s| s.contains("watchdog nudge 热点：va-a-1")),
            "应给出 nudge 热点建议：{sug:?}"
        );
        assert!(
            sug.iter().any(|s| s.contains("反复 rotate：va-c-3")),
            "应给出 rotate 热点建议：{sug:?}"
        );
        // --top 1：热点列表只取第 1 名
        let js_top: serde_json::Value =
            serde_json::from_str(&run_ins(&["--json", "--top", "1"])).unwrap();
        assert_eq!(js_top["nudged_sessions_top"].as_array().unwrap().len(), 1);
        assert_eq!(js_top["rotated_sessions_top"].as_array().unwrap().len(), 1);
        // 文本输出包含 watchdog 统计与热点
        let text = run_ins(&[]);
        assert!(text.contains("watchdog 动作："), "{text}");
        assert!(text.contains("nudge 热点：va-a-1×10"), "{text}");
        assert!(text.contains("rotate 热点：va-c-3×3"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 子进程 `insights` 接入 goal.log（跨 `.1` 分片与主文件）：`--json` 的 log_events /
    /// cmd_outcomes / cmd_success_rate / slowest_cmds / errors_top / recent_errors，
    /// 文本「操作日志统计」段，以及空 goal.log 优雅显示 0 条。
    #[test]
    fn insights_goal_log_observability_e2e() {
        let root = std::env::temp_dir().join(format!("vg-insights-goallog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        let gstate = root.join("gstate");
        for d in [&proj, &st_dir, &cfgdir, &gstate] {
            std::fs::create_dir_all(d).unwrap();
        }
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let run_ins = |gstate: &std::path::Path, args: &[&str]| -> (String, String, bool) {
            let out = std::process::Command::new(&tb)
                .arg("insights")
                .args(args)
                .current_dir(&proj)
                .env("VIBE_GOAL_STATE_DIR", gstate)
                .env("VIBE_ANCHOR_STATE_DIR", &st_dir)
                .env("VIBE_ANCHOR_CONFIG", &cfg)
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .env_remove("VIBE_ANCHOR_SESSION")
                .env_remove("VIBE_ANCHOR_DIR")
                .output()
                .unwrap();
            (
                String::from_utf8_lossy(&out.stdout).to_string(),
                String::from_utf8_lossy(&out.stderr).to_string(),
                out.status.success(),
            )
        };

        // insights 自身也走 log_cmd_and_run，会在读完日志后追加一条 cmd=insights 事件；
        // 每次调用前清空并重写 fixture，保证断言符合预期。
        let clear_logs = |g: &std::path::Path| {
            for f in [
                "goal.log",
                "goal.log.1",
                "goal-watchdog.log",
                "goal-watchdog.log.1",
            ] {
                let _ = std::fs::remove_file(g.join(f));
            }
        };

        // 1) 空 goal.log：成功退出、JSON 字段存在且为 0/空、文本显示 0 条不报错
        clear_logs(&gstate);
        let (out0, err0, ok0) = run_ins(&gstate, &["--json"]);
        assert!(ok0, "空日志 insights 应成功：{err0}");
        let js0: serde_json::Value = serde_json::from_str(&out0).unwrap();
        assert!(js0["log_events"].as_object().unwrap().is_empty(), "{js0}");
        assert!(js0["cmd_outcomes"].as_object().unwrap().is_empty(), "{js0}");
        assert_eq!(js0["cmd_success_rate"].as_f64(), Some(0.0), "{js0}");
        assert!(js0["slowest_cmds"].as_array().unwrap().is_empty(), "{js0}");
        assert!(js0["errors_top"].as_array().unwrap().is_empty(), "{js0}");
        assert!(js0["recent_errors"].as_array().unwrap().is_empty(), "{js0}");
        clear_logs(&gstate);
        let (text0, err_text0, ok_text0) = run_ins(&gstate, &[]);
        assert!(ok_text0, "空日志文本 insights 应成功：{err_text0}");
        assert!(text0.contains("操作日志统计（goal.log）：0 条"), "{text0}");

        // 2) 写入 fixture：.1 分片 + 主文件（跨分片合并统计、坏行跳过）
        let line = |v: serde_json::Value| serde_json::to_string(&v).unwrap();
        // .1（旧分片）：plan ok ×2、rotate err ×1（含错误文本）、validate passed ×1
        let old = format!(
            "{}\n{}\n{}\n{}\n不是 JSON 的坏行\n",
            line(
                serde_json::json!({"ts": 1700000001, "event": "cmd", "cmd": "plan", "outcome": "ok", "duration_ms": 12})
            ),
            line(
                serde_json::json!({"ts": 1700000002, "event": "cmd", "cmd": "plan", "outcome": "ok", "duration_ms": 30})
            ),
            line(
                serde_json::json!({"ts": 1700000003, "event": "cmd", "cmd": "rotate", "outcome": "err", "duration_ms": 7, "error": "pane 未找到"})
            ),
            line(
                serde_json::json!({"ts": 1700000004, "event": "validate", "outcome": "passed", "duration_ms": 42, "cmd": "cargo test"})
            ),
        );
        // 主文件：finish err ×2（error=boom，其中 1 条 timeout）、logs ok ×1、history ×1、archive ×1、坏行
        let main = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{{\"坏\":\n",
            line(
                serde_json::json!({"ts": 1700000005, "event": "cmd", "cmd": "finish", "outcome": "err", "duration_ms": 5, "error": "boom"})
            ),
            line(
                serde_json::json!({"ts": 1700000006, "event": "cmd", "cmd": "finish", "outcome": "timeout", "duration_ms": 99, "error": "boom"})
            ),
            line(
                serde_json::json!({"ts": 1700000007, "event": "cmd", "cmd": "logs", "outcome": "ok", "duration_ms": 3})
            ),
            line(
                serde_json::json!({"ts": 1700000008, "event": "history", "history_event": "plan-created"})
            ),
            line(
                serde_json::json!({"ts": 1700000009, "event": "archive", "detail": "归档 transcript"})
            ),
            line(
                serde_json::json!({"ts": 1700000010, "event": "cmd", "cmd": "status", "outcome": "err", "duration_ms": 1, "error": "pane 未找到"})
            ),
        );
        let write_fixture = |g: &std::path::Path| {
            clear_logs(g);
            std::fs::write(g.join("goal.log.1"), &old).unwrap();
            std::fs::write(g.join("goal.log"), &main).unwrap();
        };
        write_fixture(&gstate);
        let (out, err, ok) = run_ins(&gstate, &["--json", "--top", "2"]);
        assert!(ok, "insights --json 失败：{err}");
        let js: serde_json::Value = serde_json::from_str(&out).unwrap();
        // 事件分布：cmd 7（plan2 + rotate1 + finish2 + logs1 + status1）、validate1、history1、archive1
        assert_eq!(js["log_events"]["cmd"], 7, "{js}");
        assert_eq!(js["log_events"]["validate"], 1, "{js}");
        assert_eq!(js["log_events"]["history"], 1, "{js}");
        assert_eq!(js["log_events"]["archive"], 1, "{js}");
        assert_eq!(
            js["log_events"].as_object().unwrap().len(),
            4,
            "坏行不应计入：{js}"
        );
        // cmd 成败：ok=3（plan2+logs1）、err=3（rotate1+finish1+status1）、timeout=1 → 成功率 3/7
        assert_eq!(js["cmd_outcomes"]["ok"], 3, "{js}");
        assert_eq!(js["cmd_outcomes"]["err"], 3, "{js}");
        assert_eq!(js["cmd_outcomes"]["timeout"], 1, "{js}");
        let rate = js["cmd_success_rate"].as_f64().unwrap();
        assert!(
            (rate - 3.0 / 7.0).abs() < 1e-9,
            "cmd_success_rate={rate}：{js}"
        );
        // slowest_cmds：--top 2 只保留最慢 2 条（finish timeout 99ms、validate 没进 cmd 不计 → plan ok 30ms）
        let slow = js["slowest_cmds"].as_array().unwrap();
        assert_eq!(slow.len(), 2, "{js}");
        assert_eq!(slow[0]["cmd"], "finish", "{js}");
        assert_eq!(slow[0]["outcome"], "timeout", "{js}");
        assert_eq!(slow[0]["duration_ms"], 99, "{js}");
        assert_eq!(slow[1]["cmd"], "plan", "{js}");
        assert_eq!(slow[1]["duration_ms"], 30, "{js}");
        // errors_top：boom×2、pane 未找到×2（同次数按文本升序）
        let errs = js["errors_top"].as_array().unwrap();
        assert_eq!(errs.len(), 2, "{js}");
        assert_eq!(errs[0]["error"], "boom", "{js}");
        assert_eq!(errs[0]["count"], 2, "{js}");
        assert_eq!(errs[1]["error"], "pane 未找到", "{js}");
        assert_eq!(errs[1]["count"], 2, "{js}");
        // recent_errors：4 条 cmd 失败、按 ts 升序
        let rec = js["recent_errors"].as_array().unwrap();
        assert_eq!(rec.len(), 4, "{js}");
        assert_eq!(rec[0]["ts"], 1700000003, "{js}");
        assert_eq!(rec[0]["cmd"], "rotate", "{js}");
        assert_eq!(rec[0]["error"], "pane 未找到", "{js}");
        assert_eq!(rec[3]["ts"], 1700000010, "{js}");
        assert_eq!(rec[3]["cmd"], "status", "{js}");
        assert!(rec[0]["time"].as_str().unwrap().contains('-'), "{js}");
        // 文本输出：「操作日志统计」段含事件分布、成功率、最慢命令、错误 Top、最近失败
        write_fixture(&gstate);
        let (text, err_text, ok_text) = run_ins(&gstate, &["--top", "10"]);
        assert!(ok_text, "文本 insights 失败：{err_text}");
        assert!(text.contains("操作日志统计（goal.log）："), "{text}");
        assert!(
            text.contains("事件分布：") && text.contains("archive=1") && text.contains("cmd=7"),
            "{text}"
        );
        assert!(
            text.contains("cmd 成功率：42.9%（err=3 · ok=3 · timeout=1）"),
            "{text}"
        );
        assert!(text.contains("最慢命令：finish timeout 99ms"), "{text}");
        assert!(
            text.contains("错误 Top：") && text.contains("1. boom ×2"),
            "{text}"
        );
        assert!(
            text.contains("最近失败：") && text.contains("status err 1ms — pane 未找到"),
            "{text}"
        );
        // --top 1 时 slowest_cmds / errors_top 只取 1 条
        write_fixture(&gstate);
        let (out_top1, _, ok_top1) = run_ins(&gstate, &["--json", "--top", "1"]);
        assert!(ok_top1);
        let js_top1: serde_json::Value = serde_json::from_str(&out_top1).unwrap();
        assert_eq!(
            js_top1["slowest_cmds"].as_array().unwrap().len(),
            1,
            "{js_top1}"
        );
        assert_eq!(
            js_top1["errors_top"].as_array().unwrap().len(),
            1,
            "{js_top1}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 子进程 `logs --stats`：默认值（10MiB×3、archive 3/256MiB、总上限 80MiB）、
    /// 自定义 `[logging]`、`--json` 字段与文本输出、`--all` 跨项目汇总。
    /// `build_logs_summary` 纯函数单测：事件分布、cmd 成败计数、平均/最大耗时、错误 Top、时间范围。
    #[test]
    fn build_logs_summary_unit() {
        let rows: Vec<(serde_json::Value, String)> = vec![
            (
                serde_json::json!({"ts": 100, "event": "cmd", "cmd": "start", "outcome": "ok", "duration_ms": 10}),
                String::new(),
            ),
            (
                serde_json::json!({"ts": 200, "event": "cmd", "cmd": "start", "outcome": "ok", "duration_ms": 30}),
                String::new(),
            ),
            (
                serde_json::json!({"ts": 300, "event": "cmd", "cmd": "finish", "outcome": "err", "duration_ms": 5, "error": "boom"}),
                String::new(),
            ),
            (
                serde_json::json!({"ts": 400, "event": "cmd", "cmd": "finish", "outcome": "timeout", "duration_ms": 99, "error": "boom"}),
                String::new(),
            ),
            (
                serde_json::json!({"ts": 500, "event": "validate", "outcome": "passed", "duration_ms": 20, "cmd": "cargo test"}),
                String::new(),
            ),
            (
                serde_json::json!({"ts": 0, "event": "history"}),
                String::new(),
            ),
        ];
        let sm = build_logs_summary(&rows);
        assert_eq!(sm["total_lines"], 6);
        assert_eq!(sm["by_event"]["cmd"], 4);
        assert_eq!(sm["by_event"]["validate"], 1);
        assert_eq!(sm["by_event"]["history"], 1);
        assert_eq!(sm["by_outcome"]["ok"], 2);
        assert_eq!(sm["by_outcome"]["err"], 1);
        assert_eq!(sm["by_outcome"]["timeout"], 1);
        let cmds = sm["commands"].as_array().unwrap();
        assert_eq!(cmds.len(), 2, "{sm}");
        let start = cmds.iter().find(|c| c["cmd"] == "start").unwrap();
        assert_eq!(start["count"], 2);
        assert!((start["avg_duration_ms"].as_f64().unwrap() - 20.0).abs() < 1e-9);
        assert_eq!(start["max_duration_ms"], 30);
        let finish = cmds.iter().find(|c| c["cmd"] == "finish").unwrap();
        assert_eq!(finish["count"], 2);
        assert!((finish["avg_duration_ms"].as_f64().unwrap() - 52.0).abs() < 1e-9);
        assert_eq!(finish["max_duration_ms"], 99);
        let errs = sm["errors_top"].as_array().unwrap();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0]["error"], "boom");
        assert_eq!(errs[0]["count"], 2);
        assert_eq!(sm["earliest_ts"], 100);
        assert_eq!(sm["latest_ts"], 500);
        // 空输入：全零/空，不 panic
        let empty = build_logs_summary(&[]);
        assert_eq!(empty["total_lines"], 0);
        assert!(empty["by_event"].as_object().unwrap().is_empty());
        assert!(empty["commands"].as_array().unwrap().is_empty());
        assert!(empty["errors_top"].as_array().unwrap().is_empty());
        assert!(empty["earliest_ts"].is_null());
        assert!(empty["latest_ts"].is_null());
    }

    /// 子进程 e2e：`logs --summary`（文本与 JSON、过滤组合、空日志、坏行容错）
    /// 与 `logs --stats` 新字段（units_note / stats_extra / 文本汇总行）。
    #[test]
    fn logs_summary_and_stats_extra_e2e() {
        let root = std::env::temp_dir().join(format!("vg-logs-sum-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj_a = root.join("proj-a");
        let proj_b = root.join("proj-b");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        for d in [&proj_a, &proj_b, &st_dir, &cfgdir] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::create_dir_all(proj_a.join(".vibe-anchor/goal/sessions/s1")).unwrap();
        std::fs::write(
            proj_a.join(".vibe-anchor/goal/sessions/s1/state.json"),
            "{}",
        )
        .unwrap();
        let ad_a = proj_a.join(".vibe-anchor/goal/sessions/s1/archive");
        std::fs::create_dir_all(&ad_a).unwrap();
        std::fs::write(ad_a.join("a.bin"), vec![b'a'; 16]).unwrap();
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let pa = proj_a.to_string_lossy().to_string();
        let pb = proj_b.to_string_lossy().to_string();
        let g1 = root.join("gs-sum");
        let reset = |g: &std::path::Path| {
            let _ = std::fs::remove_dir_all(g);
            write_logs_fixture(g, &pa, &pb);
        };

        // 1) 文本：默认项目过滤 + tail=0 → 7 条本项目记录
        reset(&g1);
        let (out1, err1, ok1) = run_logs_cli(
            &tb,
            &proj_a,
            &g1,
            &st_dir,
            &cfg,
            &["--summary", "--tail", "0"],
        );
        assert!(ok1, "{err1}");
        assert!(
            out1.starts_with(&format!(
                "vibe-goal 日志汇总（项目 {}；共匹配 7 条；源：{}）",
                proj_a.display(),
                g1.join("goal.log").display()
            )),
            "summary 表头：{out1}"
        );
        assert!(out1.contains("事件分布："), "{out1}");
        assert!(
            out1.contains("archive=2") && out1.contains("cmd=1") && out1.contains("validate=1"),
            "事件分布应含各类计数：{out1}"
        );
        assert!(out1.contains("cmd 结果：ok=1（成功率 100.0%）"), "{out1}");
        assert!(
            out1.contains("cmd 耗时：plan×1（avg 12.0ms / max 12ms）"),
            "{out1}"
        );
        assert!(out1.contains("时间范围："), "{out1}");
        assert!(!out1.contains("rotate"), "默认不含项目 B：{out1}");

        // 2) JSON：字段齐全 + 坏行容错（fixture 含一行非 JSON）
        reset(&g1);
        let (out2, err2, ok2) = run_logs_cli(
            &tb,
            &proj_a,
            &g1,
            &st_dir,
            &cfg,
            &["--summary", "--json", "--tail", "0"],
        );
        assert!(ok2, "{err2}");
        let js2: serde_json::Value = serde_json::from_str(&out2).unwrap();
        assert_eq!(js2["total_lines"], 7, "{js2}");
        assert_eq!(js2["by_event"]["archive"], 2, "{js2}");
        assert_eq!(js2["by_event"]["cmd"], 1, "{js2}");
        assert_eq!(js2["by_event"]["history"], 1, "{js2}");
        assert_eq!(js2["by_event"]["hook"], 1, "{js2}");
        assert_eq!(js2["by_event"]["validate"], 1, "{js2}");
        assert_eq!(js2["by_event"]["watchdog"], 1, "{js2}");
        assert_eq!(js2["by_outcome"]["ok"], 1, "{js2}");
        let cmds2 = js2["commands"].as_array().unwrap();
        assert_eq!(cmds2.len(), 1, "{js2}");
        assert_eq!(cmds2[0]["cmd"], "plan");
        assert_eq!(cmds2[0]["count"], 1);
        assert_eq!(cmds2[0]["max_duration_ms"], 12);
        assert!(js2["errors_top"].as_array().unwrap().is_empty(), "{js2}");
        assert_eq!(js2["earliest_ts"], 1700000001, "{js2}");
        assert_eq!(js2["latest_ts"], 1700000009, "{js2}");

        // 3) --all：含项目 B（rotate ok + rotate err）→ 9 条，错误 Top 有 pane 未找到
        reset(&g1);
        let (out3, err3, ok3) = run_logs_cli(
            &tb,
            &proj_a,
            &g1,
            &st_dir,
            &cfg,
            &["--summary", "--json", "--all", "--tail", "0"],
        );
        assert!(ok3, "{err3}");
        let js3: serde_json::Value = serde_json::from_str(&out3).unwrap();
        assert_eq!(js3["total_lines"], 9, "{js3}");
        assert_eq!(js3["by_outcome"]["ok"], 2, "{js3}");
        assert_eq!(js3["by_outcome"]["err"], 1, "{js3}");
        let err_top = js3["errors_top"].as_array().unwrap();
        assert_eq!(err_top.len(), 1, "{js3}");
        assert_eq!(err_top[0]["error"], "pane 未找到", "{js3}");
        assert_eq!(err_top[0]["count"], 1, "{js3}");
        let cmds3 = js3["commands"].as_array().unwrap();
        let rotate = cmds3.iter().find(|c| c["cmd"] == "rotate").unwrap();
        assert_eq!(rotate["count"], 2, "{js3}");
        assert!((rotate["avg_duration_ms"].as_f64().unwrap() - 6.0).abs() < 1e-9);
        assert_eq!(rotate["max_duration_ms"], 7, "{js3}");
        // 文本模式错误 Top 段
        reset(&g1);
        let (out3t, _, ok3t) = run_logs_cli(
            &tb,
            &proj_a,
            &g1,
            &st_dir,
            &cfg,
            &["--summary", "--all", "--tail", "0"],
        );
        assert!(ok3t);
        assert!(out3t.contains("错误 Top："), "{out3t}");
        assert!(out3t.contains("1. pane 未找到 ×1"), "{out3t}");

        // 4) 过滤复用：--summary + --event cmd + --all + --cmd rotate → 2 条
        reset(&g1);
        let (out4, err4, ok4) = run_logs_cli(
            &tb,
            &proj_a,
            &g1,
            &st_dir,
            &cfg,
            &[
                "--summary",
                "--json",
                "--all",
                "--event",
                "cmd",
                "--cmd",
                "rotate",
            ],
        );
        assert!(ok4, "{err4}");
        let js4: serde_json::Value = serde_json::from_str(&out4).unwrap();
        assert_eq!(js4["total_lines"], 2, "{js4}");
        assert_eq!(js4["by_outcome"]["ok"], 1, "{js4}");
        assert_eq!(js4["by_outcome"]["err"], 1, "{js4}");
        // 过滤后无匹配：文本含「没有匹配」、JSON total_lines=0
        reset(&g1);
        let (out5, _, ok5) = run_logs_cli(
            &tb,
            &proj_a,
            &g1,
            &st_dir,
            &cfg,
            &["--summary", "--event", "cmd", "--goal", "g-999"],
        );
        assert!(ok5);
        assert!(out5.contains("没有匹配"), "{out5}");
        assert!(out5.contains("0 条"), "{out5}");
        reset(&g1);
        let (out5j, _, ok5j) = run_logs_cli(
            &tb,
            &proj_a,
            &g1,
            &st_dir,
            &cfg,
            &["--summary", "--json", "--event", "cmd", "--goal", "g-999"],
        );
        assert!(ok5j);
        let js5: serde_json::Value = serde_json::from_str(&out5j).unwrap();
        assert_eq!(js5["total_lines"], 0, "{js5}");

        // 5) 空日志：明确提示含「没有匹配」与「0 条」
        let empty_state = root.join("gs-empty");
        std::fs::create_dir_all(&empty_state).unwrap();
        let (out6, _, ok6) =
            run_logs_cli(&tb, &proj_a, &empty_state, &st_dir, &cfg, &["--summary"]);
        assert!(ok6);
        assert!(
            out6.contains("没有匹配") && out6.contains("0 条"),
            "空日志提示：{out6}"
        );

        // 6) --stats 新字段：units_note 修正（不再有 skills_note）、stats_extra 四项、文本同步
        reset(&g1);
        let (out7, err7, ok7) =
            run_logs_cli(&tb, &proj_a, &g1, &st_dir, &cfg, &["--stats", "--json"]);
        assert!(ok7, "{err7}");
        let js7: serde_json::Value = serde_json::from_str(&out7).unwrap();
        assert!(
            js7["units_note"] == "limit fields in MiB; 0 means disabled",
            "{js7}"
        );
        assert!(
            js7.get("skills_note").is_none(),
            "skills_note 笔误应已移除：{js7}"
        );
        let se = &js7["stats_extra"];
        assert_eq!(
            se["goal_event_counts"]["cmd"], 3,
            "plan + rotate ok/err，含分片：{js7}"
        );
        assert_eq!(se["goal_event_counts"]["archive"], 2, "{js7}");
        assert_eq!(se["last_write_ts"], 1700000009, "{js7}");
        let expect_pct =
            js7["total_bytes"].as_f64().unwrap() / js7["max_total_bytes"].as_f64().unwrap() * 100.0;
        let got_pct = se["cap_usage_pct"].as_f64().unwrap();
        assert!(
            (got_pct - expect_pct).abs() < 0.01,
            "cap_usage_pct 应等于 total/max：{got_pct} vs {expect_pct}"
        );
        assert!(
            se["archive_last_mtime"].as_u64().unwrap() > 0,
            "归档文件应有 mtime：{js7}"
        );
        reset(&g1);
        let (out8, err8, ok8) = run_logs_cli(&tb, &proj_a, &g1, &st_dir, &cfg, &["--stats"]);
        assert!(ok8, "{err8}");
        assert!(out8.contains("汇总：goal.log 事件 "), "文本汇总行：{out8}");
        assert!(out8.contains("cmd=3"), "{out8}");
        assert!(out8.contains("总上限占用"), "{out8}");
        assert!(out8.contains("归档最近写入"), "{out8}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn logs_stats_e2e_text_json_defaults_and_custom() {
        let root = std::env::temp_dir().join(format!("vg-logs-stats-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj_a = root.join("proj-a");
        let proj_b = root.join("proj-b");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        for d in [&proj_a, &proj_b, &st_dir, &cfgdir] {
            std::fs::create_dir_all(d).unwrap();
        }
        // 项目 A 有一个会话与两份归档（10B + 20B）
        let ad_a = proj_a.join(".vibe-anchor/goal/sessions/s1/archive");
        std::fs::create_dir_all(&ad_a).unwrap();
        std::fs::write(
            proj_a.join(".vibe-anchor/goal/sessions/s1/state.json"),
            "{}",
        )
        .unwrap();
        std::fs::write(ad_a.join("a.bin"), vec![b'a'; 10]).unwrap();
        std::fs::write(ad_a.join("b.bin"), vec![b'b'; 20]).unwrap();
        // 项目 B 归档 30B
        let ad_b = proj_b.join(".vibe-anchor/goal/sessions/s2/archive");
        std::fs::create_dir_all(&ad_b).unwrap();
        std::fs::write(ad_b.join("c.bin"), vec![b'c'; 30]).unwrap();
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");

        // 1) 默认配置 + --json（全新 gstate/state，数值是写入本次 cmd 行之前的快照）
        let g1 = root.join("g-default-json");
        std::fs::create_dir_all(&g1).unwrap();
        std::fs::write(g1.join("goal.log.1"), b"oldgo").unwrap();
        std::fs::write(g1.join("goal.log"), b"new-goa").unwrap();
        std::fs::write(g1.join("goal-watchdog.log"), b"wd!").unwrap();
        std::fs::write(st_dir.join("events.log"), b"evnt").unwrap();
        let (out1, err1, ok1) =
            run_logs_cli(&tb, &proj_a, &g1, &st_dir, &cfg, &["--stats", "--json"]);
        assert!(ok1, "logs --stats --json 失败：{err1}");
        let js: serde_json::Value = serde_json::from_str(&out1).unwrap();
        assert_eq!(js["logging"]["goal_log_mb"], 10, "{js}");
        assert_eq!(js["logging"]["goal_log_keep"], 3, "{js}");
        assert_eq!(js["logging"]["events_log_mb"], 10, "{js}");
        assert_eq!(js["logging"]["events_log_keep"], 3, "{js}");
        assert_eq!(js["logging"]["watchdog_log_mb"], 10, "{js}");
        assert_eq!(js["logging"]["watchdog_log_keep"], 3, "{js}");
        assert_eq!(js["logging"]["archive_keep"], 3, "{js}");
        assert_eq!(js["logging"]["archive_max_mb"], 256, "{js}");
        assert_eq!(js["logging"]["max_total_mb"], 80, "{js}");
        assert_eq!(
            js["units_note"], "limit fields in MiB; 0 means disabled",
            "{js}"
        );
        assert!(
            js.get("skills_note").is_none(),
            "笔误字段 skills_note 应移除：{js}"
        );
        for k in [
            "goal_event_counts",
            "last_write_ts",
            "cap_usage_pct",
            "archive_last_mtime",
        ] {
            assert!(
                js["stats_extra"].get(k).is_some(),
                "stats_extra 缺少 {k}：{js}"
            );
        }
        assert_eq!(js["goal_log"]["total_bytes"], 12, "{js}");
        assert_eq!(js["goal_log"]["limit_bytes"], 10485760, "{js}");
        assert_eq!(js["goal_log"]["keep"], 3, "{js}");
        let gfiles = js["goal_log"]["files"].as_array().unwrap();
        assert_eq!(gfiles.len(), 2, "应列出 .1 与主文件：{js}");
        assert!(
            gfiles[0]["path"].as_str().unwrap().ends_with("goal.log.1"),
            "最旧分片排前：{js}"
        );
        assert_eq!(js["watchdog_log"]["total_bytes"], 3, "{js}");
        assert_eq!(js["events_log"]["total_bytes"], 4, "{js}");
        assert_eq!(js["events_log"]["limit_bytes"], 10485760, "{js}");
        assert_eq!(js["total_bytes"], 15, "{js}");
        assert_eq!(js["max_total_bytes"], 83886080, "{js}");
        assert_eq!(js["archive"]["dirs"], 1, "{js}");
        assert_eq!(js["archive"]["files"], 2, "{js}");
        assert_eq!(js["archive"]["bytes"], 30, "{js}");
        assert_eq!(js["archive"]["archive_keep"], 3, "{js}");
        assert_eq!(js["archive"]["archive_max_bytes"], 268435456, "{js}");
        assert_eq!(js["archive"]["projects"][0]["files"], 2, "{js}");
        assert_eq!(js["archive"]["projects"][0]["bytes"], 30, "{js}");

        // 2) 默认配置文本输出（另起一份状态，避免上次 cmd 行影响）
        let g2 = root.join("g-default-text");
        std::fs::create_dir_all(&g2).unwrap();
        std::fs::write(g2.join("goal.log.1"), b"oldgo").unwrap();
        std::fs::write(g2.join("goal.log"), b"new-goa").unwrap();
        std::fs::write(g2.join("goal-watchdog.log"), b"wd!").unwrap();
        let (out2, err2, ok2) = run_logs_cli(&tb, &proj_a, &g2, &st_dir, &cfg, &["--stats"]);
        assert!(ok2, "logs --stats 失败：{err2}");
        assert!(
            out2.starts_with(&format!(
                "vibe-goal 日志占用与上限（项目 {}）",
                proj_a.display()
            )),
            "{out2}"
        );
        assert!(out2.contains("2 个文件；轮转 10 MiB × 3 份"), "{out2}");
        assert!(
            out2.contains("1 个文件；轮转 10 MiB × 3 份"),
            "watchdog 行：{out2}"
        );
        assert!(out2.contains("goal+watchdog 合计"), "{out2}");
        assert!(out2.contains("80.0 MiB（未超限）"), "{out2}");
        assert!(out2.contains("与 vibe-anchor 共享"), "{out2}");
        assert!(
            out2.contains("1 个归档目录 / 2 份；每目录保留 ≤3 份、≤256 MiB，至少保留最新 1 份"),
            "{out2}"
        );
        assert!(
            out2.contains(&format!("{} — 2 份 / 30 B", proj_a.display())),
            "{out2}"
        );

        // 3) 自定义 [logging] 阈值：JSON 上限与文本说明随之变化
        let cfg_custom = cfgdir.join("custom.toml");
        std::fs::write(
            &cfg_custom,
            "[logging]\ngoal_log_mb=2\ngoal_log_keep=4\nevents_log_mb=3\nevents_log_keep=5\n\
             watchdog_log_mb=0\nwatchdog_log_keep=3\narchive_keep=2\narchive_max_mb=7\nmax_total_mb=6\n",
        )
        .unwrap();
        let g3 = root.join("g-custom-json");
        std::fs::create_dir_all(&g3).unwrap();
        let (out3, err3, ok3) = run_logs_cli(
            &tb,
            &proj_a,
            &g3,
            &st_dir,
            &cfg_custom,
            &["--stats", "--json"],
        );
        assert!(ok3, "自定义配置 --stats --json 失败：{err3}");
        let js3: serde_json::Value = serde_json::from_str(&out3).unwrap();
        assert_eq!(js3["logging"]["goal_log_mb"], 2, "{js3}");
        assert_eq!(js3["logging"]["goal_log_keep"], 4, "{js3}");
        assert_eq!(js3["logging"]["events_log_keep"], 5, "{js3}");
        assert_eq!(js3["logging"]["watchdog_log_mb"], 0, "{js3}");
        assert_eq!(js3["goal_log"]["limit_bytes"], 2097152, "{js3}");
        assert_eq!(js3["goal_log"]["keep"], 4, "{js3}");
        assert_eq!(js3["watchdog_log"]["limit_bytes"], 0, "{js3}");
        assert_eq!(js3["events_log"]["limit_bytes"], 3145728, "{js3}");
        assert_eq!(js3["max_total_bytes"], 6291456, "{js3}");
        assert_eq!(js3["archive"]["archive_max_bytes"], 7340032, "{js3}");
        let g4 = root.join("g-custom-text");
        std::fs::create_dir_all(&g4).unwrap();
        let (out4, err4, ok4) = run_logs_cli(&tb, &proj_a, &g4, &st_dir, &cfg_custom, &["--stats"]);
        assert!(ok4, "自定义配置 --stats 失败：{err4}");
        assert!(out4.contains("轮转 2 MiB × 4 份"), "{out4}");
        assert!(out4.contains("不按大小轮转（保留 3 份）"), "{out4}");
        assert!(out4.contains("≤2 份、≤7 MiB"), "{out4}");
        assert!(out4.contains("6.0 MiB（未超限）"), "{out4}");

        // 4) --all：registry 登记的第二个项目也计入归档统计
        let reg = crate::store::Registry {
            sessions: vec![crate::store::SessionRec {
                session: "va-b-1".into(),
                dir: proj_b.to_string_lossy().to_string(),
                launcher: "cc".into(),
                command: "claude".into(),
                args: vec![],
                mode: "auto".into(),
                created_at: 100,
                last_activity: String::new(),
                last_attached_at: 0,
                active_secs: 0,
                last_sample_at: 0,
                last_state: String::new(),
            }],
        };
        std::fs::write(
            st_dir.join("sessions.json"),
            serde_json::to_string(&reg).unwrap(),
        )
        .unwrap();
        let g5 = root.join("g-all");
        std::fs::create_dir_all(&g5).unwrap();
        let (out5, err5, ok5) = run_logs_cli(
            &tb,
            &proj_a,
            &g5,
            &st_dir,
            &cfg,
            &["--stats", "--all", "--json"],
        );
        assert!(ok5, "logs --stats --all --json 失败：{err5}");
        let js5: serde_json::Value = serde_json::from_str(&out5).unwrap();
        assert_eq!(js5["archive"]["dirs"], 2, "应汇总两个项目的归档目录：{js5}");
        assert_eq!(js5["archive"]["files"], 3, "{js5}");
        assert_eq!(js5["archive"]["bytes"], 60, "{js5}");
        let projs = js5["archive"]["projects"].as_array().unwrap();
        assert_eq!(projs.len(), 2, "{js5}");
        assert_eq!(projs[0]["files"], 2, "{js5}");
        assert_eq!(projs[0]["bytes"], 30, "{js5}");
        assert_eq!(projs[1]["files"], 1, "{js5}");
        assert_eq!(projs[1]["bytes"], 30, "{js5}");
        let g6 = root.join("g-all-text");
        std::fs::create_dir_all(&g6).unwrap();
        let (out6, err6, ok6) =
            run_logs_cli(&tb, &proj_a, &g6, &st_dir, &cfg, &["--stats", "--all"]);
        assert!(ok6, "logs --stats --all 失败：{err6}");
        assert!(out6.contains("全部项目（2 个）"), "{out6}");
        assert!(out6.contains(" — 1 份 / 30 B"), "{out6}");
        assert!(out6.contains(" — 2 份 / 30 B"), "{out6}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 子进程 `logs --prune [--all]`：按 archive_keep 与 archive_max_mb 清理最旧归档，
    /// 打印释放量、写 archive prune 事件、重复执行提示无需清理、`--json` 字段完整。
    #[test]
    fn logs_prune_e2e_keep_size_all_and_event() {
        let root = std::env::temp_dir().join(format!("vg-logs-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj_a = root.join("proj-a");
        let proj_b = root.join("proj-b");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        for d in [&proj_a, &proj_b, &st_dir, &cfgdir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let set_mtime = |p: &Path, secs: u64| {
            let f = std::fs::File::options().write(true).open(p).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
                .unwrap();
        };
        let ad_a = proj_a.join(".vibe-anchor/goal/sessions/s1/archive");
        std::fs::create_dir_all(&ad_a).unwrap();
        std::fs::write(
            proj_a.join(".vibe-anchor/goal/sessions/s1/state.json"),
            "{}",
        )
        .unwrap();
        let seed = |ad: &Path, prefix: &str, sizes: &[(u64, usize)]| {
            for (secs, bytes) in sizes {
                let p = ad.join(format!("{prefix}-{secs}.bin"));
                std::fs::write(&p, vec![b'x'; *bytes]).unwrap();
                set_mtime(&p, *secs);
            }
        };
        let cfg = cfgdir.join("config.toml");
        std::fs::write(&cfg, "[logging]\narchive_keep=1\narchive_max_mb=1\n").unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");

        // 1) 份数触发：5 份各 10B、keep=1 → 删最旧 4 份（mtime 1..4），只留最新一份
        seed(&ad_a, "old", &[(1, 10), (2, 10), (3, 10), (4, 10), (5, 10)]);
        let g1 = root.join("g1");
        std::fs::create_dir_all(&g1).unwrap();
        let (out1, err1, ok1) = run_logs_cli(&tb, &proj_a, &g1, &st_dir, &cfg, &["--prune"]);
        assert!(ok1, "logs --prune 失败：{err1}");
        let lines: Vec<&str> = out1.lines().collect();
        assert_eq!(
            lines[0],
            "已清理归档：删除 4 份 / 40 B；保留 1 份 / 10 B（每目录 ≤1 份、≤1 MiB，至少保留最新 1 份）",
            "{out1}"
        );
        assert_eq!(
            lines[1],
            format!("  {} — 删除 4 份 / 40 B", proj_a.display()),
            "{out1}"
        );
        assert!(ad_a.join("old-5.bin").exists(), "最新一份应保留");
        assert!(!ad_a.join("old-1.bin").exists() && !ad_a.join("old-4.bin").exists());
        let entries = goal_log_entries(&g1.join("goal.log"));
        let prune_ev: Vec<&serde_json::Value> = entries
            .iter()
            .filter(|v| log_str(v, "event") == "archive" && log_str(v, "op") == "prune")
            .collect();
        assert_eq!(
            prune_ev.len(),
            1,
            "应写入一条 archive prune 事件：{entries:?}"
        );
        let v = prune_ev[0];
        assert!(
            same_dir(log_str(v, "dir"), &proj_a.to_string_lossy()),
            "{v}"
        );
        assert_eq!(v.get("removed").and_then(|x| x.as_u64()), Some(4), "{v}");
        assert_eq!(
            v.get("removed_bytes").and_then(|x| x.as_u64()),
            Some(40),
            "{v}"
        );
        assert_eq!(v.get("keep").and_then(|x| x.as_u64()), Some(1), "{v}");
        assert_eq!(
            v.get("max_bytes").and_then(|x| x.as_u64()),
            Some(1048576),
            "{v}"
        );
        assert!(
            log_str(v, "detail").contains("prune 清理旧归档 4 份 / 40 B"),
            "{v}"
        );

        // 2) 再次 --prune：已达标 → 打印无需清理，不再写 archive prune 事件
        let (out2, err2, ok2) = run_logs_cli(&tb, &proj_a, &g1, &st_dir, &cfg, &["--prune"]);
        assert!(ok2, "二次 --prune 失败：{err2}");
        assert!(
            out2.starts_with("已清理归档：无需清理（删除 0 份；保留 1 份 / 10 B）"),
            "{out2}"
        );
        let prune_cnt2 = goal_log_entries(&g1.join("goal.log"))
            .into_iter()
            .filter(|v| log_str(v, "event") == "archive" && log_str(v, "op") == "prune")
            .count();
        assert_eq!(prune_cnt2, 1, "无需清理时不应再写 prune 事件");

        // 3) 大小触发 + --json：5 份 × 300KiB、keep=0、max=1MiB → 删最旧 2 份 / 600KiB
        let ad_size = proj_a.join(".vibe-anchor/goal/sessions/s3/archive");
        std::fs::create_dir_all(&ad_size).unwrap();
        let kib300 = 300 * 1024usize;
        seed(
            &ad_size,
            "big",
            &[
                (1, kib300),
                (2, kib300),
                (3, kib300),
                (4, kib300),
                (5, kib300),
            ],
        );
        let cfg_size = cfgdir.join("size.toml");
        std::fs::write(&cfg_size, "[logging]\narchive_keep=0\narchive_max_mb=1\n").unwrap();
        let g3 = root.join("g3");
        std::fs::create_dir_all(&g3).unwrap();
        let (out3, err3, ok3) = run_logs_cli(
            &tb,
            &proj_a,
            &g3,
            &st_dir,
            &cfg_size,
            &["--prune", "--json"],
        );
        assert!(ok3, "大小触发 --prune --json 失败：{err3}");
        let js3: serde_json::Value = serde_json::from_str(&out3).unwrap();
        assert_eq!(js3["files_removed"], 2, "{js3}");
        assert_eq!(js3["bytes_removed"], (2 * kib300) as u64, "{js3}");
        // 保留数含 s1 的 1 份 10B：3×300KiB + 10B
        assert_eq!(js3["files_kept"], 4, "{js3}");
        assert_eq!(js3["bytes_kept"], (3 * kib300) as u64 + 10, "{js3}");
        assert_eq!(js3["archive_keep"], 0, "{js3}");
        assert_eq!(js3["archive_max_mb"], 1, "{js3}");
        assert_eq!(js3["projects"][0]["files_removed"], 2, "{js3}");
        assert_eq!(
            js3["projects"][0]["bytes_removed"],
            (2 * kib300) as u64,
            "{js3}"
        );
        assert!(!ad_size.join("big-1.bin").exists() && !ad_size.join("big-2.bin").exists());
        assert!(ad_size.join("big-3.bin").exists() && ad_size.join("big-5.bin").exists());
        // 同样的份数触发场景用 --json 再验证一次（独立目录）
        let ad_json = proj_a.join(".vibe-anchor/goal/sessions/s4/archive");
        std::fs::create_dir_all(&ad_json).unwrap();
        seed(
            &ad_json,
            "j",
            &[(1, 10), (2, 10), (3, 10), (4, 10), (5, 10)],
        );
        let g4 = root.join("g4");
        std::fs::create_dir_all(&g4).unwrap();
        let (out4, err4, ok4) =
            run_logs_cli(&tb, &proj_a, &g4, &st_dir, &cfg, &["--prune", "--json"]);
        assert!(ok4, "--prune --json 失败：{err4}");
        let js4: serde_json::Value = serde_json::from_str(&out4).unwrap();
        // 本次清 s4 的 4 份（40B）与 s3 因 keep=1 多出的 2 份（600KiB）
        assert_eq!(js4["files_removed"], 6, "{js4}");
        assert_eq!(js4["bytes_removed"], 40 + (2 * kib300) as u64, "{js4}");
        // 保留：s1 1 份 10B + s3 1 份 300KiB + s4 1 份 10B
        assert_eq!(js4["files_kept"], 3, "{js4}");
        assert_eq!(js4["bytes_kept"], kib300 as u64 + 20, "{js4}");
        assert_eq!(js4["projects"][0]["files_removed"], 6, "{js4}");
        assert_eq!(
            js4["projects"][0]["bytes_removed"],
            40 + (2 * kib300) as u64,
            "{js4}"
        );

        // 4) --all：登记在 registry 的项目 B 也一起清理；不带 --all 时不动项目 B
        let ad_b = proj_b.join(".vibe-anchor/goal/sessions/s2/archive");
        std::fs::create_dir_all(&ad_b).unwrap();
        seed(&ad_b, "b", &[(1, 10), (2, 10), (3, 10)]);
        let reg = crate::store::Registry {
            sessions: vec![crate::store::SessionRec {
                session: "va-b-1".into(),
                dir: proj_b.to_string_lossy().to_string(),
                launcher: "cc".into(),
                command: "claude".into(),
                args: vec![],
                mode: "auto".into(),
                created_at: 100,
                last_activity: String::new(),
                last_attached_at: 0,
                active_secs: 0,
                last_sample_at: 0,
                last_state: String::new(),
            }],
        };
        std::fs::write(
            st_dir.join("sessions.json"),
            serde_json::to_string(&reg).unwrap(),
        )
        .unwrap();
        // 不带 --all：只清当前项目（已全部达标，无事可做），B 不动
        let g5 = root.join("g5");
        std::fs::create_dir_all(&g5).unwrap();
        let (_, err5, ok5) = run_logs_cli(&tb, &proj_a, &g5, &st_dir, &cfg, &["--prune", "--json"]);
        assert!(ok5, "默认 --prune 失败：{err5}");
        assert!(ad_b.join("b-1.bin").exists(), "不带 --all 时不应清理项目 B");
        // 带 --all：项目 B 的 3 份被清到 1 份（删 2 份 / 20B）
        let g6 = root.join("g6");
        std::fs::create_dir_all(&g6).unwrap();
        let (out6, err6, ok6) = run_logs_cli(
            &tb,
            &proj_a,
            &g6,
            &st_dir,
            &cfg,
            &["--prune", "--all", "--json"],
        );
        assert!(ok6, "--prune --all --json 失败：{err6}");
        let js6: serde_json::Value = serde_json::from_str(&out6).unwrap();
        assert_eq!(js6["files_removed"], 2, "{js6}");
        assert_eq!(js6["bytes_removed"], 20, "{js6}");
        assert_eq!(js6["projects"].as_array().unwrap().len(), 1, "{js6}");
        assert!(
            same_dir(
                log_str(&js6["projects"][0], "dir"),
                &proj_b.to_string_lossy()
            ),
            "{js6}"
        );
        assert!(ad_b.join("b-3.bin").exists() && !ad_b.join("b-1.bin").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 子进程 goal.log 小阈值轮转：goal_log_mb=1、keep=2，连续三次写入越过 1MiB 阈值，
    /// 验证 `.1`/`.2` 滚动、超出份数删最旧（初始填充标记 `a` 最终消失）。
    #[test]
    fn logs_rotation_e2e_goal_log_small_threshold() {
        let root = std::env::temp_dir().join(format!("vg-rot-goal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        let gstate = root.join("gstate");
        for d in [&proj, &st_dir, &cfgdir, &gstate] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::create_dir_all(proj.join(".vibe-anchor/goal/sessions/s1")).unwrap();
        std::fs::write(proj.join(".vibe-anchor/goal/sessions/s1/state.json"), "{}").unwrap();
        let cfg = cfgdir.join("config.toml");
        std::fs::write(
            &cfg,
            "[logging]\ngoal_log_mb=1\ngoal_log_keep=2\nmax_total_mb=0\n",
        )
        .unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let mib = 1024 * 1024usize;
        let pad = |b: u8| -> Vec<u8> { vec![b; mib] };
        let append = |name: &str, bytes: &[u8]| {
            use std::io::Write as _;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(gstate.join(name))
                .unwrap();
            f.write_all(bytes).unwrap();
        };
        let read = |p: &Path| std::fs::read(p).unwrap_or_default();
        let contains = |bytes: &[u8], needle: &str| {
            bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        };

        // 初始主文件 = 1MiB 全 'a'
        std::fs::write(gstate.join("goal.log"), pad(b'a')).unwrap();
        // 第 1 次：--stats --json，写入 cmd 行前触发轮转（len ≥ 1MiB）→ .1 = 全 a
        let (_, err1, ok1) =
            run_logs_cli(&tb, &proj, &gstate, &st_dir, &cfg, &["--stats", "--json"]);
        assert!(ok1, "第 1 次调用失败：{err1}");
        assert_eq!(
            read(&gstate.join("goal.log.1")),
            pad(b'a'),
            ".1 应为 1MiB 全 a"
        );
        let main1 = read(&gstate.join("goal.log"));
        assert!(contains(&main1, "\"event\":\"cmd\""), "新主文件应含 cmd 行");
        assert!(main1.len() < mib);

        // 第 2 次前：主文件追加 1MiB 全 'b'（凑满阈值），再调用 → .2 = 全 a，.1 = 旧 cmd 行 + 全 b
        append("goal.log", &pad(b'b'));
        let main1_len = main1.len();
        let (_, err2, ok2) =
            run_logs_cli(&tb, &proj, &gstate, &st_dir, &cfg, &["--stats", "--json"]);
        assert!(ok2, "第 2 次调用失败：{err2}");
        assert_eq!(
            read(&gstate.join("goal.log.2")),
            pad(b'a'),
            ".2 应为最旧的全 a"
        );
        let f1 = read(&gstate.join("goal.log.1"));
        assert_eq!(
            f1.len(),
            main1_len + mib,
            ".1 应含第 1 次主文件 + 全 b 填充"
        );
        assert!(contains(&f1, "\"event\":\"cmd\""));
        assert!(f1[main1_len..].iter().all(|x| *x == b'b'));
        let main2 = read(&gstate.join("goal.log"));
        assert!(
            contains(&main2, "\"event\":\"cmd\""),
            "第 2 次主文件应含 cmd 行"
        );

        // 第 3 次前：主文件追加 1MiB 全 'c'，再调用 → 超出 keep=2：删最旧（全 a），
        // .2 = 第 1 次主文件 + 全 b，.1 = 第 2 次主文件 + 全 c，无 .3
        append("goal.log", &pad(b'c'));
        let main2_len = main2.len();
        let (_, err3, ok3) =
            run_logs_cli(&tb, &proj, &gstate, &st_dir, &cfg, &["--stats", "--json"]);
        assert!(ok3, "第 3 次调用失败：{err3}");
        assert!(
            !gstate.join("goal.log.3").exists(),
            "超出 keep=2 不应出现 .3"
        );
        assert_eq!(
            read(&gstate.join("goal.log.2")),
            f1,
            ".2 应是最旧未删的全 b 分片"
        );
        let f1b = read(&gstate.join("goal.log.1"));
        assert_eq!(
            f1b.len(),
            main2_len + mib,
            ".1 应含第 2 次主文件 + 全 c 填充"
        );
        assert!(contains(&f1b, "\"event\":\"cmd\""));
        assert!(f1b[main2_len..].iter().all(|x| *x == b'c'));
        let main3 = read(&gstate.join("goal.log"));
        assert!(
            contains(&main3, "\"event\":\"cmd\""),
            "第 3 次主文件应含 cmd 行"
        );
        assert!(main3.len() < mib);

        // 第 4 次：主文件未满 1MiB 不再轮转，--stats --json 如实反映 .2/.1/主文件与上限
        let (out4, err4, ok4) =
            run_logs_cli(&tb, &proj, &gstate, &st_dir, &cfg, &["--stats", "--json"]);
        assert!(ok4, "第 4 次调用失败：{err4}");
        let js: serde_json::Value = serde_json::from_str(&out4).unwrap();
        assert_eq!(js["logging"]["goal_log_mb"], 1, "{js}");
        assert_eq!(js["logging"]["goal_log_keep"], 2, "{js}");
        assert_eq!(js["goal_log"]["limit_bytes"], mib, "{js}");
        assert_eq!(js["goal_log"]["keep"], 2, "{js}");
        let files = js["goal_log"]["files"].as_array().unwrap();
        let names: Vec<&str> = files
            .iter()
            .map(|f| {
                Path::new(f["path"].as_str().unwrap())
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
            })
            .collect();
        assert_eq!(
            names,
            vec!["goal.log.2", "goal.log.1", "goal.log"],
            "分片应按最旧→新列出：{js}"
        );
        assert!(!gstate.join("goal.log.3").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 子进程 max_total_mb 总上限：goal.log 与 goal-watchdog.log 跨家族统计，
    /// 超限时按编号最旧、同编号按路径删备份分片，主文件保留。
    #[test]
    fn logs_rotation_e2e_total_cap_cross_family() {
        let root = std::env::temp_dir().join(format!("vg-rot-total-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        let gstate = root.join("gstate");
        for d in [&proj, &st_dir, &cfgdir, &gstate] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::create_dir_all(proj.join(".vibe-anchor/goal/sessions/s1")).unwrap();
        std::fs::write(proj.join(".vibe-anchor/goal/sessions/s1/state.json"), "{}").unwrap();
        let cfg = cfgdir.join("config.toml");
        std::fs::write(
            &cfg,
            "[logging]\ngoal_log_mb=1\ngoal_log_keep=2\nwatchdog_log_mb=1\nwatchdog_log_keep=2\nmax_total_mb=1\n",
        )
        .unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let mib = 1024 * 1024usize;
        let wd_kib = 200 * 1024usize;
        // goal.log 1MiB（写入时会滚为 goal.log.1）；watchdog 主 200KiB + .1 300KiB
        std::fs::write(gstate.join("goal.log"), vec![b'a'; mib]).unwrap();
        std::fs::write(gstate.join("goal-watchdog.log"), vec![b'w'; wd_kib]).unwrap();
        std::fs::write(gstate.join("goal-watchdog.log.1"), vec![b'x'; 300 * 1024]).unwrap();
        let (out, err, ok) =
            run_logs_cli(&tb, &proj, &gstate, &st_dir, &cfg, &["--stats", "--json"]);
        assert!(ok, "调用失败：{err}");
        let js: serde_json::Value = serde_json::from_str(&out).unwrap();
        // 写入 cmd 行时：goal.log 滚为 goal.log.1（1MiB），总量 > 1MiB → 先删同号最旧的
        // goal-watchdog.log.1（300KiB，仍超）再删 goal.log.1（1MiB，达标）
        assert!(
            !gstate.join("goal.log.1").exists(),
            "goal.log.1 应因总上限被删：{js}"
        );
        assert!(
            !gstate.join("goal-watchdog.log.1").exists(),
            "goal-watchdog.log.1 应因总上限被删：{js}"
        );
        assert!(
            gstate.join("goal.log").is_file(),
            "goal.log 主文件必须保留（受单文件轮转约束）"
        );
        assert_eq!(
            std::fs::metadata(gstate.join("goal-watchdog.log"))
                .unwrap()
                .len(),
            wd_kib as u64
        );
        assert!(js["max_total_bytes"].as_u64().unwrap() > 0);
        // 再跑一次：确认只剩主文件，合计约 200KiB + 本次 cmd 行
        let (out2, err2, ok2) =
            run_logs_cli(&tb, &proj, &gstate, &st_dir, &cfg, &["--stats", "--json"]);
        assert!(ok2, "二次调用失败：{err2}");
        let js2: serde_json::Value = serde_json::from_str(&out2).unwrap();
        assert_eq!(
            js2["goal_log"]["files"].as_array().unwrap().len(),
            1,
            "goal.log 只剩主文件：{js2}"
        );
        assert_eq!(js2["watchdog_log"]["total_bytes"], wd_kib as u64, "{js2}");
        let total = js2["total_bytes"].as_u64().unwrap();
        assert!(
            total > wd_kib as u64 && total < mib as u64 + wd_kib as u64,
            "合计应约 200KiB + 少量 cmd 行：{js2}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 子进程 goal-watchdog.log 小阈值轮转：watchdog_log_mb=1、keep=2；每次调用前重置
    /// state 避开同 digest 去重，三次 nudge 越过阈值后 `.1`/`.2` 滚动且最旧分片被删。
    #[test]
    fn logs_rotation_e2e_goal_watchdog_small_threshold() {
        let root = std::env::temp_dir().join(format!("vg-rot-wd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let bin = root.join("bin");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        let gstate = root.join("gstate");
        for d in [&proj, &bin, &st_dir, &cfgdir, &gstate] {
            std::fs::create_dir_all(d).unwrap();
        }
        let dstr = proj.to_string_lossy().to_string();
        let bin_s = bin.to_string_lossy().to_string();
        let cfg = cfgdir.join("config.toml");
        std::fs::write(
            &cfg,
            "[logging]\nwatchdog_log_mb=1\nwatchdog_log_keep=2\nmax_total_mb=0\n",
        )
        .unwrap();
        let panes = root.join("panes.txt");
        std::fs::write(
            &panes,
            format!(
                "va-a-1\tw1\t%1\t0\t1700000000\t1700000000\t0\tnone\t0\tbash\t{d}\t80\t24\t{d}\tcc\tclaude\tauto\t\t1700000000\t1700000000\n",
                d = dstr
            ),
        )
        .unwrap();
        let shim = format!(
            "#!/bin/sh\ncase \"$*\" in\n *list-panes*) cat \"{p}\"; exit 0;;\n\
             *capture-pane*) printf '❯ \\n'; exit 0;;\n\
             *display-message*) printf '0\\n'; exit 0;;\nesac\nexit 0\n",
            p = panes.display()
        );
        std::fs::write(bin.join("tmux"), shim).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perm = std::fs::metadata(bin.join("tmux")).unwrap().permissions();
            perm.set_mode(0o755);
            std::fs::set_permissions(bin.join("tmux"), perm).unwrap();
        }
        let mut st = state_with(task_with_criteria(1, 1));
        st.goal_id = "g-w".into();
        st.lifecycle = L_PURSUING.into();
        st.stop_hook_driver = true;
        st.bound_tmux_session = "va-a-1".into();
        st.transcript_path = String::new();
        st.context_tokens = 0;
        let reg = crate::store::Registry {
            sessions: vec![crate::store::SessionRec {
                session: "va-a-1".into(),
                dir: dstr.clone(),
                launcher: "cc".into(),
                command: "claude".into(),
                args: vec![],
                mode: "auto".into(),
                created_at: 100,
                last_activity: String::new(),
                last_attached_at: 0,
                active_secs: 0,
                last_sample_at: 0,
                last_state: String::new(),
            }],
        };
        std::fs::write(
            st_dir.join("sessions.json"),
            serde_json::to_string(&reg).unwrap(),
        )
        .unwrap();
        let run_wd = || -> serde_json::Value {
            // 每次重置 state，避免同 digest 在 DELIVERY_DEDUP_SECS 内被判 deduped
            save_state_for(&proj, "aaaa-1111", &st).unwrap();
            let out = std::process::Command::new(
                cli_binary_near(&std::env::current_exe().unwrap()).expect("应能找到 vibe-goal"),
            )
            .args(["watchdog", "--dir", &dstr, "--auto", "--stall-secs", "600"])
            .current_dir(&proj)
            .env("VIBE_ANCHOR_STATE_DIR", &st_dir)
            .env("VIBE_GOAL_STATE_DIR", &gstate)
            .env("VIBE_ANCHOR_CONFIG", &cfg)
            .env(
                "PATH",
                format!("{bin_s}:{}", std::env::var("PATH").unwrap_or_default()),
            )
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("VIBE_ANCHOR_SESSION")
            .env_remove("VIBE_ANCHOR_DIR")
            .output()
            .unwrap();
            assert!(
                out.status.success(),
                "watchdog 子进程失败：\nstdout={}\nstderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap()
        };
        let mib = 1024 * 1024usize;
        let read = |name: &str| std::fs::read(gstate.join(name)).unwrap_or_default();
        let contains = |bytes: &[u8], needle: &str| {
            bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        };
        // 初始主文件 1MiB 全 'w'
        std::fs::write(gstate.join("goal-watchdog.log"), vec![b'w'; mib]).unwrap();
        // 第 1 次 → 轮转：.1 = 全 w，主文件 = 第 1 次 nudge 行
        let r1 = run_wd();
        assert_eq!(r1[0]["action"], "nudged", "{r1}");
        assert_eq!(read("goal-watchdog.log.1"), vec![b'w'; mib], ".1 应为全 w");
        let main1 = read("goal-watchdog.log");
        assert!(contains(&main1, "va-a-1 nudged T1"), "主文件应含 nudge 行");
        assert!(main1.len() < mib);
        // 第 2 次：主文件追加 1MiB 'B' → .2 = 全 w，.1 = 第 1 次行 + 全 B
        {
            use std::io::Write as _;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(gstate.join("goal-watchdog.log"))
                .unwrap();
            f.write_all(&vec![b'B'; mib]).unwrap();
        }
        let r2 = run_wd();
        assert_eq!(r2[0]["action"], "nudged", "{r2}");
        assert_eq!(
            read("goal-watchdog.log.2"),
            vec![b'w'; mib],
            ".2 应为最旧的全 w"
        );
        let w1 = read("goal-watchdog.log.1");
        assert_eq!(w1.len(), main1.len() + mib, ".1 应为第 1 次行 + 全 B");
        assert!(contains(&w1, "va-a-1 nudged T1"));
        assert!(w1[main1.len()..].iter().all(|x| *x == b'B'));
        let main2 = read("goal-watchdog.log");
        assert!(
            contains(&main2, "va-a-1 nudged T1"),
            "第 2 次主文件应含 nudge 行"
        );
        // 第 3 次：主文件追加 1MiB 'C' → 超出 keep=2，删最旧（全 w），.2 = 第 1 次行+B，.1 = 第 2 次行+C
        {
            use std::io::Write as _;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(gstate.join("goal-watchdog.log"))
                .unwrap();
            f.write_all(&vec![b'C'; mib]).unwrap();
        }
        let r3 = run_wd();
        assert_eq!(r3[0]["action"], "nudged", "{r3}");
        assert!(!gstate.join("goal-watchdog.log.3").exists(), "不应出现 .3");
        assert_eq!(
            read("goal-watchdog.log.2"),
            w1,
            ".2 应是最旧未删的 .1（第 1 次行 + 全 B）"
        );
        let w2 = read("goal-watchdog.log.1");
        assert_eq!(w2.len(), main2.len() + mib, ".1 应为第 2 次行 + 全 C");
        assert!(contains(&w2, "va-a-1 nudged T1"));
        assert!(w2[main2.len()..].iter().all(|x| *x == b'C'));
        let main3 = read("goal-watchdog.log");
        assert!(
            contains(&main3, "va-a-1 nudged T1"),
            "第 3 次主文件应含 nudge 行"
        );
        assert!(main3.len() < mib);
        // 全 w 的最旧分片已被删除
        let all_bytes = [
            read("goal-watchdog.log.2"),
            read("goal-watchdog.log.1"),
            main3,
        ];
        assert!(
            !all_bytes
                .iter()
                .any(|b| b.len() == mib && b.iter().all(|x| *x == b'w')),
            "最旧的全 w 分片应已被删除"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 子进程 events.log 小阈值轮转：events_log_mb=1、keep=2；human-detach 写
    /// goal.human-detach 事件时按配置滚动 events.log.1/.2，超出份数删最旧。
    #[test]
    fn logs_rotation_e2e_events_small_threshold() {
        let root = std::env::temp_dir().join(format!("vg-rot-events-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proj = root.join("proj");
        let st_dir = root.join("state");
        let cfgdir = root.join("cfg");
        let gstate = root.join("gstate");
        for d in [&proj, &st_dir, &cfgdir, &gstate] {
            std::fs::create_dir_all(d).unwrap();
        }
        let cfg = cfgdir.join("config.toml");
        std::fs::write(
            &cfg,
            "[logging]\nevents_log_mb=1\nevents_log_keep=2\nmax_total_mb=0\n",
        )
        .unwrap();
        let mut st = state_with(task_with_criteria(1, 1));
        st.goal_id = "g-ev".into();
        st.session_id = "s1".into();
        st.lifecycle = L_PURSUING.into();
        st.paused_by = String::new();
        save_state_for(&proj, "s1", &st).unwrap();
        let exe = std::env::current_exe().unwrap();
        let tb = cli_binary_near(&exe).expect("应能找到 target/<profile>/vibe-goal");
        let run_hd = || {
            let out = std::process::Command::new(&tb)
                .args([
                    "human-detach",
                    "--dir",
                    &proj.to_string_lossy(),
                    "--session-id",
                    "s1",
                ])
                .current_dir(&proj)
                .env("VIBE_ANCHOR_STATE_DIR", &st_dir)
                .env("VIBE_GOAL_STATE_DIR", &gstate)
                .env("VIBE_ANCHOR_CONFIG", &cfg)
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .env_remove("VIBE_ANCHOR_SESSION")
                .env_remove("VIBE_ANCHOR_DIR")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "human-detach 子进程失败：\nstdout={}\nstderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        };
        let mib = 1024 * 1024usize;
        let read = |name: &str| std::fs::read(st_dir.join(name)).unwrap_or_default();
        let contains = |bytes: &[u8], needle: &str| {
            bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        };
        let append = |bytes: &[u8]| {
            use std::io::Write as _;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(st_dir.join("events.log"))
                .unwrap();
            f.write_all(bytes).unwrap();
        };
        // 初始 events.log 1MiB 全 'e'
        std::fs::write(st_dir.join("events.log"), vec![b'e'; mib]).unwrap();
        // 第 1 次 → 写 goal.human-detach 前先轮转：.1 = 全 e，主文件 = 新事件行
        run_hd();
        assert_eq!(read("events.log.1"), vec![b'e'; mib], ".1 应为全 e");
        let main1 = read("events.log");
        assert!(
            contains(&main1, "\"event\":\"goal.human-detach\""),
            "主文件应含 goal.human-detach 事件：{}",
            String::from_utf8_lossy(&main1)
        );
        assert!(contains(&main1, "\"session\":\"s1\""));
        assert!(contains(&main1, "\"session_id\":\"s1\""));
        assert!(contains(&main1, "\"detail\":\"human-detach hook dir="));
        assert!(main1.len() < mib);
        // 第 2 次：追加 1MiB 'E' → .2 = 全 e，.1 = 第 1 次主文件 + 全 E
        append(&vec![b'E'; mib]);
        run_hd();
        assert_eq!(read("events.log.2"), vec![b'e'; mib], ".2 应为最旧的全 e");
        let e1 = read("events.log.1");
        assert_eq!(e1.len(), main1.len() + mib, ".1 应为第 1 次主文件 + 全 E");
        assert!(contains(&e1, "\"event\":\"goal.human-detach\""));
        assert!(e1[main1.len()..].iter().all(|x| *x == b'E'));
        let main2 = read("events.log");
        assert!(contains(&main2, "\"event\":\"goal.human-detach\""));
        // 第 3 次：追加 1MiB 'F' → 超出 keep=2，删最旧（全 e），.2 = 第 1 次主文件+E，.1 = 第 2 次主文件+F
        append(&vec![b'F'; mib]);
        run_hd();
        assert!(!st_dir.join("events.log.3").exists(), "不应出现 .3");
        assert_eq!(
            read("events.log.2"),
            e1,
            ".2 应是最旧未删的 .1（第 1 次主文件 + 全 E）"
        );
        let e2 = read("events.log.1");
        assert_eq!(e2.len(), main2.len() + mib, ".1 应为第 2 次主文件 + 全 F");
        assert!(contains(&e2, "\"event\":\"goal.human-detach\""));
        assert!(e2[main2.len()..].iter().all(|x| *x == b'F'));
        let main3 = read("events.log");
        assert!(contains(&main3, "\"event\":\"goal.human-detach\""));
        assert!(main3.len() < mib);
        let all_bytes = [read("events.log.2"), read("events.log.1"), main3];
        assert!(
            !all_bytes
                .iter()
                .any(|b| b.len() == mib && b.iter().all(|x| *x == b'e')),
            "最旧的全 e 分片应已被删除"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn help_text_mentions_logs_and_logging_config() {
        let h = help_text();
        for needle in [
            "logs [--tail N]",
            "--outcome O",
            "--grep K",
            "--since T",
            "--until T",
            "--events",
            "--summary",
            "--watchdog",
            "--stats",
            "--prune",
            "goal.log",
            "goal-watchdog.log",
            "events.log",
            "[logging]",
            "goal_log_mb=10",
            "goal_log_keep=3",
            "events_log_mb=10",
            "events_log_keep=3",
            "watchdog_log_mb=10",
            "watchdog_log_keep=3",
            "archive_keep=3",
            "archive_max_mb=256",
            "max_total_mb=80",
            "config.toml",
        ] {
            assert!(h.contains(needle), "help 缺少 `{needle}`");
        }
        for needle in [
            "logs [--tail N]",
            "--outcome O",
            "--grep K",
            "--since T",
            "--until T",
            "--events",
            "--summary",
        ] {
            assert!(
                SLASH_COMMAND.contains(needle),
                "斜线命令提示缺少 `{needle}`"
            );
        }
    }

    #[test]
    fn logs_usage_lists_new_flags() {
        for needle in [
            "--tail N",
            "--all",
            "--event <名称>",
            "--outcome <结果>",
            "--goal <GOAL_ID>",
            "--session <会话>",
            "--cmd <子命令>",
            "--grep <关键词>",
            "--since <时间>",
            "--until <时间>",
            "--events",
            "--watchdog",
            "--summary [--json]",
            "--stats [--json]",
            "--prune [--all]",
            "--dir <路径>",
            "--json",
            "exit=<退出码>",
            "timeout（超时）",
            "goal=<GOAL_ID>",
            "session=<会话>",
            "cursor=<任务>",
        ] {
            assert!(LOGS_USAGE.contains(needle), "LOGS_USAGE 缺少 `{needle}`");
        }
    }
}
