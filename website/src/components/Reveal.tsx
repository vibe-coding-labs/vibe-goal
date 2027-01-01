import { useOnceInView, usePrefersReducedMotion } from '../lib/ui'

interface Props {
  lines: string[]
}

/**
 * 大字揭示：进入视口后按阅读顺序逐词点亮；背后一圈缓慢扩散的同心圆示意「证据层层收束」。
 * 减少动画时直接显示全文，圆环静止。
 */
export function Reveal({ lines }: Props) {
  const reduced = usePrefersReducedMotion()
  return (
    <section className="reveal" aria-label="tagline">
      <RevealRings />
      {lines.map((line, i) => (
        <RevealLine key={i} text={line} reduced={reduced} />
      ))}
    </section>
  )
}

function RevealRings() {
  const { ref, seen } = useOnceInView<HTMLDivElement>()
  return (
    <div ref={ref} className="reveal__rings" aria-hidden="true">
      <svg width="420" height="420" viewBox="0 0 420 420" fill="none" style={{ opacity: seen ? 1 : 0.2 }}>
        {[200, 158, 116, 74].map((r, i) => (
          <circle
            key={r}
            cx="210"
            cy="210"
            r={r}
            stroke={i === 0 ? 'var(--accent)' : 'var(--line-strong)'}
            strokeWidth={i === 0 ? 2 : 1}
            strokeDasharray={i % 2 === 0 ? undefined : '4 6'}
          />
        ))}
        <circle cx="210" cy="210" r="18" fill="var(--accent-soft)" />
      </svg>
    </div>
  )
}

function RevealLine({ text, reduced }: { text: string; reduced: boolean }) {
  const { ref, seen } = useOnceInView<HTMLParagraphElement>('0px 0px -8% 0px')
  const words = text.split(' ')
  return (
    <p ref={ref} className="heading-2 reveal__line">
      {words.map((w, i) => (
        <span
          key={i}
          className="reveal__word"
          style={{
            opacity: reduced || seen ? 1 : 0.3,
            transitionDelay: reduced ? '0ms' : `${Math.min(i * 60, 600)}ms`,
          }}
        >
          {w}
          {i < words.length - 1 ? ' ' : ''}
        </span>
      ))}
    </p>
  )
}
