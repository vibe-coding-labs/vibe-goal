import type { Content } from '../data/content'
import { Section, useSectionLive } from './Section'
import { MetricGlyph } from './MetricGlyph'
import { MetricValue } from './MetricValue'
import { useOnceProgress } from '../lib/ui'

export function Evidence({ section }: { section: Content['evidence'] }) {
  return (
    <Section id="evidence" kicker={section.kicker} claim={section.claim} title={section.title} intro={section.intro}>
      <div className="metrics">
        {section.metrics.map((m) => (
          <article className="metric" key={m.label}>
            <MetricGlyph kind={m.glyph} count={m.count} />
            <MetricValue value={m.value} unit={m.unit} />
            <p className="title-3 metric__label">{m.label}</p>
            <p className="body-3 metric__note">{m.note}</p>
          </article>
        ))}
      </div>

      <div className="ladder">
        <p className="title-3 ladder__title">{section.ladderTitle}</p>
        <div className="ladder__rows">
          {section.ladder.map((row, i) => (
            <LadderRow key={row.tier} row={row} index={i} />
          ))}
        </div>
      </div>

      <p className="mono title-3 evidence__foot">{section.footnote}</p>
    </Section>
  )
}

/** 门控阶梯的一行：三颗门槛点依次亮到该档要求的轮数（1 / 2 / 3），不要求的那几颗留空。 */
function LadderRow({ row, index }: { row: Content['evidence']['ladder'][number]; index: number }) {
  const p = useOnceProgress(useSectionLive(), 500, 300 + index * 200)
  return (
    <div className="ladder__row">
      <span className={`ladder__tier mono ladder__tier--${row.tier}`}>{row.tier}</span>
      <span className="ladder__condition">{row.condition}</span>
      <span className="ladder__bar" aria-hidden="true">
        {Array.from({ length: 3 }, (_, i) => {
          const on = i < row.rounds
          // 每颗点在 0.15 的进度里点亮，三颗正好铺满整段时间。
          const lit = on ? Math.min(1, Math.max(0, (p * row.rounds - i) * 3)) : 0
          return (
            <span
              key={i}
              className={`ladder__pip ${lit > 0 ? `ladder__pip--on ${row.tier}` : ''}`}
              style={{ opacity: on ? 0.25 + 0.75 * lit : 1, transform: on ? `scale(${0.7 + 0.3 * lit})` : 'none' }}
            />
          )
        })}
        <span className="ladder__rounds mono">{row.rounds}×</span>
      </span>
    </div>
  )
}
