import type { Content } from '../data/content'

interface Props {
  section: Content['limits']
}

/** 「它能做到什么，又拒绝什么」：三道门禁，每道门都是一个「认 / 不认」的对比对。 */
export function Limits({ section }: Props) {
  return (
    <section id="limits" className="section section--limits">
      <header className="section__head">
        <p className="kicker">{section.kicker}</p>
        <h2 className="heading-3 section__title">{section.title}</h2>
        <p className="body-3 section__intro">{section.intro}</p>
      </header>

      <div className="gate-list">
        {section.gates.map((gate, i) => (
          <article className="gate-card" key={gate.name}>
            <div className="gate-card__badge" aria-hidden="true">
              <GateGlyph index={i} />
            </div>
            <div>
              <div className="gate-card__head">
                <h3 className="title-2 gate-card__name">{gate.name}</h3>
                <span className="mono gate-card__rounds">{gate.rounds}</span>
              </div>
              <div className="verdict">
                <div className="verdict__cell verdict__cell--accept">
                  <span className="verdict__tag verdict__tag--accept">
                    <CheckMark />
                    {section.accepted}
                  </span>
                  <span className="verdict__text mono">{gate.accepted}</span>
                </div>
                <div className="verdict__cell verdict__cell--reject">
                  <span className="verdict__tag verdict__tag--reject">
                    <CrossMark />
                    {section.rejected}
                  </span>
                  <span className="verdict__text verdict__text--reject mono">{gate.rejected}</span>
                </div>
              </div>
              <p className="gate-card__rule">{gate.rule}</p>
            </div>
          </article>
        ))}
      </div>

      <aside className="refusals">
        <p className="title-4 refusals__title">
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
    </section>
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
