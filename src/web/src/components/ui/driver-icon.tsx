import { Globe, Pause, Play } from 'lucide-react'
import { cn } from '@/lib/utils'
import type { Connection } from '@/api/connections'
import { LookIcon, lookHex } from '@/components/ui/look'
import postgresqlSvg from '@/assets/icon-postgresql.svg'
import mysqlSvg from '@/assets/icon-mysql.svg'
import mongodbSvg from '@/assets/icon-mongodb.svg'
import oracleSvg from '@/assets/icon-oracle.svg'
import sqliteSvg from '@/assets/icon-sqlite.svg'
import trinoSvg from '@/assets/icon-trino.svg'
import mssqlSvg from '@/assets/icon-mssql.svg'
import snowflakeSvg from '@/assets/icon-snowflake.svg'
import redisSvg from '@/assets/icon-redis.svg'
import { Tip } from './tooltip'

const driverIcons: Record<string, string> = {
  postgresql: postgresqlSvg,
  mysql: mysqlSvg,
  mongodb: mongodbSvg,
  oracle: oracleSvg,
  sqlite: sqliteSvg,
  trino: trinoSvg,
  mssql: mssqlSvg,
  snowflake: snowflakeSvg,
  redis: redisSvg,
}

function envDotClass(env?: string | null): string {
  switch (env?.toLowerCase()) {
    case 'prod':    return 'bg-destructive'
    case 'staging': return 'bg-warning'
    case 'dev':     return 'bg-primary'
    default:        return 'bg-border'
  }
}

export function envIconClass(env?: string | null): string {
  switch (env?.toLowerCase()) {
    case 'prod':    return 'text-destructive'
    case 'staging': return 'text-warning'
    case 'dev':     return 'text-primary'
    default:        return 'text-muted-foreground'
  }
}

export function envBadgeClass(env?: string | null): string {
  switch (env?.toLowerCase()) {
    case 'prod':    return 'bg-destructive/15 text-destructive border-destructive/30'
    case 'staging': return 'bg-warning/15 text-warning border-warning/30'
    case 'dev':     return 'bg-primary/15 text-primary border-primary/30'
    default:        return 'bg-muted text-muted-foreground border-border'
  }
}

/** A connection that failed to answer, or that the user may only read. */
export type ConnectionStatus = 'failed' | 'readonly'

/** Failed: the tile greyed out with a pause sign inside; read-only: a play badge bottom-right. */
function StatusBadge({ status, title }: { status?: ConnectionStatus | null | undefined; title?: string | undefined }) {
  if (status === 'failed') {
    return (
      <Tip label={title}><span className="absolute inset-0 flex items-center justify-center rounded-md text-foreground/80">
        <Pause className="size-3.5 fill-current" strokeWidth={0} />
      </span></Tip>
    )
  }
  if (status !== 'readonly') return null
  return (
    <Tip label={title}><span
      className="absolute -bottom-1 -right-1 flex h-3 w-3 items-center justify-center rounded-full bg-primary text-primary-foreground ring-1 ring-background"
    >
      <Play className="size-[7px] translate-x-[0.5px] fill-current" strokeWidth={0} />
    </span></Tip>
  )
}

const FAILED_TILE = 'grayscale opacity-60'

export function DriverIcon({ driver, className, environment, status, statusTitle }: { driver: string; className?: string; environment?: string | null; status?: ConnectionStatus | null | undefined; statusTitle?: string | undefined }) {
  const src = driverIcons[driver] ?? mysqlSvg
  const icon = driver === 'http'
    ? <Globe className={cn('h-4 w-4 text-sky-600', status === 'failed' && FAILED_TILE, className)} />
    : <img src={src} alt={driver} className={cn('h-4 w-4', status === 'failed' && FAILED_TILE, className)} />

  if (environment !== undefined) {
    return (
      <span className={cn('relative flex-shrink-0 inline-flex items-center justify-center rounded-md p-1 h-6 w-6', status === 'failed' ? 'bg-muted' : 'bg-white')}>
        {icon}
        <span className={cn('absolute -bottom-1 -left-1 h-2 w-2 rounded-full ring-1 ring-background', envDotClass(environment))} />
        <StatusBadge status={status} title={statusTitle} />
      </span>
    )
  }

  return <>{icon}</>
}

/**
 * A connection's tile: its own pictogram on its colour when it has one, the
 * driver's logo otherwise — with the environment's dot bottom-left and, when
 * given, its status.
 */
export function ConnectionGlyph({ conn, className, status, statusTitle }: { conn: Pick<Connection, 'driver' | 'environment' | 'icon' | 'color'>; className?: string; status?: ConnectionStatus | null | undefined; statusTitle?: string | undefined }) {
  if (!conn.icon) return <span className={className}><DriverIcon driver={conn.driver} environment={conn.environment} status={status} statusTitle={statusTitle} /></span>
  const hex = lookHex(conn.color)
  return (
    <span className={className}>
      <span
        className="relative flex h-6 w-6 flex-shrink-0 items-center justify-center rounded-md bg-sidebar-accent text-text-muted"
        style={hex && status !== 'failed' ? { backgroundColor: `${hex}26`, color: hex } : undefined}
      >
        <LookIcon name={conn.icon} className={cn('size-4', status === 'failed' && FAILED_TILE)} />
        <span className={cn('absolute -bottom-1 -left-1 h-2 w-2 rounded-full ring-1 ring-background', envDotClass(conn.environment))} />
        <StatusBadge status={status} title={statusTitle} />
      </span>
    </span>
  )
}
