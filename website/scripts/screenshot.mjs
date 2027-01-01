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

/**
 * 滚完整页再回到顶部，让 IntersectionObserver 在渲染进程内连续收到回调。
 * 两点约束：①跨进程的 `page.evaluate`/`waitForTimeout` 单次要 80~550ms，逐屏发几十次会把
 * 一次验收紧到一两分钟（曾因整次超 120s 让 validate 误判），所以整段放进一次 evaluate；
 * ②`scroll-behavior: smooth` 会让连续 scrollTo 排队成动画，循环结束时页面还在飞，
 * 落点不对、观察器也就看不到中间的区块，因此先把 root 切到 auto，再逐屏停 120ms。
 */
async function settleViewport(page, viewportHeight) {
  await page.evaluate(async (step) => {
    const root = document.documentElement
    const smooth = root.style.scrollBehavior
    root.style.scrollBehavior = 'auto'
    const height = document.body.scrollHeight
    const size = step || window.innerHeight
    const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
    for (let y = 0; y < height; y += size) {
      window.scrollTo(0, y)
      await pause(120)
    }
    window.scrollTo(0, 0)
    await pause(120)
    root.style.scrollBehavior = smooth
  }, viewportHeight)
}

/**
 * 触发一次性揭示，再给数据可视化足够时间播完，让整页截图看到终态。
 * 不干等：轮询所有「一次播」的进度信号都到终值才继续，最多等 2.5s。
 */
