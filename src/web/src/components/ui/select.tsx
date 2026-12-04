import * as React from 'react'
import * as SelectPrimitive from '@radix-ui/react-select'
import { Check, ChevronDown, ChevronUp } from 'lucide-react'

import { cn } from '@/lib/utils'
import { Tip } from './tooltip'

const SelectRoot = SelectPrimitive.Root
const SelectGroup = SelectPrimitive.Group
const SelectValue = SelectPrimitive.Value

const SelectTrigger = React.forwardRef<
  React.ElementRef<typeof SelectPrimitive.Trigger>,
  React.ComponentPropsWithoutRef<typeof SelectPrimitive.Trigger>
>(({ className, children, ...props }, ref) => (
  <SelectPrimitive.Trigger
    ref={ref}
    className={cn(
      'flex h-7 min-w-0 items-center justify-between gap-1.5 whitespace-nowrap rounded-md border border-input bg-background px-2 text-left text-xs text-foreground shadow-none',
      'hover:bg-surface-raised focus:outline-none focus-visible:ring-1 focus-visible:ring-ring data-[state=open]:ring-1 data-[state=open]:ring-ring',
      'disabled:cursor-not-allowed disabled:opacity-50 data-[placeholder]:text-muted-foreground [&>span]:truncate',
      className,
    )}
    {...props}
  >
    {children}
    <SelectPrimitive.Icon asChild>
      <ChevronDown className="h-3.5 w-3.5 shrink-0 opacity-50" />
    </SelectPrimitive.Icon>
  </SelectPrimitive.Trigger>
))
SelectTrigger.displayName = SelectPrimitive.Trigger.displayName

const SelectContent = React.forwardRef<
  React.ElementRef<typeof SelectPrimitive.Content>,
  React.ComponentPropsWithoutRef<typeof SelectPrimitive.Content>
>(({ className, children, position = 'popper', ...props }, ref) => (
  <SelectPrimitive.Portal>
    <SelectPrimitive.Content
      ref={ref}
      position={position}
      className={cn(
        'relative z-[100] max-h-[--radix-select-content-available-height] min-w-[8rem] overflow-hidden rounded-md border border-border bg-popover text-popover-foreground shadow-md',
        'data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0 data-[state=closed]:zoom-out-95 data-[state=open]:zoom-in-95',
        position === 'popper' && 'data-[side=bottom]:translate-y-1 data-[side=top]:-translate-y-1',
        className,
      )}
      {...props}
    >
      <SelectPrimitive.ScrollUpButton className="flex h-5 cursor-default items-center justify-center">
        <ChevronUp className="h-3.5 w-3.5" />
      </SelectPrimitive.ScrollUpButton>
      <SelectPrimitive.Viewport
        className={cn('p-1', position === 'popper' && 'w-full min-w-[var(--radix-select-trigger-width)]')}
      >
        {children}
      </SelectPrimitive.Viewport>
      <SelectPrimitive.ScrollDownButton className="flex h-5 cursor-default items-center justify-center">
        <ChevronDown className="h-3.5 w-3.5" />
      </SelectPrimitive.ScrollDownButton>
    </SelectPrimitive.Content>
  </SelectPrimitive.Portal>
))
SelectContent.displayName = SelectPrimitive.Content.displayName

const SelectLabel = React.forwardRef<
  React.ElementRef<typeof SelectPrimitive.Label>,
  React.ComponentPropsWithoutRef<typeof SelectPrimitive.Label>
>(({ className, ...props }, ref) => (
  <SelectPrimitive.Label ref={ref} className={cn('px-2 pb-1 pt-1.5 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground', className)} {...props} />
))
SelectLabel.displayName = SelectPrimitive.Label.displayName

const SelectItem = React.forwardRef<
  React.ElementRef<typeof SelectPrimitive.Item>,
  React.ComponentPropsWithoutRef<typeof SelectPrimitive.Item>
