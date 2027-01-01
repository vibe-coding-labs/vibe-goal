import type { Content } from '../data/content'
import { Section } from './Section'
import { MetricGlyph } from './MetricGlyph'

export function Evidence({ section }: { section: Content['evidence'] }) {
  return (
    <Section id="evidence" kicker={section.kicker} title={section.title} intro={section.intro}>
      <div className="metrics">
        {section.metrics.map((m) => (
          <article className="metric" key={m.label}>
            <MetricGlyph kind={m.glyph} count={m.count} />
            <p className="metric__value mono">
              {m.value}
              {m.unit ? <span className="metric__unit">{m.unit}</span> : null}
            </p>
            <p className="title-4 metric__label">{m.label}</p>
            <p className="caption-5 metric__note">{m.note}</p>
          </article>
        ))}
      </div>

      <div className="ladder">
        <p className="title-4 ladder__title">{section.ladderTitle}</p>
        <div className="ladder__rows">
          {section.ladder.map((row) => (
            <div className="ladder__row" key={row.tier}>
              <span className={`ladder__tier mono ladder__tier--${row.tier}`}>{row.tier}</span>
              <span className="ladder__condition">{row.condition}</span>
              <span className="ladder__bar" aria-hidden="true">
                {Array.from({ length: 3 }, (_, i) => (
                  <span
                    key={i}
                    className={`ladder__pip ${i < row.rounds ? `ladder__pip--on ${row.tier}` : ''}`}
                  />
                ))}
                <span className="ladder__rounds mono">{row.rounds}×</span>
              </span>
            </div>
          ))}
        </div>
      </div>

      <p className="mono caption-4 evidence__foot">{section.footnote}</p>
    </Section>
  )
}
