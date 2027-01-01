// 视觉 + 交互验收：真实 chromium 渲染，断言宽度无溢出、双语切换可用、star 段有加载态与落位态，
// 并校验配色是亮色暖调（不是暗底）+ 图形/3D 场景真的渲染出来 + 减少动效时不残留动画。
// 用法：`npm run verify`（自起 preview、跑完自动收），或先 `npm run preview` 再
// `node scripts/screenshot.mjs [截图目录]`。端口只在 scripts/serve-local.mjs 里定义一次。
// 任一断言失败以非 0 退出；截图目录只用于留档。
import { chromium } from 'playwright'
import { mkdirSync } from 'node:fs'
import { join } from 'node:path'
import { BASE as DEFAULT_BASE } from './serve-local.mjs'

const OUT = process.argv[2] ?? 'screenshots'
const BASE = process.env.PREVIEW_URL ?? DEFAULT_BASE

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

/** 计算后的 transform 是 matrix3d 才算真的进了 3D 变换，平面矩阵不算。 */
function geometryIs3d(transform) {
  return /matrix3d\(/.test(transform)
}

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

// 2) 亮色暖调：底色/表面必须是浅色，墨色必须是深色，强调色必须是暖色（红橙一侧），且不再有暗底面板
{
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, locale: 'zh-CN' })
  await page.goto(BASE, { waitUntil: 'networkidle' })
  await revealEverything(page, 900)
  const theme = await page.evaluate(() => {
    const parse = (value) => {
      const hex = value.trim().match(/^#([0-9a-f]{3}|[0-9a-f]{6})$/i)
      if (hex) {
        const h = hex[1].length === 3 ? [...hex[1]].map((c) => c + c).join('') : hex[1]
        return { r: parseInt(h.slice(0, 2), 16), g: parseInt(h.slice(2, 4), 16), b: parseInt(h.slice(4, 6), 16), a: 1 }
      }
      const m = value.match(/(\d+(?:\.\d+)?)\s*,\s*(\d+(?:\.\d+)?)\s*,\s*(\d+(?:\.\d+)?)(?:\s*,\s*(\d*\.?\d+))?/)
      return m ? { r: +m[1], g: +m[2], b: +m[3], a: m[4] === undefined ? 1 : +m[4] } : null
    }
    const lum = ({ r, g, b }) => {
      const f = (c) => {
        const s = c / 255
        return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
      }
      return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
    }
    const read = (sel, prop = 'backgroundColor') => {
      const el = document.querySelector(sel)
      if (!el) return null
      const rgb = parse(getComputedStyle(el)[prop])
      return rgb ? { rgb, lum: lum(rgb) } : null
    }
    const root = getComputedStyle(document.documentElement)
    const accent = parse(root.getPropertyValue('--accent'))
    const ink = parse(root.getPropertyValue('--ink'))
    return {
      scheme: root.colorScheme || getComputedStyle(document.body).colorScheme,
      body: read('body'),
      surface: read('.metric'),
      nav: read('.nav'),
      ink: ink ? { rgb: ink, lum: lum(ink) } : null,
      accent: accent ? { rgb: accent, lum: lum(accent) } : null,
      darkPanels: [...document.querySelectorAll('.metric, .gate-card, .ladder, .loop__step, .orbit__card, .install__step, .faq__item')]
        .map((el) => parse(getComputedStyle(el).backgroundColor))
        .filter((c) => c && c.a > 0.5 && lum(c) < 0.12).length,
    }
  })
  if (!theme.scheme.includes('light')) problems.push(`color-scheme 不是 light（${theme.scheme}）`)
  if (!theme.body || theme.body.lum < 0.75) problems.push(`body 底色不够浅（亮度 ${theme.body?.lum}）`)
  if (!theme.surface || theme.surface.lum < 0.85) problems.push(`卡片表面不够浅（亮度 ${theme.surface?.lum}）`)
  if (!theme.nav || theme.nav.lum < 0.7) problems.push(`导航底色不够浅（亮度 ${theme.nav?.lum}）`)
  if (!theme.ink || theme.ink.lum > 0.12) problems.push(`墨色不是深色（亮度 ${theme.ink?.lum}）`)
  if (!theme.accent || theme.accent.r <= theme.accent.b) problems.push(`强调色不是暖色（${JSON.stringify(theme.accent?.rgb)}）`)
  if (theme.darkPanels > 0) problems.push(`还有 ${theme.darkPanels} 个暗底面板`)

  // 3) 图形与 3D：轨道场景有透视 + 3D 变换 + 六张卡，指标卡都有 SVG 图形，门控有裁决图
  const graphics = await page.evaluate(() => {
    const orbit = document.querySelector('.orbit')
    const stage = document.querySelector('.orbit__stage')
    const month = (v) => v.includes('matrix3d') || v.includes('matrix(')
    return {
      perspective: orbit ? orbit.getBoundingClientRect().width : 0,
      orbitEl: !!orbit,
      stageTransform: stage ? getComputedStyle(stage).transform : '',
      stageStyle: stage ? getComputedStyle(stage).transformStyle : '',
      orbitCards: document.querySelectorAll('.orbit__card').length,
      orbitCore: document.querySelectorAll('.orbit__core').length,
      glyphs: document.querySelectorAll('.metric__glyph').length,
      glyphSvgs: document.querySelectorAll('.metric__glyph svg').length,
      gates: document.querySelectorAll('.gate-card').length,
      verdicts: document.querySelectorAll('.verdict__cell--accept').length
        + document.querySelectorAll('.verdict__cell--reject').length,
      ladderPips: document.querySelectorAll('.ladder__pip').length,
      rings: document.querySelectorAll('.reveal__rings svg circle').length,
    }
  })
  if (!graphics.orbitEl) problems.push('英雄区 3D 轨道场景不存在')
  if (!graphics.stageStyle.includes('preserve-3d')) problems.push(`轨道舞台不是 preserve-3d（${graphics.stageStyle}）`)
  if (!geometryIs3d(graphics.stageTransform)) problems.push(`轨道舞台没有 3D 变换（${graphics.stageTransform}）`)
  if (graphics.orbitCards !== 6) problems.push(`轨道卡片数 ${graphics.orbitCards}，应为 6`)
  if (graphics.orbitCore !== 1) problems.push(`轨道中心核 ${graphics.orbitCore}`)
  if (graphics.glyphs !== 6) problems.push(`指标图形 ${graphics.glyphs}，应为 6`)
  if (graphics.glyphSvgs !== 6) problems.push(`指标图形里的 SVG ${graphics.glyphSvgs}，应为 6`)
  if (graphics.gates !== 3) problems.push(`门控卡 ${graphics.gates}，应为 3`)
  if (graphics.verdicts !== 6) problems.push(`裁决格 ${graphics.verdicts}，应为 6`)
  if (graphics.ladderPips !== 9) problems.push(`门槛点 ${graphics.ladderPips}，应为 9`)
  if (graphics.rings < 4) problems.push(`揭示区同心环 ${graphics.rings} 个`)
  await page.close()

  // 4) 减少动效：轨道不再摆动、表盘不再旋转、揭示文字直接是全色
  const calm = await browser.newPage({
    viewport: { width: 1440, height: 900 },
    locale: 'zh-CN',
    reducedMotion: 'reduce',
  })
  await calm.goto(BASE, { waitUntil: 'networkidle' })
  await revealEverything(calm, 900)
  const still = await calm.evaluate(() => {
    const stage = document.querySelector('.orbit__stage')
    const dial = document.querySelector('.dial__orbit')
    const label = document.querySelector('.dial__label')
    const word = document.querySelector('.reveal__word')
    const anim = (el) => (el ? getComputedStyle(el).animationName : '')
    return {
      stage: anim(stage),
      dial: anim(dial),
      labelOpacity: label ? getComputedStyle(label).opacity : '1',
      wordOpacity: word ? getComputedStyle(word).opacity : '1',
      wordTransition: word ? getComputedStyle(word).transitionDuration : '0s',
    }
  })
  if (still.stage !== 'none') problems.push(`减少动效时轨道仍在动（${still.stage}）`)
  if (still.dial !== 'none') problems.push(`减少动效时表盘仍在转（${still.dial}）`)
  if (Number(still.labelOpacity) < 0.99) problems.push(`减少动效时表盘标签 ${still.labelOpacity}`)
  if (Number(still.wordOpacity) < 0.99) problems.push(`减少动效时揭示文字 ${still.wordOpacity}`)
  if (parseFloat(still.wordTransition) > 0.01) problems.push(`减少动效时仍有 ${still.wordTransition} 过渡`)
  await calm.close()
}

