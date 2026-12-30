import type { ReactNode } from 'react'
import { ICONS } from './icons'
import { useOnceInView } from '../lib/ui'
import type { Content } from '../data/content'

interface SectionProps {
  id: string
  kicker: string
  title: string
  intro: string
  children: ReactNode
}

/** 统一的区块外壳：标题 + 导语 + 进入视口后一次性上浮淡入。 */
export function Section({ id, kicker, title, intro, children }: SectionProps) {
  const { ref, seen } = useOnceInView<HTMLElement>()
  return (
    <section
      id={id}
      ref={ref}
      className="section"
      style={{ opacity: seen ? 1 : 0, transform: seen ? 'none' : 'translateY(32px)' }}
    >
      <header className="section__head">
        <p className="kicker">{kicker}</p>
        <h2 className="heading-3 section__title">{title}</h2>
        <p className="body-3 section__intro">{intro}</p>
      </header>
      {children}
    </section>
  )
}

/** 带图标的卡片列表，供「目标」「能力边界」复用。 */
export function CardGrid({ items }: { items: Content['goal']['items'] }) {
  return (
    <div className="card-grid">
      {items.map((item) => {
        const Icon = ICONS[item.icon]
        return (
          <article className="card" key={item.title}>
            <div className="card__icon">
              <Icon size={22} aria-hidden="true" />
            </div>
            <h3 className="title-2 card__title">{item.title}</h3>
            <p className="body-3 card__body">{item.body}</p>
            {item.detail ? <p className="mono caption-4 card__detail">{item.detail}</p> : null}
          </article>
        )
      })}
    </div>
  )
}