async function revealEverything(page, viewportHeight) {
  await settleViewport(page, viewportHeight)
  await page
    .waitForFunction(
      () => {
        const values = [...document.querySelectorAll('.metric__value')]
        if (values.some((el) => (el.firstChild?.textContent ?? '').trim() !== el.getAttribute('data-value'))) return false
        const strikes = [...document.querySelectorAll('.contrast__strike, .gate-strike i')]
        if (strikes.some((el) => getComputedStyle(el).transform !== 'matrix(1, 0, 0, 1, 0, 0)')) return false
        const stamps = [...document.querySelectorAll('.gate-stamp')]
        if (stamps.some((el) => Number(getComputedStyle(el).opacity) < 0.99)) return false
        return true
      },
      null,
      { timeout: 2500, polling: 100 },
    )
    .catch(() => {})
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

// 4c) 一眼看到重点：h1 是唯一的巨型标题、每句各占一行、第二句用强调色同台，
//     视线内没有同权重的第二个主张；375 一屏内标题 + 副标题 + 主 CTA 全在。
{
  const focus = async (page) => {
    await page.goto(BASE, { waitUntil: 'networkidle' })
    await page.waitForTimeout(300)
    return page.evaluate(() => {
      const h1 = document.querySelector('h1')
      const fs = h1 ? parseFloat(getComputedStyle(h1).fontSize) : 0
      // 同屏（首屏视口）里字号最大的一批元素，h1 必须压倒它们。
      // 只取可见且承载文字的块，避免把装饰性的巨大图形算进来。
      const texts = [...document.querySelectorAll('main *, nav *')].filter((el) => {
        if (el === h1 || h1?.contains(el)) return false
        if (!el.textContent?.trim()) return false
        if (el.querySelector('*')) return false
        const box = el.getBoundingClientRect()
        const visible = box.top < innerHeight && box.bottom > 0 && box.width > 0
        // 只把 ≤20px 的小字排除；24px 以上都要参与比较，h1 必须真的压倒它们。
        const small = ['12px', '14px', '16px', '18px', '20px']
        return visible && !small.includes(getComputedStyle(el).fontSize)
      })
      const nextBiggest = texts.reduce((m, el) => Math.max(m, parseFloat(getComputedStyle(el).fontSize)), 0)
      // 每句一行：一句的字号 × 1.25 就是它在一行内允许占的最大高度。
      const sentences = [
        ...[...h1.querySelectorAll('.hero__line span')].map((s) => ({ text: s.textContent, box: s.getBoundingClientRect(), font: parseFloat(getComputedStyle(s).fontSize) })),
        { text: document.querySelector('.hero__hl')?.textContent ?? '', box: document.querySelector('.hero__hl')?.getBoundingClientRect(), font: parseFloat(getComputedStyle(document.querySelector('.hero__hl')).fontSize) },
      ].map((s) => ({ ...s, height: Math.round(s.box?.height ?? 0) }))
      const cta = document.querySelector('.hero__ctas .btn--primary')
      const ctaBox = cta?.getBoundingClientRect()
      const sub = document.querySelector('.hero__sub').getBoundingClientRect()
      return {
        h1Font: fs,
        nextBiggest,
        sentences,
        highlightFont: sentences[sentences.length - 1].font,
        highlightColor: getComputedStyle(document.querySelector('.hero__hl')).color,
        subTop: Math.round(sub.top),
        ctaTop: ctaBox?.top ?? -1,
        ctaBottom: ctaBox?.bottom ?? -1,
        viewport: innerHeight,
        lang: document.documentElement.lang,
        overflow: document.documentElement.scrollWidth > innerWidth + 1,
      }
    })
  }

  /** 每句各占一行；强调句同属于 h1 但字号降一级，仍是同屏第二大的字。 */
  const oneLineEach = (label, m) => {
    for (const s of m.sentences) {
      if (s.height > s.font * 1.25) problems.push(`${label}：「${s.text}」占了 ${s.height}px 不是一行（字号 ${s.font}px）`)
    }
    if (!(m.highlightFont >= m.h1Font * 0.5)) problems.push(`${label}：强调句只有 ${m.highlightFont}px，被 h1 ${m.h1Font}px 压成小字`)
    if (m.highlightColor === 'rgb(29, 23, 16)') problems.push(`${label}：强调句没换成强调色（${m.highlightColor}）`)
  }

  for (const [label, w, h, loc, minH1] of [
    ['桌面 en', 1440, 900, 'en-US', 96],
    ['桌面 zh', 1440, 900, 'zh-CN', 80],
    ['375 zh', 375, 844, 'zh-CN', 40],
  ]) {
    const page = await browser.newPage({ viewport: { width: w, height: h }, locale: loc })
    const m = await focus(page)
    if (m.h1Font < minH1) problems.push(`${label}：h1 字号 ${m.h1Font}px，应 ≥${minH1}px`)
    oneLineEach(label, m)
    // 视线内不得有第二个同权重主张：除 h1 外最大的字 ≤ h1 的 62%。
    if (m.nextBiggest >= m.h1Font * 0.62) problems.push(`${label}：同屏还有 ${m.nextBiggest}px 的竞争标题（h1 ${m.h1Font}px）`)
    if (m.subTop <= 0 || m.subTop >= h) problems.push(`${label}：副标题不在首屏（${m.subTop}）`)
    if (m.ctaBottom <= 0 || m.ctaBottom > m.viewport) problems.push(`${label}：主 CTA 不在首屏（底边 ${m.ctaBottom} / 视口 ${m.viewport}）`)
    if (m.overflow) problems.push(`${label}：首屏横向溢出`)
    await page.close()
  }
}

// 4d) 痛点到结果对照带：两栏各 3 条大字，三档宽度无溢出，375 改单列但两栏标签都在
{
  for (const [label, w, h, minItem] of [
    ['桌面 1440', 1440, 900, 30],
    ['375', 375, 844, 24],
  ]) {
    const page = await browser.newPage({ viewport: { width: w, height: h }, locale: 'zh-CN' })
    await page.goto(BASE, { waitUntil: 'networkidle' })
    await page.evaluate(() => document.querySelector('#contrast')?.scrollIntoView({ block: 'center' }))
    await page.waitForTimeout(700)
    const m = await page.evaluate(() => {
      const cols = [...document.querySelectorAll('.contrast__col')]
      const grid = document.querySelector('.contrast')
      return {
        cols: cols.length,
        labels: cols.map((c) => c.querySelector('.contrast__label')?.textContent?.trim() ?? ''),
        counts: cols.map((c) => c.querySelectorAll('.contrast__item').length),
        fonts: cols.flatMap((c) => [...c.querySelectorAll('.contrast__item')].map((i) => parseFloat(getComputedStyle(i).fontSize))),
        columns: getComputedStyle(grid).gridTemplateColumns,
        overflow: document.documentElement.scrollWidth > innerWidth + 1,
      }
    })
    if (m.cols !== 2) problems.push(`${label}：对照带不是两栏（${m.cols}）`)
    if (m.counts.some((n) => n !== 3)) problems.push(`${label}：对照带两栏条数不是各 3（${m.counts.join('/')}）`)
    if (m.labels.some((t) => !t)) problems.push(`${label}：对照带缺标签（${m.labels.join('/')}）`)
    if (m.fonts.some((f) => f < minItem)) problems.push(`${label}：对照带有大字小于 ${minItem}px（${Math.min(...m.fonts)}px）`)
    // 窄屏必须是单列：grid 只留一列时两个栏会上下排。
    if (w < 720 && m.columns.trim().split(/\s+/).length !== 1) problems.push(`${label}：对照带没改单列（${m.columns}）`)
    if (w >= 720 && m.columns.trim().split(/\s+/).length !== 2) problems.push(`${label}：对照带不是两列（${m.columns}）`)
    if (m.overflow) problems.push(`${label}：对照带导致横向溢出`)
    await page.close()
  }
}

// 4f) 会动的数据可视化：四组各播一次，进视口前不播、播完整页仍是终值；减少动效下静默停在终值。
{
  const metricTargets = ['123', '5', '2', '6', '2', '150']
  // 未进视口：全部停在起跑线，说明这不是常驻动画
  {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, locale: 'zh-CN' })
    await page.goto(BASE, { waitUntil: 'networkidle' })
    await page.waitForTimeout(400)
    const idle = await page.evaluate(() => (
      {
        values: [...document.querySelectorAll('.metric__value')].map((el) => (el.firstChild?.textContent ?? '').trim()),
        strikes: [...document.querySelectorAll('.contrast__strike')].map((el) => getComputedStyle(el).transform),
        bars: [...document.querySelectorAll('.gate-strike i')].map((el) => getComputedStyle(el).transform),
        pips: [...document.querySelectorAll('.ladder__pip--on')].length,
        stamps: [...document.querySelectorAll('.gate-stamp')].map((el) => Number(getComputedStyle(el).opacity)),
      }))
    if (idle.values.some((v) => !/^0/.test(v))) problems.push(`未进视口时证据数字不在起点（${idle.values.join(' ')}）`)
    if (idle.strikes.some((t) => t !== 'matrix(0, 0, 0, 1, 0, 0)')) problems.push('未进视口时对照带的红线已画满')
    if (idle.stamps.some((o) => o > 0.01)) problems.push('未进视口时拒签章已经盖上')
    console.log(JSON.stringify({ idle: 'ok', values: idle.values.join(' ') }))
    await page.close()
  }

  // 进视口播完：数字到终值、门槛点按档点亮、划线与勾章到位
  {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, locale: 'zh-CN' })
    await page.goto(BASE, { waitUntil: 'networkidle' })
    await revealEverything(page, 900)
    const done = await page.evaluate(() => ({
      values: [...document.querySelectorAll('.metric__value')].map((el) => (el.firstChild?.textContent ?? '').trim()),
      targets: [...document.querySelectorAll('.metric__value')].map((el) => el.getAttribute('data-value')),
      pips: [...document.querySelectorAll('.ladder__row')].map((row) => row.querySelectorAll('.ladder__pip--on').length),
      strikes: [...document.querySelectorAll('.contrast__strike')].map((el) => getComputedStyle(el).transform),
      bars: [...document.querySelectorAll('.gate-strike i')].map((el) => getComputedStyle(el).transform),
      ticks: [...document.querySelectorAll('.contrast__tick')].map((el) => Number(getComputedStyle(el).opacity)),
      stamps: [...document.querySelectorAll('.gate-stamp')].map((el) => Number(getComputedStyle(el).opacity)),
    }))
    if (done.values.join('|') !== metricTargets.join('|')) problems.push(`证据数字终值 ${done.values.join(' ')}，应为 ${metricTargets.join(' ')}`)
    if (done.pips.join('') !== '321') problems.push(`门槛点亮度 ${done.pips.join('')}，应为 321`)
    if (done.strikes.some((t) => t !== 'matrix(1, 0, 0, 1, 0, 0)')) problems.push('对照带的划线没画满')
    if (done.bars.some((t) => t !== 'matrix(1, 0, 0, 1, 0, 0)')) problems.push('门控的对勾进度条没画满')
    if (done.ticks.some((o) => o < 0.99)) problems.push('对照带的绿点没亮齐')
    if (done.stamps.some((o) => o < 0.99)) problems.push('拒签章没盖齐')
    // 只播一次：离开视口再回来，仍是终值
    await page.evaluate(() => window.scrollTo(0, 0))
    await page.waitForTimeout(400)
    await page.evaluate(() => document.querySelector('#evidence')?.scrollIntoView({ block: 'center' }))
    await page.waitForTimeout(400)
    const again = await page.evaluate(() =>
      [...document.querySelectorAll('.metric__value')].map((el) => (el.firstChild?.textContent ?? '').trim()))
    if (again.join('|') !== metricTargets.join('|')) problems.push(`回看时数字重置了（${again.join(' ')}）`)
    // 数字不能是正文字号：它是区块的视觉焦点，仍是 48px
    const font = await page.evaluate(() => parseFloat(getComputedStyle(document.querySelector('.metric__value')).fontSize))
    if (font < 48) problems.push(`证据数字字号 ${font}px，应 ≥48px`)
    await page.close()
  }

  // 减少动效：静默停在终值，且没有 CSS 动画在跑
  {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, locale: 'zh-CN', reducedMotion: 'reduce' })
    await page.goto(BASE, { waitUntil: 'networkidle' })
    await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight))
    await page.waitForTimeout(400)
    const calm = await page.evaluate(() => ({
      values: [...document.querySelectorAll('.metric__value')].map((el) => (el.firstChild?.textContent ?? '').trim()),
      pips: [...document.querySelectorAll('.ladder__row')].map((row) => row.querySelectorAll('.ladder__pip--on').length),
      stamps: [...document.querySelectorAll('.gate-stamp')].map((el) => Number(getComputedStyle(el).opacity)),
      beats: [...document.querySelectorAll('.metric__beat')].map((el) => getComputedStyle(el).animationName),
    }))
    if (calm.values.join('|') !== metricTargets.join('|')) problems.push(`减少动效时数字不是终值（${calm.values.join(' ')}）`)
    if (calm.pips.join('') !== '321') problems.push(`减少动效时门槛点 ${calm.pips.join('')}，应为 321`)
    if (calm.stamps.some((o) => o < 0.99)) problems.push('减少动效时拒签章没到位')
    if (calm.beats.some((n) => n !== 'none')) problems.push(`减少动效时还有动画 ${calm.beats.join(',')}`)
    console.log(JSON.stringify({ calm: 'ok', values: calm.values.join(' ') }))
    await page.close()
  }
}

