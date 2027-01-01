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
  ['goal', ['Goal-driven execution for Claude Code', 'Claude Code 的目标驱动执行', 'Give it a goal.', '给一个目标。']],
  ['bounds', ['It refuses shortcuts that look like progress.', '看起来像进展的捷径，它一律不收。', 'What it does, what it refuses', '做到什么，拒绝什么']],
  ['problem', ['A goal is not a chat log.', '目标不是一段聊天记录。', 'Evidence', '证据']],
  ['outcome', ['The numbers live in the repo.', '数字在仓库里，不在文案里。', 'Gate strength follows the task kind', '门控强度跟着任务类型走']],
]

const missing = topical.filter(([, needles]) => !needles.some((n) => bundle.includes(n))).map(([name]) => name)

// 双语：切换按钮 + 两套标题都在产物里
const bilingual = ['EN', '中文', 'It finishes the job.', '它自己干到证据点头。']
const missingBilingual = bilingual.filter((n) => !bundle.includes(n))

if (missing.length || missingBilingual.length) {
  if (missing.length) console.error(`FAIL: 缺少内容主题：${missing.join(', ')}`)
  if (missingBilingual.length) console.error(`FAIL: 缺少双语内容：${missingBilingual.join(', ')}`)
  process.exit(1)
}
console.log(`ok: topical=${topical.map((t) => t[0]).join(',')} · bilingual=${bilingual.length} checks`)
