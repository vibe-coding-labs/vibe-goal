// 视觉验收：真实 chromium 渲染 1440 / 1280 / 390 三个宽度，截全页图并检查溢出。
// 用法：先 `npm run preview`（127.0.0.1:4173），再 `node scripts/screenshot.mjs [输出目录]`。
import { chromium } from 'playwright'
import { mkdirSync } from 'node:fs'
import { join } from 'node:path'

const OUT = process.argv[2] ?? 'screenshots'
const BASE = process.env.PREVIEW_URL ?? 'http://127.0.0.1:4173/vibe-goal/'

const VIEWPORTS = [
  { name: 'desktop-1440', width: 1440, height: 900 },
  { name: 'desktop-1280', width: 1280, height: 800 },
  { name: 'mobile-390', width: 390, height: 844 },
]

mkdirSync(OUT, { recursive: true })

const browser = await chromium.launch()
const results = []
for (const vp of VIEWPORTS) {
  const page = await browser.newPage({ viewport: { width: vp.width, height: vp.height } })
  await page.goto(BASE, { waitUntil: 'networkidle' })
  // 等 star 数落位（成功或降级都不会超过 1 个请求）
  await page.waitForTimeout(800)
  // 自顶向下滚一遍，让 IntersectionObserver 把各区块一次性揭示出来（截图不验证揭示过程）
  const steps = Math.ceil((await page.evaluate(() => document.body.scrollHeight)) / vp.height)
  for (let i = 0; i < steps; i++) {
    await page.evaluate((y) => window.scrollTo(0, y), i * vp.height)
    await page.waitForTimeout(120)
  }
  await page.evaluate(() => window.scrollTo(0, 0))
  await page.waitForTimeout(400)
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1)
  const stars = await page.locator('.gh-badge__count').allTextContents()
  const badgeBox = await page.locator('.gh-badge').boundingBox()
  await page.screenshot({ path: join(OUT, `${vp.name}.png`), fullPage: true })
  results.push({ vp: vp.name, overflow, stars, badge: badgeBox })
  await page.close()
}
await browser.close()

for (const r of results) {
  console.log(JSON.stringify(r))
}
const bad = results.filter((r) => r.overflow)
if (bad.length) {
  console.error(`FAIL: ${bad.map((r) => r.vp).join(', ')} 出现横向溢出`)
  process.exit(1)
}
console.log(`ok: ${results.length} viewports · no horizontal overflow`)
