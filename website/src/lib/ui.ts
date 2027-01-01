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

/**
 * 一次性播放的进度：进入视口后从 0 涨到 1（缓动），只播一次。
 * 减少动画、或环境没有 requestAnimationFrame 时直接返回 1（停在终态、不留过渡）。
 */
export function useOnceProgress(active: boolean, durationMs = 900, delayMs = 0) {
  const reduced = usePrefersReducedMotion()
  const [p, setP] = useState(0)
  const [done, setDone] = useState(false)

  useEffect(() => {
    if (done || !active) return
    if (reduced || typeof requestAnimationFrame !== 'function' || durationMs <= 0) {
      setP(1)
      setDone(true)
      return
    }
    let raf = 0
    let start = 0
    const ease = (t: number) => 1 - (1 - t) ** 3
    const tick = (now: number) => {
      if (!start) start = now
      const el = now - start - delayMs
      if (el < 0) {
        raf = requestAnimationFrame(tick)
        return
      }
      const t = Math.min(1, el / durationMs)
      setP(ease(t))
      if (t < 1) {
        raf = requestAnimationFrame(tick)
      } else {
        setDone(true)
      }
    }
    raf = requestAnimationFrame(tick)
    return () => {
      setDone(true)
      cancelAnimationFrame(raf)
    }
  }, [active, done, reduced, durationMs, delayMs])

  return p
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
