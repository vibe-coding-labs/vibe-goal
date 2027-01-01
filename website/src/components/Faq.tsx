import { CaretDown } from '@phosphor-icons/react'
import type { Content } from '../data/content'
import { Section } from './Section'

export function Faq({ section }: { section: Content['faq'] }) {
  return (
    <Section id="faq" kicker={section.kicker} claim={section.claim} title={section.title} intro="">
      <div className="faq">
        {section.items.map((item) => (
          <details className="faq__item" key={item.q}>
            <summary className="faq__q">
              <span className="title-1">{item.q}</span>
              <CaretDown className="faq__caret" size={18} aria-hidden="true" />
            </summary>
            <p className="body-3 faq__a">{item.a}</p>
          </details>
        ))}
      </div>
    </Section>
  )
}
