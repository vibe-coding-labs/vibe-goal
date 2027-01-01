import type { ReactNode } from 'react'
import { useOnceInView } from '../lib/ui'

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
