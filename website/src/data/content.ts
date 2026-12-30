import { RELEASES_URL, REPO_URL as GITHUB } from './repo'

export type Lang = 'en' | 'zh'

export type IconName =
  | 'target'
  | 'layers'
  | 'gauge'
  | 'check'
  | 'refresh'
  | 'terminal'
  | 'shield'
  | 'clock'

export interface Item {
  icon: IconName
  title: string
  body: string
  detail?: string
}

export interface Metric {
  value: string
  unit?: string
  label: string
  note: string
}

export interface FaqItem {
  q: string
  a: string
}

export interface Content {
  locale: Lang
  htmlLang: string
  meta: { title: string; description: string }
  nav: { goal: string; limits: string; evidence: string; install: string }
  repoLabel: string
  hero: {
    tagline: string
    headline: string
    sub: string
    badges: string[]
    primaryCta: string
    secondaryCta: string
    reveal: string[]
    termTitle: string
    termLines: { kind: 'cmd' | 'out' | 'tag' | 'ask'; text: string }[]
  }
  goal: {
    kicker: string
    title: string
    intro: string
    items: Item[]
  }
  limits: {
    kicker: string
    title: string
    intro: string
    can: string
    cannot: string
    items: Item[]
  }
  evidence: {
    kicker: string
    title: string
    intro: string
    metrics: Metric[]
    footnote: string
    ledgerTitle: string
    ledgerRows: { gate: string; when: string; effect: string }[]
  }
  install: {
    kicker: string
    title: string
    intro: string
    command: string
    steps: string[]
    docsLink: string
  }
  faq: {
    kicker: string
    title: string
    items: FaqItem[]
  }
  final: { kicker: string; title: string; cta: string }
  footer: { line: string; links: { label: string; href: string }[] }
}

