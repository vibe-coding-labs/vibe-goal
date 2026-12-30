import { render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { CACHE_KEY } from '../lib/github'
import { GitHubBadge } from '../components/GitHubBadge'
import { formatStars } from '../lib/format'

const NOW = 1_800_000_000_000

beforeEach(() => {
  localStorage.clear()
  vi.useFakeTimers({ shouldAdvanceTime: true })
  vi.setSystemTime(NOW)
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

function stubFetch(impl: () => Promise<Response>) {
  const calls: string[] = []
  vi.stubGlobal('fetch', async (input: string) => {
    calls.push(input)
    return impl()
  })
  return calls
}

describe('GitHubBadge', () => {
  it('渲染为贴边链接，点击目标为仓库地址', async () => {
    stubFetch(async () => new Response(JSON.stringify({ stargazers_count: 777 }), { status: 200 }))
    render(<GitHubBadge label="GitHub repository" staleHint="cached" />)
    const link = screen.getByRole('link', { name: /GitHub repository/i })
    expect(link).toHaveAttribute('href', 'https://github.com/vibe-coding-labs/vibe-goal')
    expect(link).toHaveAttribute('target', '_blank')
    await waitFor(() => expect(screen.getByText('777')).toBeInTheDocument())
  })

  it('1 小时内再次挂载不重复请求 API', async () => {
    localStorage.setItem(CACHE_KEY, JSON.stringify({ stars: 500, fetchedAt: NOW - 10 * 60_000 }))
    const calls = stubFetch(async () => new Response('{"stargazers_count":1}', { status: 200 }))
    render(<GitHubBadge label="stars demo" staleHint="cached" />)
    await waitFor(() => expect(screen.getByText('500')).toBeInTheDocument())
    expect(calls).toHaveLength(0)
  })

  it('API 限流时显示缓存值并标注 cached', async () => {
    localStorage.setItem(CACHE_KEY, JSON.stringify({ stars: 888, fetchedAt: NOW - 61 * 60_000 }))
    stubFetch(async () => new Response('{"message":"rate limit"}', { status: 403 }))
    render(<GitHubBadge label="star count" staleHint="will retry later" />)
    await waitFor(() => expect(screen.getByText('888')).toBeInTheDocument())
    expect(screen.getByText('cached')).toBeInTheDocument()
  })

  it('无缓存且失败时只显示图标，不抛错', async () => {
    stubFetch(async () => {
      throw new TypeError('offline')
    })
    render(<GitHubBadge label="only logo" staleHint="cached" />)
    const link = screen.getByRole('link', { name: /only logo/i })
    await waitFor(() => expect(link.querySelector('.gh-badge__skeleton')).toBeNull())
    expect(link.querySelector('.gh-badge__stars')).toBeNull()
    expect(link.querySelector('.gh-badge__count')).toBeNull()
  })
})

describe('formatStars', () => {
  it('千位以上压缩显示', () => {
    expect(formatStars(0)).toBe('0')
    expect(formatStars(999)).toBe('999')
    expect(formatStars(1000)).toBe('1k')
    expect(formatStars(1249)).toBe('1.2k')
    expect(formatStars(12000)).toBe('12k')
    expect(formatStars(1_200_000)).toBe('1.2m')
    expect(formatStars(-3)).toBe('0')
  })
})
