#!/usr/bin/env node
// 内容守卫：官网必须讲清楚四类问题（目标 / 能力边界 / 解决什么问题 / 解决得怎么样），并且中英双语。
// 校验对象是构建产物：确保这些文案真的出现在页面，而不只是写在源码里。
import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'

const DIST = new URL('../dist/', import.meta.url).pathname
const read = (p) => readFileSync(p, 'utf8')

const html = read(join(DIST, 'index.html'))
const assetsDir = join(DIST, 'assets')
const assets = readdirSync(assetsDir)
const js = assets
  .filter((n) => n.endsWith('.js'))
  .map((n) => read(join(assetsDir, n)))
  .join('\n')
const bundle = `${html}\n${js}`

/** 每类问题至少要命中一条站点自有文案（任一语言）。 */
const topical = [
  ['goal', ['goal-driven autonomous execution for Claude Code', 'Claude Code 的目标驱动自主执行', 'Intent becomes a plan', '意图变成计划']],
  ['bounds', ['Stop losing the thread between turns.', '别再让任务在每一轮之间掉线。', 'Ambitious about being honest.', '对「诚实」这件事很较真。']],
  ['problem', ['long Claude Code session drifts', '长会话会漂移', 'Evidence gates', '证据门禁']],
  ['outcome', ['The proof is in the repo, not the pitch.', '证据在仓库里，不在文案里。', 'validate rounds', 'validate 连续轮数']],
]

const missing = topical.filter(([, needles]) => !needles.some((n) => bundle.includes(n))).map(([name]) => name)

// 双语：切换按钮 + 两套标题都在产物里
const bilingual = ['EN', '中文', 'Give it a goal, get work that can prove itself.', '给一个目标，拿回能自证的成果。']
const missingBilingual = bilingual.filter((n) => !bundle.includes(n))

if (missing.length || missingBilingual.length) {
  if (missing.length) console.error(`FAIL: 缺少内容主题：${missing.join(', ')}`)
  if (missingBilingual.length) console.error(`FAIL: 缺少双语内容：${missingBilingual.join(', ')}`)
  process.exit(1)
}
console.log(`ok: topical=${topical.map((t) => t[0]).join(',')} · bilingual=${bilingual.length} checks`)