const EN: Content = {
  locale: 'en',
  htmlLang: 'en',
  meta: {
    title: 'vibe-goal — goal-driven autonomous execution for Claude Code',
    description:
      'vibe-goal turns one sentence into a planned, budgeted, evidence-gated work loop inside Claude Code: tasks, phases, validate rounds, Stop-hook continuation and watchdog recovery.',
  },
  nav: { goal: 'Goal', limits: 'What it does', evidence: 'Evidence', install: 'Install' },
  repoLabel: 'GitHub repository',
  hero: {
    tagline: 'Goal-driven autonomous execution for Claude Code',
    headline: 'Give it a goal, get work that can prove itself.',
    sub: 'One sentence becomes a plan, a budget, a task queue with phases and acceptance criteria, and a loop that keeps going after every Stop — until the evidence says it is actually done.',
    badges: ['Rust · MIT licensed', 'No daemon · session-scoped state', 'Linux & macOS binaries'],
    primaryCta: 'Read the quick start',
    secondaryCta: 'Install in one prompt',
    reveal: ['A goal is not a chat log.', 'It is work that proves it is finished.'],
    termTitle: 'vibe-goal · one turn of a real run',
    termLines: [
      { kind: 'cmd', text: '/vibe-goal start --turns 100' },
      { kind: 'out', text: 'goal pursuing · cursor T1 · evidence 0/4 · turns 0/100' },
      { kind: 'ask', text: 'T1 — scaffold: Vite + React + TS' },
      { kind: 'tag', text: 'research ✓ plan ✓ implement ✓ review ✓ verify ✓' },
      { kind: 'cmd', text: 'vibe-goal finish' },
      { kind: 'out', text: 'validate 2/2 rounds · review fresh · achieved → T2' },
    ],
  },
  goal: {
    kicker: 'The goal',
    title: 'Stop losing the thread between turns.',
    intro:
      'A long Claude Code session drifts: context fills up, the budget runs out, work stops halfway, and the only proof of completion is the model saying it is done. vibe-goal turns an intent into a state machine that a session can be held to.',
    items: [
      {
        icon: 'target',
        title: 'Intent becomes a plan',
        body: 'The goal text is parsed into a mission, a plan budget (turns / tokens / minutes) and 3–8 independently acceptable tasks with verifiable criteria.',
        detail: 'vibe-goal plan → task-add → start',
      },
      {
        icon: 'layers',
        title: 'Every task has phases',
        body: 'Tasks carry a methodology — standard, tdd, debug, refactor, review, light — so “done” means research → plan → implement → review → verify, not just a claimed edit.',
        detail: '6 methodologies, per-kind gate strength',
      },
      {
        icon: 'gauge',
        title: 'Budgets are enforced, not suggested',
        body: 'Turns, tokens (including cache reads, deduplicated by message id) and wall-clock minutes are counted and shown every turn; an axis at 100% ends the goal as budget-limited.',
        detail: '0 = unlimited, extend to add more',
      },
    ],
  },
  limits: {
    kicker: 'What it does, and what it refuses',
    title: 'Ambitious about being honest.',
    intro:
      'The engine’s job is to keep a session working and to refuse the shortcuts that look like progress. These are real behaviours taken from the binary’s own command surface.',
    can: 'It does',
    cannot: 'It refuses',
    items: [
      {
        icon: 'check',
        title: 'Evidence gates',
        body: 'Each acceptance criterion needs a note with a real anchor — a file:line, a command, a number from the output. Filler such as “done”, “ok” or “通过” is rejected as too short or perfunctory.',
        detail: 'evidence --criterion N · or inline tags',
      },
      {
        icon: 'terminal',
        title: 'Validate rounds',
        body: 'A task’s validate command must pass consecutive rounds before it closes: 1 for light tasks, 2 for standard, 3 for strict (high risk / fix / security). The first pass is auto-recorded; later criteria still need evidence.',
        detail: 'achieve re-runs validate and rejects on failure',
      },
      {
        icon: 'refresh',
        title: 'Stop-hook continuation',
        body: 'A Stop hook feeds the next instruction back to the model, so the loop survives the end of a turn. The continuation prompt is ~600 characters and only escalates when a stop signal is present.',
        detail: 'compact by default · GOAL_PROMPT=full to expand',
      },
      {
        icon: 'shield',
        title: 'Skip discipline',
        body: 'Strict tasks may skip no phase; standard tasks may not skip review or verify; light tasks may not skip verify. Gate tier comes from kind/risk, not from what is convenient.',
        detail: 'high / fix / security → strict',
      },
      {
        icon: 'clock',
        title: 'Watchdog recovery',
        body: 'If the Stop hook never comes back — dead session, context full, API retrying — a systemd user timer calls watchdog every 2 minutes, rebuilds or rotates the session, and never nudges a session that is retrying the API.',
        detail: '--once --auto --all',
      },
      {
        icon: 'layers',
        title: 'Session isolation',
        body: 'State is keyed per Claude Code session under .vibe-anchor/goal/sessions/<session_id>/ and guarded by a flock. Two sessions in one project never read, write or drive each other’s goal.',
        detail: 'flock + atomic rename, no database',
      },
    ],
  },
  evidence: {
    kicker: 'How well it holds up',
    title: 'The proof is in the repo, not the pitch.',
    intro:
      'Every number below comes from the repository at the commit that published this page. The guards run on every push and pull request, so stale numbers cannot slip through unnoticed.',
    metrics: [
      { value: '113', label: 'unit & integration tests', note: 'cargo test --release --locked, Linux' },
      { value: '5', unit: 'guard tests', label: 'repository hygiene', note: 'docs layout (3) + public hygiene (2)' },
      { value: '2', unit: 'OS', label: 'CI matrix', note: 'fmt, clippy, release build, tests on Linux & macOS' },
      { value: '6', unit: 'methodologies', label: 'phase sequences', note: 'standard · tdd · debug · refactor · review · light' },
      { value: '2', unit: 'min', label: 'watchdog cadence', note: 'systemd user timer, --once --auto --all' },
      { value: '150', unit: 'k', label: 'tokens · rotate threshold', note: 'warning before the context fills · GOAL_ROTATE_CONTEXT_TOKENS overrides' },
    ],
    footnote:
      'Reproduce locally: cargo fmt --all -- --check && cargo clippy --all-targets && cargo test --release --locked.',
    ledgerTitle: 'Gate strength, decided by task kind',
    ledgerRows: [
      { gate: 'strict', when: 'kind=fix/security or risk=high', effect: 'all phases mandatory · 3 consecutive validate rounds' },
      { gate: 'standard', when: 'default feat/medium', effect: 'research→plan→implement→review→verify · 2 rounds' },
      { gate: 'light', when: 'docs / chore / low risk', effect: 'implement→verify · 1 round · review may be skipped' },
    ],
  },
  install: {
    kicker: 'Install',
    title: 'Two ways in. No Rust toolchain for the second.',
    intro:
      'Prebuilt tar.gz bundles for x86_64 and aarch64 Linux and macOS ship with every tagged release, with a SHA256SUMS file that install.sh verifies.',
    command: 'curl -fsSLO {URL}/releases/latest/download/install.sh && VIBE_GOAL_MODE=release bash install.sh',
    steps: [
      'install.sh links the binary into ~/.local/bin/vibe-goal (override with VIBE_GOAL_INSTALL_DIR).',
      'vibe-goal install writes the /vibe-goal slash command plus Stop and SessionStart hooks into ~/.claude/settings.json, idempotently.',
      'It also enables the vibe-goal-watchdog systemd user timer (every 2 minutes).',
    ],
    docsLink: 'Full install options in README',
  },
  faq: {
    kicker: 'Questions',
    title: 'The ones that come up first.',
    items: [
      {
        q: 'Is this a replacement for vibe-anchor?',
        a: 'No. vibe-anchor handles tmux anchoring, attach/detach, the registry and timer; vibe-goal is the goal engine extracted from it. vibe-anchor goal … is a thin subprocess bridge, and both tools share the same .vibe-anchor/goal/ state root.',
      },
      {
        q: 'Does it work with CLIs other than Claude Code?',
        a: 'Hooks are wired for Claude Code today. The isolation model is CLI-agnostic: Codex CLI uses the same Stop/SessionStart payload shape (verified against 0.153.4), Gemini CLI and Qwen Code need response fields translated, OpenCode needs a plugin shim.',
      },
      {
        q: 'What happens when the context fills up?',
        a: 'status and prompts warn at the rotate threshold (150k tokens by default, GOAL_ROTATE_CONTEXT_TOKENS overrides). vibe-goal rotate archives the transcript, writes handoff.md and rebuilds the session with a clean context that starts by reading the handoff.',
      },
      {
        q: 'Can I use it without tmux?',
        a: 'The hooks, plan/task/evidence commands and the watchdog all run without it. tmux is required at runtime for rotate and for the vibe-anchor attach/detach integration.',
      },
    ],
  },
  final: {
    kicker: 'Start here',
    title: 'Pick a goal you would not trust a chat window with.',
    cta: 'Open the repository',
  },
  footer: {
    line: 'MIT licensed · built with Rust · maintained in the open',
    links: [
      { label: 'Repository', href: GITHUB },
      { label: 'Releases', href: RELEASES_URL },
      { label: 'Docs', href: `${GITHUB}/tree/main/docs` },
      { label: 'Issues', href: `${GITHUB}/issues` },
    ],
  },
}