>(({ className, children, ...props }, ref) => (
  <SelectPrimitive.Item
    ref={ref}
    className={cn(
      'relative flex w-full cursor-default select-none items-center rounded-sm py-1.5 pl-7 pr-2 text-xs outline-none focus:bg-accent focus:text-accent-foreground data-[disabled]:pointer-events-none data-[disabled]:opacity-50',
      className,
    )}
    {...props}
  >
    <span className="absolute left-2 flex h-3.5 w-3.5 items-center justify-center">
      <SelectPrimitive.ItemIndicator>
        <Check className="h-3.5 w-3.5" />
      </SelectPrimitive.ItemIndicator>
    </span>
    <SelectPrimitive.ItemText>{children}</SelectPrimitive.ItemText>
  </SelectPrimitive.Item>
))
SelectItem.displayName = SelectPrimitive.Item.displayName

const SelectSeparator = React.forwardRef<
  React.ElementRef<typeof SelectPrimitive.Separator>,
  React.ComponentPropsWithoutRef<typeof SelectPrimitive.Separator>
>(({ className, ...props }, ref) => (
  <SelectPrimitive.Separator ref={ref} className={cn('-mx-1 my-1 h-px bg-border', className)} {...props} />
))
SelectSeparator.displayName = SelectPrimitive.Separator.displayName

// Radix forbids an empty item value: '' (the usual "none" option) travels under this one.
const EMPTY = '\u0000empty'
const toRadix = (v: string) => (v === '' ? EMPTY : v)
const fromRadix = (v: string) => (v === EMPTY ? '' : v)

type OptionProps = { value?: string | number; disabled?: boolean; children?: React.ReactNode; className?: string }
type OptGroupProps = { label?: string; children?: React.ReactNode }

function renderOptions(children: React.ReactNode): React.ReactNode {
  return React.Children.toArray(children).map((child, i) => {
    if (!React.isValidElement(child)) return null
    if (child.type === 'optgroup') {
      const p = child.props as OptGroupProps
      return (
        <SelectGroup key={child.key ?? i}>
          {p.label && <SelectLabel>{p.label}</SelectLabel>}
          {renderOptions(p.children)}
        </SelectGroup>
      )
    }
    if (child.type === 'option') {
      const p = child.props as OptionProps
      const value = String(p.value ?? '')
      const label = p.children === undefined || p.children === null || p.children === '' ? '—' : p.children
      return (
        <SelectItem key={child.key ?? i} value={toRadix(value)} disabled={p.disabled ?? false} className={p.className}>
          {label}
        </SelectItem>
      )
    }
    return child
  })
}

/**
 * The application's select: a drop-in for a native `<select>` that keeps its `<option>` and
 * `<optgroup>` children (an empty value is allowed), styled like the other popovers.
 */
function Select({
  value,
  onValueChange,
  disabled,
  placeholder,
  className,
  contentClassName,
  children,
  title,
  ...aria
}: {
  value: string | number
  onValueChange: (value: string) => void
  disabled?: boolean | undefined
  placeholder?: string | undefined
  className?: string | undefined
  contentClassName?: string | undefined
  children: React.ReactNode
  title?: string | undefined
  'aria-label'?: string | undefined
}) {
  return (
    <SelectRoot value={toRadix(String(value))} onValueChange={(v) => onValueChange(fromRadix(v))} disabled={disabled ?? false}>
      <Tip label={title}>
        <SelectTrigger className={className} aria-label={aria['aria-label'] ?? title}>
          <SelectValue placeholder={placeholder ?? '—'} />
        </SelectTrigger>
      </Tip>
      <SelectContent className={contentClassName}>{renderOptions(children)}</SelectContent>
    </SelectRoot>
  )
}

export {
  Select,
  SelectRoot,
  SelectGroup,
  SelectValue,
  SelectTrigger,
  SelectContent,
  SelectLabel,
  SelectItem,
  SelectSeparator,
}
