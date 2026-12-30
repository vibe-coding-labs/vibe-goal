import { useEffect, useRef, useState } from 'react'

/** 语言状态：默认跟随浏览器，手动切换后记住选择（localStorage 不可用时静默）。 */
export type LangPref = 'auto' | 'en' | 'zh'

const LANG_KEY = 'vibe-goal:lang'

export function readLangPref(): LangPref {
  try {
    const v = localStorage.getItem(LANG_KEY)
    if (v === 'en' || v === 'zh' || v === 'auto') return v
  } catch {
    /* 忽略：隐私模式 */
  }
  return 'auto'
}

export function writeLangPref(pref: LangPref): void {
  try {
    localStorage.setItem(LANG_KEY, pref)
  } catch {
    /* 忽略 */
  }
}

export function browserLanguages(): string[] {
  if (typeof navigator === 'undefined') return []
  const langs = navigator.languages?.length ? navigator.languages : [navigator.language]
  return langs.filter((l): l is string => typeof l === 'string' && l.length > 0)
}

/** 元素进入视口一次后返回 true；不支持 IntersectionObserver 或用户要求减少动画时直接 true。 */
export function useOnceInView<T extends Element>(rootMargin = '0px 0px -12% 0px') {
  const ref = useRef<T | null>(null)
  const [seen, setSeen] = useState(false)

  useEffect(() => {
    const el = ref.current
    if (!el || seen) return
    if (typeof IntersectionObserver === 'undefined') {
      setSeen(true)
      return
    }
    const io = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          // 已滚过但从未交叠（例如锚点跳转直接落到页面底部）也视为已显示
          if (entry.isIntersecting || entry.boundingClientRect.top < 0) {
            setSeen(true)
            io.disconnect()
          }
        }
      },
      { rootMargin, threshold: 0.12 },
    )
    io.observe(el)
    // 挂载时已经在视口里（或在上方）时立即显示，避免首屏之外的空白
    if (el.getBoundingClientRect().top < window.innerHeight) setSeen(true)
    return () => io.disconnect()
  }, [seen, rootMargin])

  return { ref, seen }
}

export function usePrefersReducedMotion(): boolean {
  const [reduced, setReduced] = useState(false)
  useEffect(() => {
    if (typeof window.matchMedia !== 'function') return
    const mq = window.matchMedia('(prefers-reduced-motion: reduce)')
    const update = () => setReduced(mq.matches)
    update()
    mq.addEventListener('change', update)
    return () => mq.removeEventListener('change', update)
  }, [])
  return reduced
}
