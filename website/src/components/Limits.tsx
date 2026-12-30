import type { Content } from '../data/content'
import { ICONS } from './icons'

interface Props {
  section: Content['limits']
}

/** 「能做到什么 / 拒绝什么」：每条能力都带一个「它拒绝的捷径」反例。 */
export function Limits({ section }: Props) {
  return (
    <section id="limits" className="section section--limits">
      <header className="section__head">
        <p className="kicker">{section.kicker}</p>
        <h2 className="heading-3 section__title">{section.title}</h2>
        <p className="body-3 section__intro">{section.intro}</p>
        <div className="limits__legend">
          <span className="limits__tag limits__tag--can">{section.can}</span>
          <span className="limits__tag limits__tag--cannot">{section.cannot}</span>
        </div>
      </header>
      <div className="limits__grid">
        {section.items.map((item) => {
          const Icon = ICONS[item.icon]
          return (
            <article className="limit" key={item.title}>
              <div className="limit__head">
                <div className="limit__icon">
                  <Icon size={20} aria-hidden="true" />
                </div>
                <h3 className="title-2 limit__title">{item.title}</h3>
              </div>
              <p className="body-3 limit__body">{item.body}</p>
              {item.detail ? <p className="mono caption-4 limit__detail">{item.detail}</p> : null}
            </article>
          )
        })}
      </div>
    </section>
  )
}
