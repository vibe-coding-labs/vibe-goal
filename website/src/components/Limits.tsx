import type { Content } from '../data/content'
import { Section, useSectionLive } from './Section'
import { useOnceProgress } from '../lib/ui'

interface Props {
  section: Content['limits']
}

/** 「它能做到什么，又拒绝什么」：三道门禁，每道门都是一个「认 / 不认」的对比对。 */
export function Limits({ section }: Props) {
  return (
    <Section
      id="limits"
      className="section--limits"
      kicker={section.kicker}
      claim={section.claim}
      title={section.title}
      intro={section.intro}
    >

      <div className="gate-list">
        {section.gates.map((gate, i) => (
          <GateCard
            key={gate.name}
            index={i}
            gate={gate}
            accepted={section.accepted}
            rejected={section.rejected}
          />
        ))}
      </div>

      <aside className="refusals">
        <p className="title-3 refusals__title">
          <CrossMark />
          {section.refusalTitle}
        </p>
        <ul>
          {section.refusals.map((r) => (
            <li key={r}>
              <CrossMark />
              <span className="mono">{r}</span>
            </li>
          ))}
        </ul>
      </aside>
    </Section>
  )
}

/**
 * 一道门：门牌行（编号 / 门名 / 图标）+「认 / 不认」裁决对。
 * 进视口后三个节拍依次发生：编号盖章 → 认的那格落下对勾、被拒的那格盖章划掉 → 规则浮出。
 * 减少动画时三样都直接停在终态。
 */
function GateCard({
  index,
  gate,
  accepted,
  rejected,
}: {
  index: number
  gate: Content['limits']['gates'][number]
  accepted: string
  rejected: string
}) {
  const live = useSectionLive()
  const acceptProgress = useOnceProgress(live, 700, 500 + index * 150)
  const rejectProgress = useOnceProgress(live, 700, 1000 + index * 150)
  return (
    <article className="gate-card">
      <div className="gate-card__top">
        {/* 大字号门牌：三道门是这一屏唯一的视觉主体，编号 48px 压在最上面。 */}
        <span className="mono heading-2 gate-card__num">
          {String(index + 1).padStart(2, '0')}
        </span>
        <div className="gate-card__id">
          <h3 className="heading-4 gate-card__name">{gate.name}</h3>
          <span className="mono caption-2 gate-card__rounds">{gate.rounds}</span>
        </div>
        <div className="gate-card__badge" aria-hidden="true">
          <GateGlyph index={index} />
        </div>
      </div>
      <div className="gate-card__grid">
        <div className="verdict">
          <div className="verdict__cell verdict__cell--accept">
            <span className="verdict__tag verdict__tag--accept">
              <CheckMark />
              {accepted}
            </span>
            <span className="verdict__text mono">{gate.accepted}</span>
            {/* 对勾进度条：认出证据时从左长到右。 */}
            <span className="gate-strike gate-strike--accept" aria-hidden="true">
              <i style={{ transform: `scaleX(${acceptProgress})` }} />
            </span>
          </div>
          <div className="verdict__cell verdict__cell--reject">
            <span className="verdict__tag verdict__tag--reject">
              <CrossMark />
              {rejected}
            </span>
            <span className="verdict__text verdict__text--reject mono">{gate.rejected}</span>
            {/* 盖住的红色斜章：拒绝时压下来。 */}
            <span
              className="gate-stamp"
              aria-hidden="true"
              style={{ opacity: rejectProgress, transform: `rotate(-8deg) scale(${0.82 + 0.18 * rejectProgress})` }}
            >
              <CrossMark />
            </span>
          </div>
        </div>
        <p className="gate-card__rule">{gate.rule}</p>
      </div>
    </article>
  )
}

/** 每道门一个小图标：锚点 / 循环箭头 / 台阶。 */
function GateGlyph({ index }: { index: number }) {
  return (
    <svg width="26" height="26" viewBox="0 0 26 26" fill="none" aria-hidden="true">
      {index === 0 ? (
        <>
          <circle cx="13" cy="13" r="9.5" stroke="currentColor" strokeWidth="1.6" />
          <path d="M8.6 13.4l2.4 2.4 5.6-5.8" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
          <circle cx="20.5" cy="5.5" r="2" fill="currentColor" />
        </>
      ) : null}
      {index === 1 ? (
        <>
          <path d="M6 9a8 8 0 0 1 14.6-1.6" stroke="currentColor" strokeWidth="1.8" fill="none" />
          <path d="M20.6 6.6l.6 4-4 .4" stroke="currentColor" strokeWidth="1.8" fill="none" />
          <path d="M20 17a8 8 0 0 1-14.6 1.6" stroke="currentColor" strokeWidth="1.8" fill="none" />
          <path d="M5.4 19.4l-.6-4 4-.4" stroke="currentColor" strokeWidth="1.8" fill="none" />
        </>
      ) : null}
      {index === 2 ? (
        <>
          <path d="M5 18h5v-5h5v-5h5" stroke="currentColor" strokeWidth="1.8" fill="none" />
          <circle cx="20" cy="7.5" r="2" fill="currentColor" />
        </>
      ) : null}
    </svg>
  )
}

function CheckMark() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true">
      <path d="M2 6.4l2.6 2.6L10 3" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
    </svg>
  )
}

function CrossMark() {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden="true">
      <path d="M3 3l6 6M9 3l-6 6" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
    </svg>
  )
}
