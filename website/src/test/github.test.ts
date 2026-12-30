import { describe, expect, it } from 'vitest'
import {
  CACHE_KEY,
  CACHE_TTL_MS,
  isFresh,
  loadStars,
  parseStars,
  readCache,
  writeCache,
  type StorageLike,
} from '../lib/github'

/**
 * FakeTimers 会把性能计时打桩，undici（Node 内置 fetch）会跟着卡住；
 * 本文件的纯函数测试不需要假时钟，统一使用真实 fetch 实现。
 */
const realFetch: typeof globalThis.fetch = globalThis.fetch.bind(globalThis)

/** 内存版 localStorage，模拟浏览器缓存。 */
function memoryStorage(init: Record<string, string> = {}): StorageLike & { dump: () => Record<string, string>; writes: string[] } {
  const data = { ...init }
  const writes: string[] = []
  return {
    getItem: (k) => (Object.prototype.hasOwnProperty.call(data, k) ? data[k]! : null),
    setItem: (k, v) => {
      data[k] = v
      writes.push(k)
    },
    dump: () => data,
    writes,
  }
}

/** 可替换的 fetch：返回指定状态码/JSON 或抛错。 */
function fakeFetch(handler: () => Promise<Response>): { fetch: typeof realFetch; calls: string[] } {
  const calls: string[] = []
  const fetch = (async (input: string) => {
    calls.push(input)
    return handler()
  }) as typeof realFetch
  return { fetch, calls }
}

const okJson = (json: unknown) =>
  new Response(JSON.stringify(json), { status: 200, headers: { 'content-type': 'application/json' } })

const NOW = 1_800_000_000_000

describe('loadStars — 1 小时前端缓存', () => {
  it('HTTPS 新鲜缓存：TTL 内不发任何请求', async () => {
    const storage = memoryStorage({
      [CACHE_KEY]: JSON.stringify({ stars: 321, fetchedAt: NOW - 60_000 }),
    })
    const { fetch, calls } = fakeFetch(async () => okJson({ stargazers_count: 999 }))
    const r = await loadStars({ fetch, storage, now: () => NOW })
    expect(r.stars).toBe(321)
    expect(r.reason).toBe('hit')
    expect(r.fetched).toBe(false)
    expect(calls).toEqual([])
  })

  it('TTL 过期：重新请求并写回缓存（fetchedAt 更新）', async () => {
    const storage = memoryStorage({
      [CACHE_KEY]: JSON.stringify({ stars: 100, fetchedAt: NOW - CACHE_TTL_MS - 1 }),
    })
    const { fetch, calls } = fakeFetch(async () => okJson({ stargazers_count: 400 }))
    const r = await loadStars({ fetch, storage, now: () => NOW })
    expect(r.stars).toBe(400)
    expect(r.reason).toBe('fresh')
    expect(calls).toHaveLength(1)
    expect(calls[0]).toContain('api.github.com')
    const cached = readCache(storage)
    expect(cached).toEqual({ stars: 400, fetchedAt: NOW })
  })

  it('无缓存：请求成功后返回新数据', async () => {
    const storage = memoryStorage()
    const { fetch } = fakeFetch(async () => okJson({ stargazers_count: 12 }))
    const r = await loadStars({ fetch, storage, now: () => NOW })
    expect(r).toMatchObject({ stars: 12, stale: false, fetched: true, reason: 'fresh' })
  })
})

