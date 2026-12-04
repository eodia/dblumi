import { useId } from 'react'
import { cn } from '@/lib/utils'
import styles from './empty-scene.module.css'

/** The window the scene is drawn in: three dots and a bar. */
function Window({ x, y, w, h, shadow }: { x: number; y: number; w: number; h: number; shadow: string }) {
  return (
    <>
      <rect x={x} y={y} width={w} height={h} rx="11" className={styles.window} filter={`url(#${shadow})`} />
      <circle cx={x + 10} cy={y + 9} r="2" className={styles.dotRed} />
      <circle cx={x + 17} cy={y + 9} r="2" className={styles.dotYellow} />
      <circle cx={x + 24} cy={y + 9} r="2" className={styles.dotGreen} />
      <path d={`M${x} ${y + 18.5}h${w}`} className={styles.divider} />
    </>
  )
}

/**
 * The explorer without a connection, in insights' look: a base on its way to the
 * empty list of connections, the first place waiting for it.
 */
export function EmptyScene({ className }: { className?: string }) {
  const id = useId().replace(/[^a-zA-Z0-9_-]/g, '')
  const shadow = `${id}-shadow`
  return (
    <svg aria-hidden="true" focusable="false" viewBox="0 0 240 180" width="240" height="180" fill="none" className={cn(styles.scene, className)}>
      <defs>
        <radialGradient id={`${id}-glow`}>
          <stop className={styles.glowCenter} />
          <stop offset="1" className={styles.glowEdge} />
        </radialGradient>
        <radialGradient id={`${id}-fade`}>
          <stop stopColor="#fff" />
          <stop offset="1" stopColor="#fff" stopOpacity="0" />
        </radialGradient>
        <mask id={`${id}-grid-mask`}>
          <ellipse cx="120" cy="92" rx="118" ry="86" fill={`url(#${id}-fade)`} />
        </mask>
        <pattern id={`${id}-grid`} width="12" height="12" patternUnits="userSpaceOnUse">
          <circle cx="6" cy="6" r="0.75" className={styles.gridDot} />
        </pattern>
        <filter id={shadow} x="-30%" y="-30%" width="160%" height="170%">
          <feDropShadow dx="0" dy="5" stdDeviation="6" className={styles.shadowColor} />
        </filter>
      </defs>

      <ellipse cx="120" cy="96" rx="112" ry="80" fill={`url(#${id}-glow)`} />
      <rect width="240" height="180" fill={`url(#${id}-grid)`} mask={`url(#${id}-grid-mask)`} />

      {/* The explorer, its connections still to come… */}
      <Window x={28} y={40} w={128} h={118} shadow={shadow} />
      <rect x="40" y="67" width="44" height="5" rx="2.5" className={styles.inkStrong} />
      <rect x="40" y="82" width="104" height="20" rx="6" className={styles.slotTarget} />
      <circle cx="92" cy="92" r="6.5" className={styles.plusBack} />
      <path d="M92 89v6m-3-3h6" className={styles.plus} />
      <rect x="40" y="108" width="104" height="16" rx="5" className={styles.slot} />
      <rect x="40" y="130" width="104" height="16" rx="5" className={styles.slot} />

      <path d="M170 92c-18 0-34 2-50 0" className={styles.path} />
      <path d="m124 88-4 4 4 4" className={styles.pathHead} />

      {/* …and the first base, on its way. */}
      <g className={styles.float}>
        <g filter={`url(#${shadow})`}>
          <path d="M170 60v46c0 4.4 11.6 8 26 8s26-3.6 26-8V60" className={styles.baseBody} />
          <ellipse cx="196" cy="60" rx="26" ry="8" className={styles.baseTop} />
        </g>
        <path d="M170 76c0 4.4 11.6 8 26 8s26-3.6 26-8M170 92c0 4.4 11.6 8 26 8s26-3.6 26-8" className={styles.baseRing} />
        <circle cx="182" cy="85" r="1.6" className={styles.baseLight} />
        <circle cx="182" cy="101" r="1.6" className={styles.baseLight} />
      </g>

      <path d="M22 66v7m-3.5-3.5h7" className={styles.spark} />
      <circle cx="214" cy="140" r="2.2" className={styles.sparkDot} />
      <circle cx="214" cy="30" r="1.6" className={styles.soft} />
    </svg>
  )
}
