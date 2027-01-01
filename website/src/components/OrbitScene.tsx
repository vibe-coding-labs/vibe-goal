import type { CSSProperties } from 'react'
import type { OrbitCard } from '../data/content'

interface Props {
  /** 场景中心：证据门禁 */
  core: string
  coreNote: string
  ringLabel: string
  cards: OrbitCard[]
}

/** 6 张任务卡在倾斜平面上的位置：圆心环绕，角度固定，避免运行时计算布局。 */
const ANGLES = [-90, -30, 30, 90, 150, 210]

interface CardStyle extends CSSProperties {
  '--x': string
  '--y': string
  '--nx': string
  '--ny': string
  '--z': string
}

/**
 * Hero 视觉主体：CSS 3D 的「任务轨道」。
 * 一张倾斜的平面 + 环绕的任务卡 + 悬浮在前的证据核；整组缓慢摆动（reduce 时静止）。
 */
export function OrbitScene({ core, coreNote, ringLabel, cards }: Props) {
  return (
    <div className="orbit">
      <div className="orbit__stage">
        <div className="orbit__plane" aria-hidden="true" />
        {cards.map((card, i) => {
          const angle = ((ANGLES[i] ?? 0) * Math.PI) / 180
          // 归一化到 -1..1，具体像素半径由 CSS 的 --orbit-r 决定（随视口收放）
          const nx = Math.cos(angle).toFixed(3)
          const ny = Math.sin(angle).toFixed(3)
          const z = card.state === 'active' ? 34 : card.state === 'done' ? 18 : 6
          const style: CardStyle = {
            '--x': `calc(50% + var(--nx) * var(--orbit-r))`,
            '--y': `calc(50% + var(--ny) * var(--orbit-r))`,
            '--nx': nx,
            '--ny': ny,
            '--z': `${z}px`,
          }
          return (
            <div key={card.id} className="orbit__card" data-state={card.state} style={style}>
              <span className="orbit__card-id mono">{card.id}</span>
              <span className="orbit__card-title">{card.title}</span>
            </div>
          )
        })}
        <div className="orbit__core">
          <svg width="26" height="26" viewBox="0 0 24 24" fill="none" aria-hidden="true">
            <circle cx="12" cy="12" r="9" stroke="currentColor" strokeWidth="1.6" />
            <path d="M8.2 12.3l2.3 2.3 5.3-5.4" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
          </svg>
          <span className="orbit__core-label">{core}</span>
          <span className="orbit__core-note">{coreNote}</span>
        </div>
      </div>
      <span className="orbit__tag mono" aria-hidden="true">
        {ringLabel}
      </span>
    </div>
  )
}
