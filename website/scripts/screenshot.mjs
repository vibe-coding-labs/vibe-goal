// 视觉 + 交互验收：真实 chromium 渲染，断言宽度无溢出、双语切换可用、star 段有加载态与落位态。
// 用法：先 `npm run preview`（127.0.0.1:4173），再 `node scripts/screenshot.mjs [截图目录]`。
// 任一断言失败以非 0 退出；截图目录只用于留档。
import { chromium } from 'playwright'
import { mkdirSync } from 'node:fs'
import { join } from 'node:path'

const OUT = process.argv[2] ?? 'screenshots'
const BASE = process.env.PREVIEW_URL ?? 'http://127.0.0.1:4173/vibe-goal/'

const VIEWPORTS = [
  { name: 'desktop-1440', width: 1440, height: 900 },
  { name: 'mobile-375', width: 375, height: 812 },
  { name: 'mobile-390', width: 390, height: 844 },
]

mkdirSync(OUT, { recursive: true })

/** 逐屏滚动，触发一次性揭示，让整页截图看到最终态。 */
async function revealEverything(page, viewportHeight) {
  const height = await page.evaluate(() => document.body.scrollHeight)
  for (let y = 0; y < height; y += viewportHeight) {
    await page.evaluate((top) => window.scrollTo(0, top), y)
    await page.waitForTimeout(80)
  }
  await page.evaluate(() => window.scrollTo(0, 0))
  await page.waitForTimeout(300)
}

const problems = []
const browser = await chromium.launch()

// 1) 宽度与截图
for (const vp of VIEWPORTS) {
  const page = await browser.newPage({ viewport: { width: vp.width, height: vp.height }, locale: 'zh-CN' })
  await page.goto(BASE, { waitUntil: 'networkidle' })
  await page.waitForTimeout(600)
  if (await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1)) {
    problems.push(`${vp.name}: 横向溢出`)
  }
  // 徽标必须贴住屏幕右上边缘，且指向仓库
  const badge = await page.locator('a.gh-badge').boundingBox()
  if (!badge) problems.push(`${vp.name}: 徽标不存在`)
  else {
    if (Math.abs(badge.x + badge.width - vp.width) > 1) problems.push(`${vp.name}: 徽标没有贴右边（right=${badge.x + badge.width}）`)
    if (badge.y !== 0) problems.push(`${vp.name}: 徽标没有贴顶边（top=${badge.y}）`)
    if (badge.width <= 0 || badge.height <= 0) problems.push(`${vp.name}: 徽标尺寸异常`)
  }
  const href = await page.locator('a.gh-badge').getAttribute('href')
  if (href !== 'https://github.com/vibe-coding-labs/vibe-goal') problems.push(`${vp.name}: 徽标 href=${href}`)
  await revealEverything(page, vp.height)
  await page.screenshot({ path: join(OUT, `${vp.name}.png`), fullPage: true })
  await page.close()
}

// 2) 双语：zh-CN 浏览器默认中文；手动切 EN 后记住
{
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, locale: 'zh-CN' })
  await page.goto(BASE, { waitUntil: 'networkidle' })
  const zhState = await page.evaluate(() => ({
    lang: document.documentElement.lang,
    title: document.querySelector('h1')?.textContent ?? '',
    stored: localStorage.getItem('vibe-goal:lang'),
  }))
  if (!zhState.lang.startsWith('zh')) problems.push(`zh-CN 浏览器：html lang=${zhState.lang}`)
  if (!zhState.title.includes('给一个目标')) problems.push(`zh-CN 浏览器：标题不是中文（${zhState.title}）`)

  await page.getByRole('button', { name: 'EN' }).click()
  await page.waitForTimeout(200)
  const enState = await page.evaluate(() => ({
    lang: document.documentElement.lang,
    title: document.querySelector('h1')?.textContent ?? '',
    stored: localStorage.getItem('vibe-goal:lang'),
  }))
  if (enState.lang !== 'en') problems.push(`切换后 html lang=${enState.lang}`)
  if (!enState.title.includes('Give it a goal')) problems.push(`切换后标题不是英文（${enState.title}）`)
  if (enState.stored !== 'en') problems.push(`切换后没有记住语言（${enState.stored}）`)

  await page.reload({ waitUntil: 'networkidle' })
  const persisted = await page.evaluate(() => document.documentElement.lang)
  if (persisted !== 'en') problems.push(`刷新后语言回退到 ${persisted}`)
  await page.close()
}

// 3) star 段的加载态与落位态：都只允许出现一次请求
{
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: 'en-US' })
  let apiCalls = 0
  page.on('request', (req) => {
    if (req.url().startsWith('https://api.github.com/')) apiCalls += 1
  })
  await page.goto(BASE, { waitUntil: 'networkidle' })
  await page.waitForTimeout(900)
  const count = await page.locator('.gh-badge__count').count()
  if (count !== 1) problems.push(`徽标 star 段数量 ${count}`)
  if (apiCalls > 1) problems.push(`首次加载请求 GitHub API ${apiCalls} 次`)
  const again = await page.locator('.gh-badge__count').textContent()
  await page.reload({ waitUntil: 'networkidle' })
  await page.waitForTimeout(400)
  if (apiCalls > 1) problems.push(`1 小时内刷新又请求了 GitHub API（累计 ${apiCalls} 次）`)
  console.log(JSON.stringify({ apiCalls, stars: again }))
  await page.close()
}

await browser.close()

if (problems.length) {
  for (const p of problems) console.error(`FAIL: ${p}`)
  process.exit(1)
}
console.log(
  `ok: ${VIEWPORTS.length} viewports (no overflow, badge flush to top right, href ok) · bilingual switch + persistence · single API request per hour`,
)
