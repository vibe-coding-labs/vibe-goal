import { ArrowRight, Check, Copy } from '@phosphor-icons/react'
import { useState } from 'react'
import { fillRepoUrl } from '../data/repo'
import type { Content } from '../data/content'

interface HeroProps {
  content: Content
  onPrimary: () => void
  onSecondary: () => void
  installCommand: string
}

export function Hero({ content, onPrimary, onSecondary, installCommand }: HeroProps) {
  const [copied, setCopied] = useState(false)
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(installCommand)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1600)
    } catch {
      setCopied(false)
    }
  }
  return (
    <header className="hero">
      <div className="hero__copy">
        <p className="kicker">{content.hero.tagline}</p>
        <h1 className="heading-1 hero__headline">{content.hero.headline}</h1>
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
            <li className="caption-3" key={b}>
              <Check size={13} weight="bold" aria-hidden="true" />
              {b}
            </li>
          ))}
        </ul>
      </div>

      <div className="hero__visual">
        <div className="term">
          <div className="term__bar">
            <span className="term__dot" aria-hidden="true" />
            <span className="term__dot" aria-hidden="true" />
            <span className="term__dot" aria-hidden="true" />
            <span className="term__title mono caption-4">{content.hero.termTitle}</span>
          </div>
          <div className="term__body mono caption-2">
            {content.hero.termLines.map((line, i) => (
              <div className={`term__line term__line--${line.kind}`} key={i}>
                <span className="term__sigil" aria-hidden="true">
                  {line.kind === 'cmd' ? '$' : line.kind === 'ask' ? '>' : ' '}
                </span>
                {line.text}
              </div>
            ))}
          </div>
        </div>
        <button type="button" className="copy" onClick={copy} aria-live="polite">
          {copied ? <Check size={15} weight="bold" /> : <Copy size={15} />}
          <span className="mono caption-4">{fillRepoUrl(installCommand)}</span>
        </button>
      </div>
    </header>
  )
}
