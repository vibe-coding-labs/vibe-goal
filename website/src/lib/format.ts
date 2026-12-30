/** 把 1200 显示成 1.2k，1000000 → 1m；小数最多一位。 */
export function formatStars(n: number): string {
  if (!Number.isFinite(n) || n < 0) return '0'
  if (n < 1000) return String(Math.floor(n))
  if (n < 1_000_000) {
    const v = Math.floor(n / 100) / 10
    return `${Number.isInteger(v) ? v.toFixed(0) : v.toFixed(1)}k`
  }
  const v = Math.floor(n / 100_000) / 10
  return `${Number.isInteger(v) ? v.toFixed(0) : v.toFixed(1)}m`
}

export function formatCount(n: number): string {
  return new Intl.NumberFormat('en-US').format(Math.floor(n))
}