// 4e) 传单式骨架：每个内容区块一句 ≥48px 的主张（手机 36px），逐屏滚动每屏至少一处大字焦点；
//     正文最小 16px（caption / 元数据类除外），三档宽度无溢出。
{
  for (const [label, w, h, loc, minClaim] of [
    ['桌面 1440', 1440, 900, 'zh-CN', 48],
    ['桌面 1440 en', 1440, 900, 'en-US', 48],
    ['平板 768', 768, 1024, 'zh-CN', 48],
    ['375', 375, 844, 'zh-CN', 36],
  ]) {
    const page = await browser.newPage({ viewport: { width: w, height: h }, locale: loc })
    await page.goto(BASE, { waitUntil: 'networkidle' })
    await revealEverything(page, h)
    const m = await page.evaluate(({ minClaim, win }) => {
      // 元数据类：kicker、caption、徽标、命令行题头、阶梯刻度这类，允许 12/14px。
      const META = /kicker|caption|gh-badge|hero__badges|orbit__|term__title|dial__cap|install__num|ladder__tier|ladder__rounds|verdict__tag|gate-card__rounds|nav__|footer__/
      const BIG_TYPE = /heading-2|final__claim|metric__value|loop__node|gate-card__num/
      // 逐文本节点量字号：把 <span> 包起来的数字/单位也算进来。
      const nodes = []
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT)
      while (walker.nextNode()) {
        const node = walker.currentNode
        const text = node.textContent.trim()
        if (!text) continue
        const parent = node.parentElement
        if (!parent) continue
        // 文本可能直接挂在无 class 的 <li>/<span> 上，往上找到第一个有 class 的祖先。
        let scope = parent
        while (scope && !(typeof scope.className === 'string' && scope.className.trim())) scope = scope.parentElement
        const cls = scope && typeof scope.className === 'string' ? scope.className : ''
        const font = parseFloat(getComputedStyle(parent).fontSize)
        const range = document.createRange()
        range.selectNodeContents(node)
        const r = range.getBoundingClientRect()
        if (r.width === 0 && r.height === 0) continue
        nodes.push({ text: text.slice(0, 24), font, cls, meta: META.test(cls), top: Math.round(r.top + scrollY), bottom: Math.round(r.bottom + scrollY) })
      }

      const sections = ['goal', 'contrast', 'limits', 'evidence', 'install', 'faq', 'final'].map((id) => {
        const el = id === 'final' ? document.querySelector('section.final') : document.getElementById(id)
        const claim = el?.querySelector('.section__claim, .final__claim')
        const claimFont = claim ? parseFloat(getComputedStyle(claim).fontSize) : 0
        const box = el?.getBoundingClientRect()
        const bounds = box ? { top: box.top + scrollY, bottom: box.bottom + scrollY } : null
        // 主张与区块内的关键大字（证据数字、步骤编号、门牌号）同属一个层级；
        // 装饰性小字（刻度、徽标、元数据）不许超过主张。
        const bigIn = nodes.filter((n) => bounds && n.top >= bounds.top && n.bottom <= bounds.bottom)
        const biggest = Math.max(0, ...bigIn.filter((n) => BIG_TYPE.test(n.cls)).map((n) => n.font))
        const biggestAny = Math.max(0, ...bigIn.filter((n) => !BIG_TYPE.test(n.cls)).map((n) => n.font))
        return { id, text: claim?.textContent?.trim() ?? '', font: claimFont, biggest, biggestAny }
      })

      // ≥minClaim 的焦点按文档位置排开：最大空白段就是「连续两屏没有大字」。
      const big = nodes.filter((n) => n.font >= minClaim).sort((a, b) => a.top - b.top)
      let maxGap = 0
      let gapWhere = ''
      for (let i = 1; i < big.length; i += 1) {
        const gap = big[i].top - big[i - 1].bottom
        if (gap > maxGap) { maxGap = gap; gapWhere = `${big[i - 1].text} → ${big[i].text}` }
      }
      // 每一屏（视口高）都必须落进至少一处大字焦点。
      const docH = document.documentElement.scrollHeight
      const emptyBands = []
      for (let start = 0; start + win <= docH; start += win) {
        if (!big.some((b) => b.bottom > start && b.top < start + win)) emptyBands.push(start)
      }
      const smallBody = nodes.filter((n) => n.font < 16 && !n.meta).map((n) => `${n.font}px 「${n.text}」`)
      return {
        sections,
        bigCount: big.length,
        maxGap,
        gapWhere,
        emptyBands,
        smallBody,
        overflow: document.documentElement.scrollWidth > innerWidth + 1,
      }
    }, { minClaim, win: h })

    if (m.overflow) problems.push(`${label}：横向溢出`)
    for (const sc of m.sections) {
      if (!sc.text) { problems.push(`${label}：区块 ${sc.id} 缺主张`); continue }
      if (sc.font < minClaim) problems.push(`${label}：区块 ${sc.id} 主张 ${sc.font}px，应 ≥${minClaim}px`)
      if (sc.biggest < sc.font) problems.push(`${label}：区块 ${sc.id} 的最大主论点只有 ${sc.biggest}px，撑不起 ${sc.font}px 的主张`)
      if (sc.biggestAny > Math.max(sc.biggest, sc.font)) problems.push(`${label}：区块 ${sc.id} 里有 ${sc.biggestAny}px 的字压过 ${sc.font}px 的主张`)
    }
    if (m.emptyBands.length) problems.push(`${label}：这些屏没有 ≥${minClaim}px 的焦点（scrollY=${m.emptyBands.join(',')}）`)
    if (m.maxGap > h * 1.6) problems.push(`${label}：连续 ${m.maxGap}px 没有大字焦点（${m.gapWhere}）`)
    if (m.smallBody.length) problems.push(`${label}：出现 <16px 的正文（${m.smallBody.slice(0, 4).join(' / ')}）`)
    console.log(JSON.stringify({
      label,
      minClaim,
      claims: m.sections.map((x) => `${x.id}:${x.font}`).join(' '),
      bigFocalPoints: m.bigCount,
      maxGap: m.maxGap,
      emptyBands: m.emptyBands.length,
      smallBody: m.smallBody.length,
      overflow: m.overflow,
    }))
    await page.close()
  }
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
  if (!zhState.title.includes('它自己干到证据点头')) problems.push(`zh-CN 浏览器：标题不是中文（${zhState.title}）`)

  await page.getByRole('button', { name: 'EN' }).click()
  await page.waitForTimeout(200)
  const enState = await page.evaluate(() => ({
    lang: document.documentElement.lang,
    title: document.querySelector('h1')?.textContent ?? '',
    stored: localStorage.getItem('vibe-goal:lang'),
  }))
  if (enState.lang !== 'en') problems.push(`切换后 html lang=${enState.lang}`)
  if (!enState.title.includes('It finishes the job.')) problems.push(`切换后标题不是英文（${enState.title}）`)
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
    + ' · one oversized h1 per screen, one sentence per line, highlight in accent, CTA on the first screen at 1440 and 375'
    + ' · contrast band present (2 columns × 3 big lines, single column at 375)'
    + ' · poster skeleton: 7 sections each with a ≥48px claim, a big focal point in every viewport band, body ≥16px'
    + ' · live data viz: counter roll, gate rulings, contrast strikes and gate ladder each play once and settle'
    + ' · reduced motion quiet · headings unbroken · install command wraps but copies as one line'
    + ' · bilingual switch + persistence · single API request per hour',
)
