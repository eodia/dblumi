import { useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { Check, ChevronsUpDown, Database } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from '@/components/ui/command'
import { Combobox } from '@/components/ui/combobox'
import { connectionsApi, schemaQuery, type Connection, type DbDriver } from '@/api/connections'
import { hasDatabaseLevel } from '@/components/explorer/DbExplorer'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'

export type SideState = { connectionId: string; database: string; schema: string }

export const emptySide: SideState = { connectionId: '', database: '', schema: '' }

/** Drivers whose objects live in a schema chosen apart from the database. */
export const hasSchemaLevel = (driver: DbDriver | undefined) => driver === 'postgresql' || driver === 'mssql' || driver === 'oracle'

export const defaultSchemaOf = (driver: DbDriver | undefined) =>
  driver === 'postgresql' ? 'public' : driver === 'mssql' ? 'dbo' : ''

function ConnectionPicker({ value, onChange, connections, placeholder }: {
  value: string
  onChange: (id: string) => void
  connections: Connection[]
  placeholder: string
}) {
  const [open, setOpen] = useState(false)
  const selected = connections.find((c) => c.id === value)
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button variant="outline" role="combobox" aria-expanded={open} className="w-full justify-between h-8 text-xs font-normal">
          {selected ? (
            <span className="flex items-center gap-1.5 truncate">
              <Database className="h-3 w-3 flex-shrink-0 opacity-50" />
              {selected.name}
              <span className="text-text-muted">({selected.driver})</span>
            </span>
          ) : (
            <span className="text-text-muted">{placeholder}</span>
          )}
          <ChevronsUpDown className="ml-auto h-3 w-3 shrink-0 opacity-50" />
        </Button>
      </PopoverTrigger>
      <PopoverContent className="w-[--radix-popover-trigger-width] p-0" align="start">
        <Command>
          <CommandInput placeholder={placeholder} className="h-8 text-xs" />
          <CommandList>
            <CommandEmpty className="py-2 text-xs text-center text-text-muted">—</CommandEmpty>
            <CommandGroup>
              {connections.map((c) => (
                <CommandItem key={c.id} value={`${c.name} ${c.driver} ${c.id}`} onSelect={() => { onChange(c.id); setOpen(false) }} className="text-xs gap-2">
                  <Check className={cn('h-3 w-3', value === c.id ? 'opacity-100' : 'opacity-0')} />
                  <span className="truncate">{c.name}</span>
                  <span className="text-text-muted ml-auto text-[10px]">{c.driver}</span>
                </CommandItem>
              ))}
            </CommandGroup>
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  )
}

/** Connection, database and schema of one side of the comparison. */
export function SidePicker({ label, value, onChange, connections }: {
  label: string
  value: SideState
  onChange: (side: SideState) => void
  connections: Connection[]
}) {
  const { t } = useI18n()
  const conn = connections.find((c) => c.id === value.connectionId)
  const withDatabases = !!conn && hasDatabaseLevel(conn)
  const withSchemas = hasSchemaLevel(conn?.driver)

  const { data: dbData } = useQuery({
    queryKey: ['databases', value.connectionId],
    queryFn: () => connectionsApi.databases(value.connectionId),
    enabled: withDatabases,
    staleTime: 5 * 60_000,
  })
  const database = value.database || conn?.database || ''
  const { data: schemaData } = useQuery({
    ...schemaQuery(value.connectionId, value.database || null),
    enabled: withSchemas && !!value.connectionId,
    staleTime: 5 * 60_000,
  })
  const schemas = useMemo(() => {
    const set = new Set<string>()
    const fallback = defaultSchemaOf(conn?.driver)
    if (fallback) set.add(fallback)
    for (const table of schemaData?.tables ?? []) if (table.schema) set.add(table.schema)
    return [...set].sort()
  }, [schemaData, conn?.driver])

  return (
    <div className="flex flex-col gap-1.5 min-w-0">
      <label className="text-xs font-medium text-text-muted">{label}</label>
      <ConnectionPicker
        value={value.connectionId}
        onChange={(id) => onChange({ connectionId: id, database: '', schema: '' })}
        connections={connections}
        placeholder={t('compare.selectConnection')}
      />
      {(withDatabases || withSchemas) && (
        <div className="grid grid-cols-2 gap-1.5">
          {withDatabases && (
            <Combobox
              value={value.database}
              onChange={(db) => onChange({ ...value, database: db, schema: '' })}
              options={dbData?.databases ?? []}
              placeholder={database || t('compare.database')}
              className="h-7 text-[11px]"
            />
          )}
          {withSchemas && (
            <Combobox
              value={value.schema}
              onChange={(schema) => onChange({ ...value, schema })}
              options={schemas}
              placeholder={defaultSchemaOf(conn?.driver) || t('compare.schemaDefault')}
              className={cn('h-7 text-[11px]', !withDatabases && 'col-span-2')}
            />
          )}
        </div>
      )}
    </div>
  )
}
