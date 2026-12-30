import type { Content } from '../data/content'
import { Section } from './Section'

export function Evidence({ section }: { section: Content['evidence'] }) {
  return (
    <Section id="evidence" kicker={section.kicker} title={section.title} intro={section.intro}>
      <div className="metrics">
        {section.metrics.map((m) => (
          <div className="metric" key={m.label}>
            <p className="metric__value mono">
              {m.value}
              {m.unit ? <span className="metric__unit">{m.unit}</span> : null}
            </p>
            <p className="title-3 metric__label">{m.label}</p>
            <p className="caption-5 metric__note">{m.note}</p>
          </div>
        ))}
      </div>
      <div className="ledger">
        <p className="title-4 ledger__title">{section.ledgerTitle}</p>
        <div className="ledger__rows">
          {section.ledgerRows.map((row) => (
            <div className="ledger__row" key={row.gate}>
              <span className={`gate gate--${row.gate} mono caption-3`}>{row.gate}</span>
              <span className="body-6 ledger__when">{row.when}</span>
              <span className="mono caption-4 ledger__effect">{row.effect}</span>
            </div>
          ))}
        </div>
      </div>
      <p className="mono caption-4 evidence__foot">{section.footnote}</p>
    </Section>
  )
}