// 4b) 排版硬约束：标题不破词、中文标题整句成行、安装命令折行但复制仍是单行
{
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, locale: 'zh-CN' })
  await page.goto(BASE, { waitUntil: 'networkidle' })
  const spans = await page.evaluate(() =>
    [...document.querySelectorAll('h1 span')].map((s) => ({
      text: s.textContent ?? '',
      lines: Math.round(s.getBoundingClientRect().height / parseInt(getComputedStyle(s).lineHeight, 10) || 1),
    })),
  )
  const wrapped = spans.filter((s) => s.lines > 1)
  if (wrapped.length) problems.push(`桌面端标题被折行：${wrapped.map((w) => w.text).join(' / ')}`)
  await page.close()

  const narrow = await browser.newPage({ viewport: { width: 375, height: 812 }, locale: 'zh-CN' })
  await narrow.goto(BASE, { waitUntil: 'networkidle' })
  const narrowSpans = await narrow.evaluate(() =>
    [...document.querySelectorAll('h1 span')].map((s) => ({
      text: s.textContent ?? '',
      lines: Math.round(s.getBoundingClientRect().height / parseInt(getComputedStyle(s).lineHeight, 10) || 1),
    })),
  )
  const brokenNarrow = narrowSpans.filter((s) => s.lines > 1)
  if (brokenNarrow.length) problems.push(`375 宽标题被折行：${brokenNarrow.map((w) => w.text).join(' / ')}`)

  const install = await narrow.evaluate(async () => {
    const rows = [...document.querySelectorAll('.install__line')].map((el) => el.textContent ?? '')
    const btn = document.querySelector('.install__cmd .copy')
    let copied = null
    if (btn) {
      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText: async (t) => { copied = t } },
      })
      btn.click()
      await new Promise((r) => setTimeout(r, 60))
    }
    return { rows, copied }
  })
  if (install.rows.length !== 2) problems.push(`安装命令行数 ${install.rows.length}，应为 2`)
  if (typeof install.copied !== 'string' || install.copied.includes('\n')) problems.push(`复制的命令不是单行（${install.copied}）`)
  if (!install.copied?.startsWith('curl ') || !install.copied?.includes('bash install.sh')) problems.push(`复制的命令内容不对（${install.copied}）`)
  await narrow.close()
}

