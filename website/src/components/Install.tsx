import { useState } from 'react'
import { ArrowRight, Check, Copy } from '@phosphor-icons/react'
import { fillRepoUrl, REPO_URL } from '../data/repo'
import type { Content } from '../data/content'
import { Section } from './Section'

export function Install({ section }: { section: Content['install'] }) {
  const [copied, setCopied] = useState(false)
  const command = fillRepoUrl(section.command)
  // 屏幕上是折行排版，剪贴板里仍是同一条单行命令，粘到终端就能直接跑。
  const plain = command.split('\n').join(' ')
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(plain)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1600)
    } catch {
      setCopied(false)
    }
  }
  return (
    <Section id="install" kicker={section.kicker} claim={section.claim} title={section.title} intro={section.intro}>
      <div className="install">
        <div className="install__cmd">
          {/* 命令行按源文本里的换行拆成多行；复制的是同一条命令（换行会被 shell 接受）。 */}
          <span className="mono title-3 install__text">
            {command.split('\n').map((line) => (
              <span className="install__line" key={line}>
                {line}
              </span>
            ))}
          </span>
          <button type="button" className="copy copy--inline" onClick={copy} aria-live="polite">
            {copied ? <Check size={15} weight="bold" /> : <Copy size={15} />}
            <span className="body-4">{copied ? section.copied : section.copy}</span>
          </button>
        </div>
        <ol className="install__track">
          {section.steps.map((s, i) => (
            <li key={s} className="install__step">
              <span className="install__num mono">{String(i + 1).padStart(2, '0')}</span>
              <span>{s}</span>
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
