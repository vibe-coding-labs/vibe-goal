import type { ReactNode } from 'react'
import { createContext, useContext } from 'react'
import { useOnceInView, usePrefersReducedMotion } from '../lib/ui'

/** 区块是否已经在视口里（减少动画时恒为 true）。可视化按这个信号开始播放一次。 */
const SectionLiveContext = createContext(false)

export function useSectionLive(): boolean {
  return useContext(SectionLiveContext)
}

interface SectionProps {
  id: string
  kicker: string
  /** 传单式大字主张：一句断言，48px 起，区块的第一视觉焦点。 */
  claim: string
  title: string
  intro?: string
  /** 额外装饰类（如 section--contrast 的分栏底色）。 */
  className?: string
  children: ReactNode
}

/**
 * 统一的区块外壳：认领一句大字主张（heading-2，48px）+ 标题（heading-4）+ 导语，
 * 进视口后一次性上浮淡入。主张比标题重一档，扫读时先看到「这个区块在说什么」。
 */
export function Section({ id, kicker, claim, title, intro = '', className = '', children }: SectionProps) {
  const { ref, seen } = useOnceInView<HTMLElement>()
  const reduced = usePrefersReducedMotion()
  // 进视口后整块亮起：里面的数据可视化按这个信号各自播一次。
  const live = seen || reduced
  return (
    <section
      id={id}
      ref={ref}
      className={`section ${live ? 'is-live' : ''} ${className}`.trim()}
      style={{ opacity: live ? 1 : 0, transform: live ? 'none' : 'translateY(32px)' }}
    >
      <SectionLiveContext.Provider value={live}>
        <header className="section__head">
          <p className="kicker">{kicker}</p>
          <h2 className="heading-2 section__claim">{claim}</h2>
          <h3 className="heading-4 section__title">{title}</h3>
          {intro ? <p className="body-3 section__intro">{intro}</p> : null}
        </header>
        {children}
      </SectionLiveContext.Provider>
    </section>
  )
}
