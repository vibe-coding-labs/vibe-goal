import { ArrowRight, Check } from '@phosphor-icons/react'
import type { Content } from '../data/content'
import { OrbitScene } from './OrbitScene'

interface HeroProps {
  content: Content
  onPrimary: () => void
  onSecondary: () => void
}

export function Hero({ content, onPrimary, onSecondary }: HeroProps) {
  return (
    <header className="hero">
      <div className="hero__copy">
        <p className="kicker">{content.hero.tagline}</p>
        <h1 className="heading-1 hero__headline">
          {content.hero.headline.map((line) => (
            <span key={line}>{line}</span>
          ))}
        </h1>
        <p className="body-3 hero__sub">{content.hero.sub}</p>
        <div className="hero__ctas">
          <button type="button" className="btn btn--primary" onClick={onPrimary}>
            {content.hero.primaryCta}
            <ArrowRight size={16} weight="bold" aria-hidden="true" />
          </button>
          <button type="button" className="btn btn--ghost" onClick={onSecondary}>
            {content.hero.secondaryCta}
          </button>
        </div>
        <ul className="hero__badges">
          {content.hero.badges.map((b) => (
            <li key={b}>
              <Check size={13} weight="bold" aria-hidden="true" />
              {b}
            </li>
          ))}
        </ul>
      </div>

      <div className="hero__visual">
        <OrbitScene
          core={content.hero.scene.core}
          coreNote={content.hero.scene.coreNote}
          ringLabel={content.hero.scene.ringLabel}
          cards={content.hero.scene.cards}
        />
      </div>
    </header>
  )
}
