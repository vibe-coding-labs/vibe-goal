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

/** 环形 3D 场景里的任务卡。 */
export interface OrbitCard {
  id: string
  title: string
  state: 'done' | 'active' | 'queued'
}

/** 一行三列的流程节点。 */
export interface FlowStep {
  title: string
  body: string
}

/** 证据区的图形化指标：kind 决定画哪种 SVG。 */
export type GlyphKind = 'dots' | 'shields' | 'rings' | 'hexagon' | 'pulse' | 'bar'

export interface Metric {
  value: string
  unit?: string
  label: string
  note: string
  glyph: GlyphKind
  /** 画图用的正整数（dots 数量、环数量、扇区数量…）。 */
  count: number
}

/** 门控对比行：一个会被接受的证据，对一个会被拒绝的捷径。 */
export interface Gate {
  name: string
  rounds: string
  accepted: string
  rejected: string
  rule: string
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
    headline: string[]
    sub: string
    badges: string[]
    primaryCta: string
    secondaryCta: string
    reveal: string[]
    scene: {
      core: string
      coreNote: string
      ringLabel: string
      cards: OrbitCard[]
    }
  }
  loop: {
    kicker: string
    title: string
    intro: string
    steps: FlowStep[]
    termTitle: string
    termLines: { kind: 'cmd' | 'out' | 'tag' | 'ask'; text: string }[]
  }
  limits: {
    kicker: string
    title: string
    intro: string
    accepted: string
    rejected: string
    gates: Gate[]
    refusalTitle: string
    refusals: string[]
  }
  evidence: {
    kicker: string
    title: string
    intro: string
    metrics: Metric[]
    ladderTitle: string
    ladder: { tier: string; condition: string; rounds: number }[]
    footnote: string
  }
  install: {
    kicker: string
    title: string
    intro: string
    command: string
    steps: string[]
    docsLink: string
    copy: string
    copied: string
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
    title: 'vibe-goal — a goal loop for Claude Code',
    description:
      'vibe-goal turns one sentence into a budgeted task queue with phases, acceptance criteria and evidence gates, and keeps the session working until the evidence agrees.',
  },
  nav: { goal: 'The loop', limits: 'Gates', evidence: 'Proof', install: 'Install' },
  repoLabel: 'GitHub repository',
  hero: {
    tagline: 'Goal-driven execution for Claude Code',
    headline: ['Give it a goal.', 'Get work that proves it.'],
    sub: 'One sentence in. A plan, a budget, three to eight tasks with acceptance criteria out. The loop runs past every Stop until the evidence agrees.',
    badges: ['Rust · MIT', 'State per session', 'Linux and macOS builds'],
    primaryCta: 'Install in one line',
    secondaryCta: 'See the loop',
    reveal: ['A goal is not a chat log.', 'It is work that proves it finished.'],
    scene: {
      core: 'evidence gate',
      coreNote: 'closes the task',
      ringLabel: 'tasks in orbit',
      cards: [
        { id: 'T1', title: 'scaffold', state: 'done' },
        { id: 'T2', title: 'content', state: 'done' },
        { id: 'T3', title: 'badge', state: 'done' },
        { id: 'T4', title: 'deploy', state: 'active' },
        { id: 'T5', title: 'docs', state: 'queued' },
        { id: 'T6', title: 'release', state: 'queued' },
      ],
    },
  },
  loop: {
    kicker: 'How the loop works',
    title: 'One line in. A loop out.',
    intro: 'Every turn runs the same three moves. None of them can be skipped by asking nicely.',
    steps: [
      { title: 'Plan', body: 'Turns, tokens and minutes become a budget. The goal becomes three to eight tasks, each with acceptance criteria.' },
      { title: 'Run', body: 'Each task walks its phase sequence: research, plan, implement, review, verify. A strict task can skip none of them.' },
      { title: 'Prove', body: 'Evidence with a real anchor, plus two consecutive validate rounds. A claim of “done” earns nothing.' },
    ],
    termTitle: 'one turn, from the real binary',
    termLines: [
      { kind: 'cmd', text: '/vibe-goal start --turns 100' },
      { kind: 'out', text: 'pursuing · T1 · evidence 0/4 · turns 0/100' },
      { kind: 'ask', text: 'T1 — scaffold: Vite + React + TS' },
      { kind: 'tag', text: 'research ✓ plan ✓ implement ✓ review ✓ verify ✓' },
      { kind: 'cmd', text: 'vibe-goal finish' },
      { kind: 'out', text: 'validate 2/2 · review fresh · achieved → T2' },
    ],
  },
  limits: {
    kicker: 'What it does, what it refuses',
    title: 'It refuses shortcuts that look like progress.',
    intro: 'Three gates stand between a task and the word “done”. Each has a cheap way to cheat, and each cheat is turned away.',
    accepted: 'Accepted',
    rejected: 'Rejected',
    gates: [
      { name: 'Evidence', rounds: 'per criterion', accepted: 'src/lib/github.ts:41 · CACHE_TTL_MS', rejected: '“done” · “ok” · “通过”', rule: 'needs an anchor, or at least 8 characters that are not filler' },
      { name: 'Validate', rounds: '1 · 2 · 3', accepted: '113 tests passed, twice in a row', rejected: 'one green run, then claim victory', rule: 'light 1 · standard 2 · strict 3 consecutive rounds' },
      { name: 'Phases', rounds: '5 ordered', accepted: 'research → plan → implement → review → verify', rejected: 'jump straight to implement', rule: 'strict skips no phase · standard may not skip review or verify' },
    ],
    refusalTitle: 'Also refused',
    refusals: [
      'prompts that nudge a session already retrying the API',
      'cross-session writes into another goal',
      'a helper that has no file, line or command in it',
    ],
  },
  evidence: {
    kicker: 'How well it holds up',
    title: 'The numbers live in the repo.',
    intro: 'Taken from the commit that published this page. CI re-runs the guards on every push, so they cannot drift quietly.',
    metrics: [
      { value: '113', label: 'unit and integration tests', note: 'cargo test --release --locked', glyph: 'dots', count: 113 },
      { value: '5', unit: 'guards', label: 'repository hygiene', note: 'docs layout 3 · public hygiene 2', glyph: 'shields', count: 5 },
      { value: '2', unit: 'OS', label: 'CI matrix', note: 'fmt, clippy, release build, tests', glyph: 'rings', count: 2 },
      { value: '6', unit: 'methodologies', label: 'phase sequences', note: 'standard · tdd · debug · refactor · review · light', glyph: 'hexagon', count: 6 },
      { value: '2', unit: 'min', label: 'watchdog cadence', note: 'systemd user timer · --once --auto --all', glyph: 'pulse', count: 3 },
      { value: '150', unit: 'k', label: 'rotate threshold', note: 'warning before the context fills', glyph: 'bar', count: 1 },
    ],
    ladderTitle: 'Gate strength follows the task kind',
    ladder: [
      { tier: 'strict', condition: 'fix, security, or high risk', rounds: 3 },
      { tier: 'standard', condition: 'the default for feature work', rounds: 2 },
      { tier: 'light', condition: 'docs, chore, low risk', rounds: 1 },
    ],
    footnote: 'cargo fmt --all -- --check && cargo clippy --all-targets && cargo test --release --locked',
  },
  install: {
    kicker: 'Install',
    title: 'Two ways in. The second needs no Rust.',
    intro: 'Each release ships x86_64 and aarch64 tarballs for Linux and macOS, with a SHA256SUMS file that install.sh checks.',
    command: 'curl -fsSLO {URL}/releases/latest/download/install.sh &&\nVIBE_GOAL_MODE=release bash install.sh',
    steps: [
      'install.sh links the binary into ~/.local/bin/vibe-goal.',
      'vibe-goal install writes /vibe-goal plus the Stop and SessionStart hooks, idempotently.',
      'It also starts the watchdog systemd user timer, every two minutes.',
    ],
    docsLink: 'Full options in the README',
    copy: 'copy',
    copied: 'copied',
  },
  faq: {
    kicker: 'Questions',
    title: 'The ones that come up first.',
    items: [
      {
        q: 'Does this replace vibe-anchor?',
        a: 'No. vibe-anchor owns tmux anchoring, the registry and the timer. vibe-goal is the goal engine split out of it, and both share the .vibe-anchor/goal/ state root.',
      },
      {
        q: 'Does it work outside Claude Code?',
        a: 'Hooks are wired for Claude Code today. Codex CLI sends the same Stop payload shape. Gemini CLI, Qwen Code and OpenCode need a small translation layer.',
      },
      {
        q: 'What happens when the context fills up?',
        a: 'It warns at 150k tokens by default. vibe-goal rotate archives the transcript, writes handoff.md, and rebuilds the session to start by reading it.',
      },
      {
        q: 'Is tmux required?',
        a: 'Only for rotate and for the vibe-anchor attach and detach integration. Hooks, the plan and task commands, and the watchdog run without it.',
      },
    ],
  },
  final: {
    kicker: 'Start here',
    title: 'Pick a goal you would not hand to a chat window.',
    cta: 'Open the repository',
  },
  footer: {
    line: 'MIT licensed · Rust · maintained in the open',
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
    title: 'vibe-goal — 给 Claude Code 装一个目标循环',
    description:
      'vibe-goal 把一句话变成带预算与阶段的任务队列：验收标准要证据填满，validate 要连续通过，会话在每个 Stop 之后继续跑，直到证据同意它真的做完了。',
  },
  nav: { goal: '循环', limits: '门禁', evidence: '证据', install: '安装' },
  repoLabel: 'GitHub 仓库',
  hero: {
    tagline: 'Claude Code 的目标驱动执行',
    headline: ['给一个目标。', '拿回能被检验的成果。'],
    sub: '一句话进，出来的是计划、预算、三到八个带验收标准的任务。每个 Stop 之后它都继续跑，直到证据点头。',
    badges: ['Rust 编写 · MIT', '状态按会话隔离', 'Linux 与 macOS 预编译'],
    primaryCta: '一行命令安装',
    secondaryCta: '看这个循环',
    reveal: ['目标不是一段聊天记录。', '而是能自证「它做完了」的活儿。'],
    scene: {
      core: '证据门禁',
      coreNote: '它点头才收工',
      ringLabel: '环绕的任务',
      cards: [
        { id: 'T1', title: '脚手架', state: 'done' },
        { id: 'T2', title: '内容', state: 'done' },
        { id: 'T3', title: '徽标', state: 'done' },
        { id: 'T4', title: '发布', state: 'active' },
        { id: 'T5', title: '文档', state: 'queued' },
        { id: 'T6', title: '收尾', state: 'queued' },
      ],
    },
  },
  loop: {
    kicker: '循环怎么转',
    title: '一句话进，一个循环出。',
    intro: '每一轮都是同样三步。三步都不能靠「请帮我跳过」省掉。',
    steps: [
      { title: '计划', body: '轮次、token、分钟先变成预算；目标被拆成三到八个任务，每个都带验收标准。' },
      { title: '推进', body: '每个任务按阶段走：调研、方案、实现、审查、验证。strict 任务一个都跳不过。' },
      { title: '验收', body: '证据要有真实锚点，validate 要连续通过。只说一句「做完了」不算数。' },
    ],
    termTitle: '一轮真实运行，取自二进制本身',
    termLines: [
      { kind: 'cmd', text: '/vibe-goal start --turns 100' },
      { kind: 'out', text: 'pursuing · T1 · 证据 0/4 · 轮次 0/100' },
      { kind: 'ask', text: 'T1 — 脚手架：Vite + React + TS' },
      { kind: 'tag', text: '调研 ✓ 方案 ✓ 实现 ✓ 审查 ✓ 验证 ✓' },
      { kind: 'cmd', text: 'vibe-goal finish' },
      { kind: 'out', text: 'validate 2/2 · review 新鲜 · achieved → T2' },
    ],
  },
  limits: {
    kicker: '做到什么，拒绝什么',
    title: '看起来像进展的捷径，它一律不收。',
    intro: '任务和「做完了」之间站着三道门。每道门都有一个偷懒的走法，每个走法都会被拦下。',
    accepted: '认',
    rejected: '不认',
    gates: [
      { name: '证据', rounds: '每条标准', accepted: 'src/lib/github.ts:41 · CACHE_TTL_MS', rejected: '「done」「ok」「通过」', rule: '要么带锚点，要么至少 8 个不是套话的字' },
      { name: 'validate', rounds: '1 · 2 · 3 轮', accepted: '113 个测试连续两轮通过', rejected: '绿了一次就宣布胜利', rule: 'light 1 轮 · standard 2 轮 · strict 3 轮连续通过' },
      { name: '阶段', rounds: '5 个有序', accepted: '调研 → 方案 → 实现 → 审查 → 验证', rejected: '直接跳到「实现」', rule: 'strict 不跳阶段 · standard 不跳审查与验证' },
    ],
    refusalTitle: '还拒绝这些',
    refusals: [
      '去推一个正在重试 API 的会话',
      '跨会话写别人的 goal 状态',
      '没有文件、行号或命令的「证据」',
    ],
  },
  evidence: {
    kicker: '解决得怎么样',
    title: '数字在仓库里，不在文案里。',
    intro: '全部取自发布本页的那个提交。守卫每次 push 都重跑，所以数字没法悄悄变旧。',
    metrics: [
      { value: '113', label: '单元与集成测试', note: 'cargo test --release --locked', glyph: 'dots', count: 113 },
      { value: '5', unit: '项', label: '仓库卫生守卫', note: '文档布局 3 · 公开卫生 2', glyph: 'shields', count: 5 },
      { value: '2', unit: '系统', label: 'CI 矩阵', note: 'fmt、clippy、release 构建、测试', glyph: 'rings', count: 2 },
      { value: '6', unit: '套', label: '方法论阶段序列', note: 'standard · tdd · debug · refactor · review · light', glyph: 'hexagon', count: 6 },
      { value: '2', unit: '分钟', label: 'watchdog 节奏', note: 'systemd 用户定时器 · --once --auto --all', glyph: 'pulse', count: 3 },
      { value: '150', unit: 'k', label: 'rotate 阈值', note: '上下文将满前的告警线', glyph: 'bar', count: 1 },
    ],
    ladderTitle: '门控强度跟着任务类型走',
    ladder: [
      { tier: 'strict', condition: 'fix、security 或高风险', rounds: 3 },
      { tier: 'standard', condition: '功能任务的默认档', rounds: 2 },
      { tier: 'light', condition: '文档、杂项、低风险', rounds: 1 },
    ],
    footnote: 'cargo fmt --all -- --check && cargo clippy --all-targets && cargo test --release --locked',
  },
  install: {
    kicker: '安装',
    title: '两种方式，第二种不需要 Rust。',
    intro: '每个 release 都带 x86_64 与 aarch64 的 Linux / macOS 包，以及 install.sh 会校验的 SHA256SUMS。',
    command: 'curl -fsSLO {URL}/releases/latest/download/install.sh &&\nVIBE_GOAL_MODE=release bash install.sh',
    steps: [
      'install.sh 把二进制链到 ~/.local/bin/vibe-goal。',
      'vibe-goal install 幂等地写入 /vibe-goal 与 Stop、SessionStart hook。',
      '同时启用每两分钟一次的 watchdog 用户定时器。',
    ],
    docsLink: '完整选项见 README',
    copy: '复制',
    copied: '已复制',
  },
  faq: {
    kicker: '常见问题',
    title: '最先被问到的几个。',
    items: [
      {
        q: '它取代 vibe-anchor 吗？',
        a: '不。vibe-anchor 管 tmux 固定、注册表与定时器；vibe-goal 是从它拆出来的 goal 引擎，两者共用 .vibe-anchor/goal/ 状态根。',
      },
      {
        q: 'Claude Code 之外能用吗？',
        a: 'hook 目前只为 Claude Code 接线。Codex CLI 的 Stop 载荷形状相同；Gemini CLI、Qwen Code、OpenCode 需要一层小转换。',
      },
      {
        q: '上下文满了怎么办？',
        a: '默认 150k token 处告警。vibe-goal rotate 归档 transcript、写 handoff.md，再重建一个先读交接记录的会话。',
      },
      {
        q: '必须用 tmux 吗？',
        a: '只有 rotate 和 vibe-anchor 的 attach / detach 需要。hook、plan 与 task 命令、watchdog 都不需要。',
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