const ZH: Content = {
  locale: 'zh',
  htmlLang: 'zh-CN',
  meta: {
    title: 'vibe-goal — 让 Claude Code 为目标自主执行',
    description:
      'vibe-goal 把一句话变成 Claude Code 里的计划、预算、带阶段的任务队列和证据门禁：每个 Stop 之后继续跑，直到验收标准真的被证据填满。',
  },
  nav: { goal: '目标', limits: '能力边界', evidence: '效果证据', install: '安装' },
  repoLabel: 'GitHub 仓库',
  hero: {
    tagline: 'Claude Code 的目标驱动自主执行',
    headline: '给一个目标，拿回能自证的成果。',
    sub: '一句话会被拆成计划、预算、任务队列和验收标准；每次 Stop 之后它都继续跑，直到证据说这件事真的做完了。',
    badges: ['Rust 编写 · MIT 许可', '无守护进程 · 状态按会话隔离', 'Linux / macOS 预编译包'],
    primaryCta: '查看快速开始',
    secondaryCta: '一段话完成安装',
    reveal: ['目标不是一段聊天记录。', '而是能自证「它做完了」的活儿。'],
    termTitle: 'vibe-goal · 一次真实运行中的一轮',
    termLines: [
      { kind: 'cmd', text: '/vibe-goal start --turns 100' },
      { kind: 'out', text: 'goal pursuing · cursor T1 · evidence 0/4 · turns 0/100' },
      { kind: 'ask', text: 'T1 — 脚手架：Vite + React + TS' },
      { kind: 'tag', text: 'research ✓ plan ✓ implement ✓ review ✓ verify ✓' },
      { kind: 'cmd', text: 'vibe-goal finish' },
      { kind: 'out', text: 'validate 连续 2/2 轮 · review 新鲜 · achieved → T2' },
    ],
  },
  goal: {
    kicker: '目标',
    title: '别再让任务在每一轮之间掉线。',
    intro:
      '长会话会漂移：上下文越攒越满、预算悄悄烧光、活儿干到一半就停，而「做完了」的唯一证据是模型自己说它做完了。vibe-goal 把一句意图变成一套会话必须遵守的状态机。',
    items: [
      {
        icon: 'target',
        title: '意图变成计划',
        body: '目标文本被解析成 mission、计划预算（轮次 / token / 分钟）和 3~8 个可独立验收的任务，每个任务都带可验证的验收标准。',
        detail: 'vibe-goal plan → task-add → start',
      },
      {
        icon: 'layers',
        title: '每个任务都有阶段',
        body: '每个任务自带一套方法论（standard、tdd、debug、refactor、review、light），所以「做完」指的是调研→方案→实现→审查→验证走完，而不只是一句声称。',
        detail: '6 套方法论，按 kind 决定门控强度',
      },
      {
        icon: 'gauge',
        title: '预算是执行规则，不是建议',
        body: '轮次、token（含 cache_read，按 message.id 去重）与墙钟分钟都被计数并逐轮展示；任一维度到 100% 即以 budget-limited 收尾。',
        detail: '0 表示不限，extend 可加预算',
      },
    ],
  },
  limits: {
    kicker: '能做到什么，又拒绝什么',
    title: '对「诚实」这件事很较真。',
    intro:
      '引擎的职责是让会话持续干活，并拒绝那些看起来像进展的捷径。下面列出的都是二进制真实具备的行为，取自它自己的命令面。',
    can: '它做',
    cannot: '它拒绝',
    items: [
      {
        icon: 'check',
        title: '证据门禁',
        body: '每条验收标准都要一条带真实锚点的证据——文件:行号、命令、输出里的数字。像 done、ok、通过 这种敷衍会因过短或套话被拒。',
        detail: 'evidence --criterion N · 或内联标签',
      },
      {
        icon: 'terminal',
        title: 'validate 连续轮数',
        body: '任务的 validate 命令必须连续通过才允许收尾：light 1 轮、standard 2 轮、strict（高风险 / fix / security）3 轮。只有首次通过会自动记录，后续标准仍需证据。',
        detail: 'achieve 会重跑 validate，失败即拒',
      },
      {
        icon: 'refresh',
        title: 'Stop hook 续跑',
        body: 'Stop hook 把下一条指令喂回模型，让循环跨过一轮的结束。续跑提示约 600 字，只在出现停止信号时才升级。',
        detail: '默认紧凑版 · GOAL_PROMPT=full 展开',
      },
      {
        icon: 'shield',
        title: '跳阶纪律',
        body: 'strict 任务不许跳过任何阶段；standard 不许跳过 review 与 verify；light 不许跳过 verify。门控强度由 kind/risk 推导，不由方不方便决定。',
        detail: 'high / fix / security → strict',
      },
      {
        icon: 'clock',
        title: 'watchdog 兜底',
        body: '当 Stop hook 再也没回来——会话死了、上下文满了、API 在重试——systemd 用户定时器每 2 分钟跑一次 watchdog，重建或 rotate 会话，且绝不去推正在重试 API 的会话。',
        detail: '--once --auto --all',
      },
      {
        icon: 'layers',
        title: '会话隔离',
        body: '状态按 Claude Code 会话键控在 .vibe-anchor/goal/sessions/<session_id>/ 下，并由 flock 串行化。同项目多个会话不会互相读写或驱动对方的 goal。',
        detail: 'flock + 原子重命名，无数据库',
      },
    ],
  },
  evidence: {
    kicker: '解决得怎么样',
    title: '证据在仓库里，不在文案里。',
    intro:
      '下列数字取自发布本页面时的仓库提交。这些守卫每次 push 与 PR 都会跑，所以不会悄悄腐烂。',
    metrics: [
      { value: '113', label: '单元与集成测试', note: 'cargo test --release --locked（Linux）' },
      { value: '5', unit: '项守卫测试', label: '仓库卫生', note: '文档布局 3 项 + 公开卫生 2 项' },
      { value: '2', unit: '个系统', label: 'CI 矩阵', note: 'Linux 与 macOS 上的 fmt、clippy、release 构建、测试' },
      { value: '6', unit: '套', label: '方法论阶段序列', note: 'standard · tdd · debug · refactor · review · light' },
      { value: '2', unit: '分钟', label: 'watchdog 节奏', note: 'systemd 用户定时器，--once --auto --all' },
      { value: '150', unit: 'k', label: 'token · rotate 阈值', note: '上下文将满前告警 · GOAL_ROTATE_CONTEXT_TOKENS 可覆盖' },
    ],
    footnote: '本地复现：cargo fmt --all -- --check && cargo clippy --all-targets && cargo test --release --locked。',
    ledgerTitle: '门控强度由任务类型决定',
    ledgerRows: [
      { gate: 'strict', when: 'kind=fix/security 或 risk=high', effect: '全部阶段必须过 · validate 连续 3 轮' },
      { gate: 'standard', when: '默认 feat/medium', effect: '调研→方案→实现→审查→验证 · 2 轮' },
      { gate: 'light', when: 'docs / chore / 低风险', effect: '实现→验证 · 1 轮 · 可跳过 review' },
    ],
  },
  install: {
    kicker: '安装',
    title: '两种方式，第二种不需要 Rust 工具链。',
    intro: '每个打 tag 的 release 都会附带 x86_64 与 aarch64 的 Linux / macOS tar.gz，以及 install.sh 会校验的 SHA256SUMS 文件。',
    command: 'curl -fsSLO {URL}/releases/latest/download/install.sh && VIBE_GOAL_MODE=release bash install.sh',
    steps: [
      'install.sh 把二进制链接到 ~/.local/bin/vibe-goal（可用 VIBE_GOAL_INSTALL_DIR 覆盖）。',
      'vibe-goal install 幂等地把 /vibe-goal 斜杠命令以及 Stop / SessionStart hook 写进 ~/.claude/settings.json。',
      '同时启用 vibe-goal-watchdog 的 systemd 用户定时器（每 2 分钟）。',
    ],
    docsLink: '完整安装选项见 README',
  },
  faq: {
    kicker: '常见问题',
    title: '最先被问到的几个。',
    items: [
      {
        q: '它是要取代 vibe-anchor 吗？',
        a: '不是。vibe-anchor 负责 tmux 固定、attach/detach、注册表与定时器；vibe-goal 是从它拆出来的 goal 引擎。vibe-anchor goal … 是一个很薄的子进程桥接，两者共用同一个 .vibe-anchor/goal/ 状态根。',
      },
      {
        q: '除 Claude Code 之外的 CLI 能用吗？',
        a: '目前 install 只为 Claude Code 接线。隔离模型本身与 CLI 无关：Codex CLI 使用同构的 Stop/SessionStart payload（已用 0.153.4 实测），Gemini CLI 与 Qwen Code 需要翻译响应字段，OpenCode 需要插件 shim。',
      },
      {
        q: '上下文满了会怎样？',
        a: 'status 与提示会在 rotate 阈值（默认 150k token，可用 GOAL_ROTATE_CONTEXT_TOKENS 覆盖）处告警。vibe-goal rotate 归档 transcript、写 handoff.md，并重建一个干净上下文的新会话，先读交接记录再开工。',
      },
      {
        q: '不用 tmux 可以吗？',
        a: 'hook、plan/task/evidence 命令与 watchdog 都不需要它。rotate 以及 vibe-anchor 的 attach/detach 集成在运行期需要 tmux。',
      },
    ],
  },
  final: {
    kicker: '从这里开始',
    title: '挑一个你不敢交给聊天窗口的目标。',
    cta: '打开仓库',
  },
  footer: {
    line: 'MIT 许可 · Rust 构建 · 开源维护',
    links: [
      { label: '仓库', href: GITHUB },
      { label: 'Release', href: RELEASES_URL },
      { label: '文档', href: `${GITHUB}/tree/main/docs` },
      { label: 'Issues', href: `${GITHUB}/issues` },
    ],
  },
}

export const CONTENT: Record<Lang, Content> = { en: EN, zh: ZH }

/** 浏览器语言 → 站点语言；zh、zh-CN、zh-Hans… 归中文，其余英文。 */
export function detectLang(languages: readonly string[]): Lang {
  for (const tag of languages) {
    const lower = tag.toLowerCase()
    if (lower.startsWith('zh')) return 'zh'
    if (lower.startsWith('en')) return 'en'
  }
  return 'en'
}
