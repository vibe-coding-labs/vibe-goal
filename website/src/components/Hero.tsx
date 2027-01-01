import { ArrowRight, Check } from '@phosphor-icons/react'
import type { Content } from '../data/content'
import { OrbitScene } from './OrbitScene'

interface HeroProps {
  content: Content
  onPrimary: () => void
  onSecondary: () => void
}

/**
 * 首屏只说一件事：h1 是唯一的巨型标题，主句一句一行（默认无强调色的石墨渐变），
 * 第二句换陶土红、同字号读作它的落点。kicker 与徽标都降级到主标题的从属位置，
 * 不再与主张抢同一级视线。
 */
export function Hero({ content, onPrimary, onSecondary }: HeroProps) {
  return (
    <header className="hero">
      <div className="hero__copy">
        {/* 渐变只加在无强调色的主句上：强调句用纯色，才不会被渐变盖掉颜色。 */}
        <h1 className="heading-1 hero__headline">
          <span className="hero__line">
            {content.hero.headline.map((line) => (
              <span key={line}>{line}</span>
            ))}
          </span>
          <span className="hero__hl">{content.hero.highlight}</span>
        </h1>
        <p className="body-3 hero__sub">{content.hero.sub}</p>
        <div className="hero__ctas">
          <button type="button" className="btn btn--primary btn--xl" onClick={onPrimary}>
            {content.hero.primaryCta}
            <ArrowRight size={18} weight="bold" aria-hidden="true" />
          </button>
        </div>
        <div className="hero__foot">
          <p className="kicker hero__tagline">{content.hero.tagline}</p>
          <button type="button" className="hero__link title-3" onClick={onSecondary}>
            {content.hero.secondaryCta}
            <ArrowRight size={14} weight="bold" aria-hidden="true" />
          </button>
          <ul className="hero__badges">
            {content.hero.badges.map((b) => (
              <li key={b}>
                <Check size={13} weight="bold" aria-hidden="true" />
                {b}
              </li>
            ))}
          </ul>
        </div>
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
