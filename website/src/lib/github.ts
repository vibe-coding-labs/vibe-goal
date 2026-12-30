/**
 * 右上角 GitHub 徽标的 star 数：真实请求 + 1 小时前端缓存 + 失败降级。
 *
 * 规则（对应需求）：
 * 1. 缓存 TTL 内（默认 1 小时）直接读缓存，不发任何请求；
 * 2. 请求失败或命中 GitHub 限流时，退回本地缓存，并把结果标记为 stale；
 * 3. 既没有缓存、请求也失败时返回 null，界面隐藏 star 段，不抛错。
 *
 * 所有副作用（fetch / storage / now）都通过参数注入，便于单元测试与在浏览器里替换。
 */

export const CACHE_KEY = 'vibe-goal:repo-stars'
export const CACHE_TTL_MS = 60 * 60 * 1000

export interface StarCacheEntry {
  stars: number
  fetchedAt: number
}

export interface StarResult {
  stars: number | null
  /** true = 数据来自过期缓存（请求失败/限流降级），界面需要提示 */
  stale: boolean
  /** 本次是否真的发了网络请求 */
  fetched: boolean
  /** 便于调试：本次取数的原因 */
  reason: 'hit' | 'fresh' | 'fallback' | 'unavailable'
}

export type StorageLike = Pick<Storage, 'getItem' | 'setItem'>
export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>

export interface StarDeps {
  fetch: FetchLike
  storage: StorageLike | null
  now: () => number
  ttlMs?: number
  apiUrl?: string
}

export const DEFAULT_API_URL = 'https://api.github.com/repos/vibe-coding-labs/vibe-goal'

/** 从 GitHub REST API 的 JSON 里取出 stargazers_count；形态不符时返回 null。 */
export function parseStars(payload: unknown): number | null {
  if (typeof payload !== 'object' || payload === null) return null
  const value = (payload as Record<string, unknown>).stargazers_count
  if (typeof value !== 'number' || !Number.isFinite(value) || value < 0) return null
  return Math.floor(value)
}

/** 读缓存；坏数据（JSON 损坏 / 字段缺失 / 负数）一律当作没有缓存。 */
export function readCache(storage: StorageLike | null, key = CACHE_KEY): StarCacheEntry | null {
  if (!storage) return null
  try {
    const raw = storage.getItem(key)
    if (!raw) return null
    const parsed: unknown = JSON.parse(raw)
    if (typeof parsed !== 'object' || parsed === null) return null
    const stars = (parsed as Record<string, unknown>).stars
    const fetchedAt = (parsed as Record<string, unknown>).fetchedAt
    if (typeof stars !== 'number' || !Number.isFinite(stars) || stars < 0) return null
    if (typeof fetchedAt !== 'number' || !Number.isFinite(fetchedAt) || fetchedAt <= 0) return null
    return { stars: Math.floor(stars), fetchedAt }
  } catch {
    return null
  }
}

/** 写缓存；storage 不可用（隐私模式 / 配额满）时静默失败，不影响页面。 */
export function writeCache(entry: StarCacheEntry, storage: StorageLike | null, key = CACHE_KEY): void {
  if (!storage) return
  try {
    storage.setItem(key, JSON.stringify(entry))
  } catch {
    /* 存储被禁用时忽略 */
  }
}

export function isFresh(entry: StarCacheEntry, now: number, ttlMs = CACHE_TTL_MS): boolean {
  const age = now - entry.fetchedAt
  return age >= 0 && age < ttlMs
}

/**
 * 取 star 数。顺序：新鲜缓存 → API → 过期缓存 → null。
 * fetch 本身抛错、HTTP 非 2xx（含 403/429 限流）、返回体解析失败，都走同一个降级分支。
 */
export async function loadStars(deps: StarDeps): Promise<StarResult> {
  const { storage, now, ttlMs = CACHE_TTL_MS, apiUrl = DEFAULT_API_URL } = deps
  const cached = readCache(storage)

  if (cached && isFresh(cached, now(), ttlMs)) {
    return { stars: cached.stars, stale: false, fetched: false, reason: 'hit' }
  }

  try {
    const response = await deps.fetch(apiUrl, {
      headers: { Accept: 'application/vnd.github+json' },
    })
    if (!response.ok) throw new Error(`HTTP ${response.status}`)
    const stars = parseStars(await response.json())
    if (stars === null) throw new Error('unexpected payload')
    writeCache({ stars, fetchedAt: now() }, storage)
    return { stars, stale: false, fetched: true, reason: 'fresh' }
  } catch {
    if (cached) {
      return { stars: cached.stars, stale: true, fetched: true, reason: 'fallback' }
    }
    return { stars: null, stale: false, fetched: true, reason: 'unavailable' }
  }
}

/** 浏览器里的真实依赖；隐私模式下 localStorage 可能直接抛错，所以探测式获取。 */
export function browserDeps(): Omit<StarDeps, 'now'> {
  let storage: StorageLike | null = null
  try {
    const probe = 'vibe-goal:probe'
    window.localStorage.setItem(probe, '1')
    window.localStorage.removeItem(probe)
    storage = window.localStorage
  } catch {
    storage = null
  }
  return {
    storage,
    fetch: (input, init) => window.fetch(input, init),
  }
}