describe('loadStars — 限流/失败降级', () => {
  it('403 限流：回退到过期缓存并标记 stale', async () => {
    const storage = memoryStorage({
      [CACHE_KEY]: JSON.stringify({ stars: 250, fetchedAt: NOW - CACHE_TTL_MS - 1 }),
    })
    const { fetch } = fakeFetch(async () => new Response('{"message":"API rate limit exceeded"}', { status: 403 }))
    const r = await loadStars({ fetch, storage, now: () => NOW })
    expect(r).toMatchObject({ stars: 250, stale: true, fetched: true, reason: 'fallback' })
  })

  it('网络抛错：回退过期缓存，不抛出', async () => {
    const storage = memoryStorage({
      [CACHE_KEY]: JSON.stringify({ stars: 77, fetchedAt: NOW - CACHE_TTL_MS - 5_000 }),
    })
    const { fetch } = fakeFetch(async () => {
      throw new TypeError('Failed to fetch')
    })
    const r = await loadStars({ fetch, storage, now: () => NOW })
    expect(r.stars).toBe(77)
    expect(r.stale).toBe(true)
  })

  it('返回体形态不符：按失败处理并回退过期缓存', async () => {
    const storage = memoryStorage({
      [CACHE_KEY]: JSON.stringify({ stars: 55, fetchedAt: NOW - CACHE_TTL_MS - 5_000 }),
    })
    const { fetch } = fakeFetch(async () => okJson({ message: 'not found' }))
    const r = await loadStars({ fetch, storage, now: () => NOW })
    expect(r.stars).toBe(55)
    expect(r.stale).toBe(true)
  })

  it('无缓存且请求失败：返回 null，界面可隐藏 star 段', async () => {
    const storage = memoryStorage()
    const { fetch } = fakeFetch(async () => {
      throw new TypeError('Failed to fetch')
    })
    const r = await loadStars({ fetch, storage, now: () => NOW })
    expect(r).toMatchObject({ stars: null, stale: false, reason: 'unavailable' })
  })

  it('缓存损坏：视为无缓存，不抛错', async () => {
    const storage = memoryStorage({ [CACHE_KEY]: '{not json' })
    const { fetch } = fakeFetch(async () => okJson({ stargazers_count: 3 }))
    const r = await loadStars({ fetch, storage, now: () => NOW })
    expect(r.stars).toBe(3)
  })

  it('storage 不可用（隐私模式）：照常请求，但静默不写', async () => {
    const { fetch } = fakeFetch(async () => okJson({ stargazers_count: 9 }))
    const r = await loadStars({ fetch, storage: null, now: () => NOW })
    expect(r.stars).toBe(9)
    expect(r.reason).toBe('fresh')
  })
})

describe('缓存原语', () => {
  it('isFresh 边界：恰好满 1 小时算过期', () => {
    const entry = { stars: 1, fetchedAt: NOW - CACHE_TTL_MS }
    expect(isFresh(entry, NOW)).toBe(false)
    expect(isFresh(entry, NOW - 1)).toBe(true)
  })

  it('isFresh 拒绝未来时间戳（时钟被回拨）', () => {
    expect(isFresh({ stars: 1, fetchedAt: NOW + 60_000 }, NOW)).toBe(false)
  })

  it('writeCache/readCache 往返', () => {
    const storage = memoryStorage()
    writeCache({ stars: 42, fetchedAt: NOW }, storage)
    expect(readCache(storage)).toEqual({ stars: 42, fetchedAt: NOW })
    expect(storage.writes).toEqual([CACHE_KEY])
  })

  it('readCache 拒绝负数与缺失字段', () => {
    expect(readCache(memoryStorage({ [CACHE_KEY]: JSON.stringify({ stars: -1, fetchedAt: NOW }) }))).toBeNull()
    expect(readCache(memoryStorage({ [CACHE_KEY]: JSON.stringify({ stars: 5 }) }))).toBeNull()
    expect(readCache(null)).toBeNull()
  })

  it('setItem 抛错时不影响调用方', () => {
    const storage: StorageLike = {
      getItem: () => null,
      setItem: () => {
        throw new Error('QuotaExceededError')
      },
    }
    expect(() => writeCache({ stars: 1, fetchedAt: NOW }, storage)).not.toThrow()
  })

  it('parseStars 只接受合法 stargazers_count', () => {
    expect(parseStars({ stargazers_count: 1234 })).toBe(1234)
    expect(parseStars({ stargazers_count: '1234' })).toBeNull()
    expect(parseStars({})).toBeNull()
    expect(parseStars(null)).toBeNull()
    expect(parseStars({ stargazers_count: -5 })).toBeNull()
  })
})