// 5) 双语：zh-CN 浏览器默认中文；手动切 EN 后记住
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

// 3) star 段的加载态与落位态：都只允许出现一次请求。
// 打真实 GitHub API 会被共享出口 IP 的匿名配额限流（403 后 star 段会隐藏），
// 所以这里拦截并返回确定数据（1247），断言的是「页面自己的取数策略」，不是外部服务可用性。
{
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: 'en-US' })
  let apiCalls = 0
  await page.route('https://api.github.com/**', async (route) => {
    apiCalls += 1
    await route.fulfill({
      status: 200,
      contentType: 'application/json',
      headers: { 'access-control-allow-origin': '*' },
      body: JSON.stringify({ stargazers_count: 1247 }),
    })
  })
  await page.goto(BASE, { waitUntil: 'networkidle' })
  await page.waitForSelector('.gh-badge__count', { timeout: 5000 }).catch(() => {})
  const count = await page.locator('.gh-badge__count').count()
  if (count !== 1) problems.push(`徽标 star 段数量 ${count}`)
  if (apiCalls !== 1) problems.push(`首次加载请求 GitHub API ${apiCalls} 次`)
  const again = await page.locator('.gh-badge__count').textContent()
  if (again !== '1,247') problems.push(`star 数显示为 ${again}，应为 1,247`)
  await page.reload({ waitUntil: 'networkidle' })
  await page.waitForSelector('.gh-badge__count', { timeout: 5000 }).catch(() => {})
  if (apiCalls !== 1) problems.push(`1 小时内刷新又请求了 GitHub API（累计 ${apiCalls} 次）`)
  console.log(JSON.stringify({ apiCalls, stars: again }))
  await page.close()
}

await browser.close()

if (problems.length) {
  for (const p of problems) console.error(`FAIL: ${p}`)
  process.exit(1)
}
console.log(
  `ok: ${VIEWPORTS.length} viewports (no overflow, badge flush to top right, href ok)`
    + ' · light warm palette (no dark panels) · 3D orbit + 6 metric glyphs + 3 gate verdicts + ladder'
    + ' · reduced motion quiet · headings unbroken · install command wraps but copies as one line'
    + ' · bilingual switch + persistence · single API request per hour',
)
