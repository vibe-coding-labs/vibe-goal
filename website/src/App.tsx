import { useEffect, useMemo, useState } from 'react'
import { ArrowRight, GithubLogo } from '@phosphor-icons/react'
import { CONTENT, detectLang, type Lang } from './data/content'
import { REPO_URL } from './data/repo'
import { browserLanguages, readLangPref, writeLangPref } from './lib/ui'
import { GitHubBadge } from './components/GitHubBadge'
import { Hero } from './components/Hero'
import { Reveal } from './components/Reveal'
import { Loop } from './components/Loop'
import { Contrast } from './components/Contrast'
import { Limits } from './components/Limits'
import { Evidence } from './components/Evidence'
import { Install } from './components/Install'
import { Faq } from './components/Faq'

function applyMeta(lang: Lang) {
  const c = CONTENT[lang]
  document.documentElement.lang = c.htmlLang
  document.title = c.meta.title
  const desc = document.querySelector('meta[name="description"]')
  if (desc) desc.setAttribute('content', c.meta.description)
}

export function App() {
  const [lang, setLang] = useState<Lang>(() => {
    const pref = readLangPref()
    return pref === 'auto' ? detectLang(browserLanguages()) : pref
  })
  const c = useMemo(() => CONTENT[lang], [lang])

  useEffect(() => {
    applyMeta(lang)
  }, [lang])

  const switchLang = (next: Lang) => {
    writeLangPref(next)
    setLang(next)
  }

  const scrollTo = (id: string) => {
    document.getElementById(id)?.scrollIntoView({ behavior: 'smooth', block: 'start' })
  }

  return (
    <>
      <a className="skip" href="#main">
        {lang === 'zh' ? '跳到正文' : 'Skip to content'}
      </a>

      <GitHubBadge label={c.repoLabel} staleHint={lang === 'zh' ? '缓存数据，稍后刷新' : 'cached value, will refresh'} />

      <nav className="nav" aria-label="sections">
        <a className="nav__brand mono" href="#top">
          <span className="nav__mark" aria-hidden="true">
            ✓
          </span>
          vibe-goal
        </a>
        <div className="nav__links">
          <a className="title-3" href="#goal">
            {c.nav.goal}
          </a>
          <a className="title-3" href="#limits">
            {c.nav.limits}
          </a>
          <a className="title-3" href="#evidence">
            {c.nav.evidence}
          </a>
          <a className="title-3" href="#install">
            {c.nav.install}
          </a>
        </div>
        <div className="nav__lang" role="group" aria-label="language">
          <button
            type="button"
            className={`nav__lang-btn title-3 ${lang === 'en' ? 'is-active' : ''}`}
            onClick={() => switchLang('en')}
            aria-pressed={lang === 'en'}
          >
            EN
          </button>
          <button
            type="button"
            className={`nav__lang-btn title-3 ${lang === 'zh' ? 'is-active' : ''}`}
            onClick={() => switchLang('zh')}
            aria-pressed={lang === 'zh'}
          >
            中文
          </button>
        </div>
      </nav>

      <main id="main">
        <div id="top" />
        <div className="shell">
          <Hero
            content={c}
            onPrimary={() => scrollTo('install')}
            onSecondary={() => scrollTo('goal')}
          />
        </div>

        <Reveal lines={c.hero.reveal} />

        <div className="shell">
          <Loop section={c.loop} />

          <Contrast section={c.contrast} />

          <Limits section={c.limits} />

          <Evidence section={c.evidence} />

          <Install section={c.install} />

          <Faq section={c.faq} />
        </div>

        <section className="final">
          <Rings />
          <div className="shell final__inner">
            <p className="kicker">{c.final.kicker}</p>
            <h2 className="heading-2 final__claim">{c.final.claim}</h2>
            <h3 className="heading-4 final__title">{c.final.title}</h3>
            <div className="final__ctas">
              <a className="btn btn--primary" href={REPO_URL} target="_blank" rel="noreferrer noopener">
                <GithubLogo size={18} weight="fill" aria-hidden="true" />
                {c.final.cta}
              </a>
              <button type="button" className="btn btn--ghost" onClick={() => scrollTo('install')}>
                {c.install.kicker}
                <ArrowRight size={16} weight="bold" aria-hidden="true" />
              </button>
            </div>
          </div>
        </section>
      </main>

      <footer className="footer">
        <div className="shell footer__inner">
          <p className="caption-2 footer__line">{c.footer.line}</p>
          <ul className="footer__links">
            {c.footer.links.map((l) => (
              <li key={l.href}>
                <a className="caption-2" href={l.href} target="_blank" rel="noreferrer noopener">
                  {l.label}
                </a>
              </li>
            ))}
            <li>
              <a className="caption-2" href={`${REPO_URL}/blob/main/LICENSE`} target="_blank" rel="noreferrer noopener">
                MIT
              </a>
            </li>
          </ul>
        </div>
      </footer>
    </>
  )
}

/** 结尾 CTA 的装饰：半圈虚线轨道，暗示「目标还在绕圈」。 */
function Rings() {
  return (
    <div className="final__rings" aria-hidden="true">
      <svg width="420" height="420" viewBox="0 0 420 420" fill="none">
        <circle cx="210" cy="210" r="180" stroke="var(--line-strong)" strokeWidth="1" strokeDasharray="6 8" />
        <circle cx="210" cy="210" r="120" stroke="var(--accent)" strokeWidth="1.5" opacity="0.6" />
        <circle cx="210" cy="30" r="6" fill="var(--accent)" />
        <circle cx="330" cy="210" r="4" fill="var(--gold)" />
      </svg>
    </div>
  )
}
