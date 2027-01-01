import type { GlyphKind } from '../data/content'

interface Props {
  kind: GlyphKind
  /** 画图用的正整数（点数量、环数量、扇区数量…）。 */
  count: number
}

const W = 240
const H = 88

/**
 * 指标卡里的图形摘要：把数字画出来，而不是再写一遍数字。
 * 纯 SVG + 少量 CSS 动画；所有图形都是静态终态，减少动画时只停掉闪烁。
 */
export function MetricGlyph({ kind, count }: Props) {
  return (
    <div className="metric__glyph">
      <svg width={W} height={H} viewBox={`0 0 ${W} ${H}`} role="img" aria-hidden="true">
        {kind === 'dots' ? <Dots n={count} /> : null}
        {kind === 'shields' ? <Shields n={count} /> : null}
        {kind === 'rings' ? <Rings n={count} /> : null}
        {kind === 'hexagon' ? <Hexagons n={count} /> : null}
        {kind === 'pulse' ? <Pulse n={count} /> : null}
        {kind === 'bar' ? <Bar /> : null}
      </svg>
    </div>
  )
}

/** n 个测试点：按 24 列排成网格，全部为通过的实心点。 */
function Dots({ n }: { n: number }) {
  const cols = 24
  const gapX = 9.4
  const gapY = 15
  const pad = 10
  return (
    <>
      {Array.from({ length: n }, (_, i) => {
        const col = i % cols
        const row = Math.floor(i / cols)
        return (
          <circle
            key={i}
            cx={Math.round(pad + col * gapX)}
            cy={Math.round(pad + 6 + row * gapY)}
            r={3}
            fill="var(--accent)"
            opacity={0.55 + 0.45 * ((i % 7) / 6)}
          />
        )
      })}
    </>
  )
}

/** 5 个守卫盾牌：实心 = 已通过。 */
function Shields({ n }: { n: number }) {
  return (
    <>
      {Array.from({ length: n }, (_, i) => {
        const x = 16 + i * 44
        return (
          <g key={i} transform={`translate(${x} 14)`}>
            <path
              d="M0 4 L16 0 L32 4 L32 22 C32 34 20 42 16 44 C12 42 0 34 0 22 Z"
              fill="var(--teal)"
              opacity={0.9}
            />
            <path d="M9 21l5 5 10-10" stroke="var(--surface)" strokeWidth="2.4" fill="none" strokeLinecap="round" />
          </g>
        )
      })}
    </>
  )
}

/** 2 个同心环：Linux 与 macOS。 */
function Rings({ n }: { n: number }) {
  return (
    <>
      {Array.from({ length: n }, (_, i) => (
        <circle
          key={i}
          cx={W / 2}
          cy={H / 2}
          r={34 - i * 14}
          stroke={i === 0 ? 'var(--accent)' : 'var(--ink-3)'}
          strokeWidth={i === 0 ? 3 : 2}
          fill="none"
        />
      ))}
      <circle cx={W / 2} cy={H / 2} r={6} fill="var(--accent)" />
    </>
  )
}

/** 6 套方法论：六边形扇区各占一份。 */
function Hexagons({ n }: { n: number }) {
  const cx = W / 2
  const cy = H / 2
  return (
    <>
      {Array.from({ length: n }, (_, i) => {
        const a = (i / n) * Math.PI * 2 - Math.PI / 2
        const x = cx + Math.cos(a) * 34
        const y = cy + Math.sin(a) * 24
        return (
          <polygon
            key={i}
            points={hexPoints(x, y, 11)}
            fill={i % 2 === 0 ? 'var(--gold)' : 'var(--accent)'}
            opacity={0.9}
          />
        )
      })}
      <circle cx={cx} cy={cy} r={5} fill="var(--ink-3)" />
    </>
  )
}

function hexPoints(cx: number, cy: number, r: number): string {
  return Array.from({ length: 6 }, (_, i) => {
    const a = (Math.PI / 3) * i - Math.PI / 6
    return `${Math.round(cx + r * Math.cos(a))},${Math.round(cy + r * Math.sin(a))}`
  }).join(' ')
}

/** 2 分钟节拍：一条心率式折线。 */
function Pulse({ n }: { n: number }) {
  const beats = Math.max(2, n)
  const step = (W - 24) / beats
  const pts: string[] = []
  for (let i = 0; i < beats; i += 1) {
    const base = 12 + i * step
    pts.push(`${base},${H / 2}`, `${base + step / 2},${i % 2 === 0 ? 18 : H - 18}`)
  }
  pts.push(`${W - 12},${H / 2}`)
  return (
    <>
      <polyline points={pts.join(' ')} stroke="var(--accent)" strokeWidth="2" fill="none" />
      {Array.from({ length: beats }, (_, i) => (
        <circle
          key={i}
          cx={12 + i * step + step / 2}
          cy={i % 2 === 0 ? 18 : H - 18}
          r={3.5}
          fill="var(--gold)"
          className="metric__beat"
          style={{ animationDelay: `${i * 350}ms` }}
        />
      ))}
    </>
  )
}

/** 150k 阈值：到告警线的进度条。 */
function Bar() {
  return (
    <>
      <line x1="12" y1={H / 2} x2={W - 12} y2={H / 2} stroke="var(--line-strong)" strokeWidth="2" />
      <line x1="12" y1={H / 2} x2={W * 0.72} y2={H / 2} stroke="var(--accent)" strokeWidth="6" strokeLinecap="round" />
      <circle cx={W * 0.72} cy={H / 2} r={7} fill="var(--gold)" />
      <text x={W * 0.72} y={H / 2 - 16} fontSize="11" fill="var(--ink-2)" textAnchor="middle">
        150k
      </text>
    </>
  )
}
