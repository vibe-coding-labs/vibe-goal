import type { Content } from '../data/content'
import { Section, useSectionLive } from './Section'
import { useOnceProgress } from '../lib/ui'

interface Props {
  section: Content['contrast']
}

/**
 * 痛点到结果的对照带：左边「没有它的样子」，右边「有它的样子」。
 * 两栏各 3 条大字，窄屏改单列、标签仍留在每栏顶部，
 * 让「同一个目标，两种下场」一眼能对上。
 */
export function Contrast({ section }: Props) {
  return (
    <Section
      id="contrast"
      className="section--contrast"
      kicker={section.kicker}
      claim={section.claim}
      title={section.title}
    >
      <div className="contrast">
        <div className="contrast__col contrast__col--without">
          <p className="title-2 contrast__label">
            <CrossMark />
            {section.withoutLabel}
          </p>
          <ul className="contrast__list">
            {section.without.map((line, i) => (
              <ContrastItem key={line} line={line} index={i} wants="without" />
            ))}
          </ul>
        </div>
        <div className="contrast__col contrast__col--with">
          <p className="title-2 contrast__label">
            <CheckMark />
            {section.withLabel}
          </p>
          <ul className="contrast__list">
            {section.with.map((line, i) => (
              <ContrastItem key={line} line={line} index={i} wants="with" />
            ))}
          </ul>
        </div>
      </div>
    </Section>
  )
}

/**
 * 对照带的一行：进视口后「没有它」那一栏被红线划掉，「有它」那一栏被绿线勾过。
 * 划线与勾线都从 0 长到 1，三条错开 180ms；减少动画时两样都直接是终态。
 */
function ContrastItem({ line, index, wants }: { line: string; index: number; wants: 'without' | 'with' }) {
  const p = useOnceProgress(useSectionLive(), 600, 400 + index * 180)
  return (
    <li className="heading-4 contrast__item">
      {line}
      {wants === 'without' ? (
        <i className="contrast__strike" aria-hidden="true" style={{ transform: `scaleX(${p})` }} />
      ) : (
        <i className="contrast__tick" aria-hidden="true" style={{ transform: `scale(${0.6 + 0.4 * p})`, opacity: p }} />
      )}
    </li>
  )
}

function CheckMark() {
  return (
    <svg width="14" height="14" viewBox="0 0 12 12" fill="none" aria-hidden="true">
      <path d="M2 6.4l2.6 2.6L10 3" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
    </svg>
  )
}

function CrossMark() {
  return (
    <svg width="14" height="14" viewBox="0 0 12 12" fill="none" aria-hidden="true">
      <path d="M3 3l6 6M9 3l-6 6" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
    </svg>
  )
}
