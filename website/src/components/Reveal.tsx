import { useOnceInView, usePrefersReducedMotion } from '../lib/ui'

interface Props {
  lines: string[]
}

/**
 * 大字揭示：进入视口后按阅读顺序逐词点亮。
 * 每段文字是自身的观察目标，所以两行会依次被激活；减少动画时直接显示全文。
 */
export function Reveal({ lines }: Props) {
  const reduced = usePrefersReducedMotion()
  return (
    <section className="reveal" aria-label="tagline">
      {lines.map((line, i) => (
        <RevealLine key={i} text={line} reduced={reduced} />
      ))}
    </section>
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
            opacity: reduced || seen ? 1 : 0.28,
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
