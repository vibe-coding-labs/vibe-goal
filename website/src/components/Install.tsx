import { useState } from 'react'
import { ArrowRight, Check, Copy } from '@phosphor-icons/react'
import { fillRepoUrl, REPO_URL } from '../data/repo'
import type { Content } from '../data/content'
import { Section } from './Section'

export function Install({ section }: { section: Content['install'] }) {
  const [copied, setCopied] = useState(false)
  const command = fillRepoUrl(section.command)
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(command)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1600)
    } catch {
      setCopied(false)
    }
  }
  return (
    <Section id="install" kicker={section.kicker} title={section.title} intro={section.intro}>
      <div className="install">
        <div className="install__cmd">
          <span className="mono caption-2 install__text">{command}</span>
          <button type="button" className="copy copy--inline" onClick={copy} aria-live="polite">
            {copied ? <Check size={15} weight="bold" /> : <Copy size={15} />}
            <span className="caption-5">{copied ? 'copied' : 'copy'}</span>
          </button>
        </div>
        <ol className="install__steps">
          {section.steps.map((s, i) => (
            <li key={s} className="body-3">
              <span className="mono caption-3 install__num">{String(i + 1).padStart(2, '0')}</span>
              {s}
            </li>
          ))}
        </ol>
        <a className="link-btn" href={`${REPO_URL}#install`} target="_blank" rel="noreferrer noopener">
          {section.docsLink}
          <ArrowRight size={15} weight="bold" aria-hidden="true" />
        </a>
      </div>
    </Section>
  )
}
