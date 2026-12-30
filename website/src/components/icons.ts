import {
  ArrowsClockwise,
  CheckCircle,
  Clock,
  Gauge,
  ShieldCheck,
  Stack,
  Target,
  TerminalWindow,
  type Icon as PhosphorIcon,
} from '@phosphor-icons/react'
import type { IconName } from '../data/content'

export const ICONS: Record<IconName, PhosphorIcon> = {
  target: Target,
  layers: Stack,
  gauge: Gauge,
  check: CheckCircle,
  refresh: ArrowsClockwise,
  terminal: TerminalWindow,
  shield: ShieldCheck,
  clock: Clock,
}
