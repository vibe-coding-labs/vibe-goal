// 官网产物守卫：构建输出中不得出现外部 CDN / 字体域名，四类内容必须真的进了产物，
// 且 GitHub 跳转与 star 数 API 地址可查。
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join, relative } from 'node:path'

const DIST = new URL('../dist/', import.meta.url).pathname
const REQUIRED_TEXT = [
  'Goal-driven execution for Claude Code',
  'Give it a goal.',
  'It finishes the job.',
  '它自己干到证据点头。',
  'It refuses shortcuts that look like progress.',
  'The numbers live in the repo.',
  '目标不是一段聊天记录。',
  '数字在仓库里，不在文案里。',
  'https://github.com/vibe-coding-labs/vibe-goal',
  'https://api.github.com/repos/vibe-coding-labs/vibe-goal',
]
const FORBIDDEN_HOSTS = [
  'fonts.googleapis.com',
  'fonts.gstatic.com',
  'unpkg.com',
  'jsdelivr.net',
  'cdnjs.cloudflare.com',
  'cdn.tailwindcss.com',
  'code.jquery.com',
]

function walk(dir) {
  const out = []
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) out.push(...walk(p))
    else out.push(p)
  }
  return out
}

const files = walk(DIST)
const textExtensions = ['.html', '.css', '.js', '.mjs', '.svg', '.json', '.txt']
const textFiles = files.filter((f) => textExtensions.some((e) => f.endsWith(e)))

if (!files.some((f) => f.endsWith('.html'))) {
  console.error('FAIL: dist 里没有 HTML')
  process.exit(1)
}

const docs = textFiles.map((f) => ({ path: relative(DIST, f), text: readFileSync(f, 'utf8') }))
const joined = docs.map((d) => d.text).join('\n')

let failed = false
for (const host of FORBIDDEN_HOSTS) {
  for (const d of docs) {
    if (d.text.includes(host)) {
      console.error(`FAIL: ${d.path} 引用了外部资源 ${host}`)
      failed = true
    }
  }
}

for (const needle of REQUIRED_TEXT) {
  if (!joined.includes(needle)) {
    console.error(`FAIL: 产物里缺少内容：${needle.slice(0, 60)}`)
    failed = true
  }
}

// 字体必须随产物自托管：woff2 文件存在，且 CSS 以本地路径引用
const woff2 = files.filter((f) => f.endsWith('.woff2'))
const css = docs.filter((d) => d.path.endsWith('.css')).map((d) => d.text).join('\n')
if (woff2.length === 0) {
  console.error('FAIL: 产物里没有自托管字体文件')
  failed = true
}
if (!/url\(\s*[^)]*(?:assets\/|\.\/|\.\.\/)[^)]*\.woff2/.test(css)) {
  console.error('FAIL: CSS 里没有以本地路径引用的 woff2 字体')
  failed = true
}
const fontSrc = docs.filter((d) => d.path.endsWith('.css')).map((d) => d.text.match(/url\(\s*[^)]+\.woff2/g) ?? []).flat()
for (const src of fontSrc) {
  if (/https?:/.test(src) && !/\/vibe-goal\/assets\//.test(src)) {
    console.error(`FAIL: 字体来自远端：${src}`)
    failed = true
  }
}

if (failed) process.exit(1)
console.log(
  `ok: ${files.length} files · ${docs.length} text files · ${woff2.length} local fonts · ${REQUIRED_TEXT.length} content checks · 0 external hosts`,
)
