import type { Content } from '../data/content'
import { Section } from './Section'
import { useOnceInView } from '../lib/ui'

/** 「循环怎么转」：左半是滚动进入后自转的表盘，右半是三步节点，下方是一段真实终端输出。 */
export function Loop({ section }: { section: Content['loop'] }) {
  return (
    <Section id="goal" kicker={section.kicker} claim={section.claim} title={section.title} intro={section.intro}>
      <div className="loop">
        <Dial labels={section.steps.map((s) => s.title)} />
        <ol className="loop__steps">
          {section.steps.map((step, i) => (
            <li className="loop__step" key={step.title} data-index={i + 1}>
              <span className="loop__node mono">
                {String(i + 1).padStart(2, '0')}
              </span>
              <div className="loop__body">
                <h3 className="heading-5">{step.title}</h3>
                <p className="body-3">{step.body}</p>
              </div>
            </li>
          ))}
        </ol>
      </div>

      <div className="term loop__term">
        <div className="term__bar">
          <span className="term__dot" aria-hidden="true" />
          <span className="term__dot" aria-hidden="true" />
          <span className="term__dot" aria-hidden="true" />
          <span className="term__title mono caption-2">{section.termTitle}</span>
        </div>
        <div className="term__body mono title-3">
          {section.termLines.map((line, i) => (
            <div className={`term__line term__line--${line.kind}`} key={i}>
              <span className="term__sigil" aria-hidden="true">
                {line.kind === 'cmd' ? '$' : line.kind === 'ask' ? '>' : ' '}
              </span>
              {line.text}
            </div>
          ))}
        </div>
      </div>
    </Section>
  )
}

const R = 104
const C = Math.round(2 * Math.PI * R)

/** 表盘：进视口后环线在 2.4s 内画满，同时三个标签轮转，外圈光点持续绕行。 */
function Dial({ labels }: { labels: string[] }) {
  const { ref, seen } = useOnceInView<HTMLDivElement>('0px 0px -10% 0px')
  return (
    <div ref={ref} className={`dial ${seen ? 'is-running' : ''}`} aria-hidden="true">
      <svg viewBox="0 0 260 260" className="dial__svg">
        <circle cx="130" cy="130" r={R} className="dial__track" />
        <circle
          cx="130"
          cy="130"
          r={R}
          className="dial__fill"
          strokeDasharray={C}
          strokeDashoffset={C}
          style={{ ['--c' as string]: `${C}` }}
        />
        <g className="dial__orbit">
          <circle cx="130" cy="26" r="5" className="dial__dot" />
          <circle cx="130" cy="234" r="3" className="dial__dot dial__dot--small" />
        </g>
      </svg>
      <div className="dial__center">
        {labels.map((label, i) => (
          <span className="dial__label mono" style={{ animationDelay: `${i * 0.8}s` }} key={label}>
            {label}
          </span>
        ))}
        <span className="dial__cap mono cursor__hint" aria-hidden="true">01 → 02 → 03</span>
      </div>
    </div>
  )
}
