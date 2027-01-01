import { useOnceProgress } from '../lib/ui'
import { useSectionLive } from './Section'

interface Props {
  /** 最终要显示的数字（content 里的字符串，例如 '113'）。 */
  value: string
  unit?: string
}

/**
 * 证据数字：区块进视口后从 0 滚到最终值，只播一次。
 * 减少动画时直接停在最终数字，不留过渡（render 里一步到位）。
 */
export function MetricValue({ value, unit }: Props) {
  const cp = useOnceProgress(useSectionLive(), 1000)
  const target = Number(value)
  const text = Number.isFinite(target) ? String(Math.round(target * cp)) : value
  return (
    <p className="metric__value mono" data-value={value}>
      {text}
      {unit ? <span className="metric__unit">{unit}</span> : null}
    </p>
  )
}
