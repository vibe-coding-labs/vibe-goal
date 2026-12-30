import { useEffect, useState } from 'react'
import { GithubLogo, Star } from '@phosphor-icons/react'
import { REPO_URL } from '../data/repo'
import { loadStars, browserDeps, type StarResult } from '../lib/github'
import { formatCount } from '../lib/format'

interface Props {
  label: string
  /** 缓存过期降级时的提示文案 */
  staleHint: string
}

type Phase = 'loading' | 'ready' | 'hidden'

/**
 * 右上角 GitHub 徽标：贴住屏幕右上边缘，点击打开仓库。
 * star 数在线取数，1 小时内复用缓存；失败/限流时显示过期缓存并提示；无数据时只显示图标。
 */
export function GitHubBadge({ label, staleHint }: Props) {
  const [phase, setPhase] = useState<Phase>('loading')
  const [result, setResult] = useState<StarResult | null>(null)

  useEffect(() => {
    let alive = true
    const deps = { ...browserDeps(), now: () => Date.now() }
    loadStars(deps)
      .then((r) => {
        if (!alive) return
        setResult(r)
        setPhase(r.stars === null ? 'hidden' : 'ready')
      })
      .catch(() => {
        if (!alive) return
        setPhase('hidden')
      })
    return () => {
      alive = false
    }
  }, [])

  const stars = phase === 'ready' ? result?.stars ?? null : null

  return (
    <a
      className="gh-badge"
      href={REPO_URL}
      target="_blank"
      rel="noreferrer noopener"
      aria-label={
        phase === 'ready' && stars !== null ? `${label} · ${formatCount(stars)} stars` : label
      }
      title={result?.stale ? staleHint : label}
    >
      <GithubLogo className="gh-badge__logo" size={22} weight="fill" aria-hidden="true" />
      {phase === 'loading' ? (
        <span className="gh-badge__skeleton" aria-hidden="true" />
      ) : stars !== null ? (
        <span className="gh-badge__stars">
          <Star size={13} weight="fill" aria-hidden="true" />
          <span className="gh-badge__count">{formatCount(stars)}</span>
          {result?.stale ? (
            <span className="gh-badge__stale" title={staleHint} aria-label={staleHint}>
              cached
            </span>
          ) : null}
        </span>
      ) : null}
    </a>
  )
}
