import * as React from "react"
import * as TooltipPrimitive from "@radix-ui/react-tooltip"

import { cn } from "@/lib/utils"

const TooltipProvider = TooltipPrimitive.Provider

const Tooltip = TooltipPrimitive.Root

const TooltipTrigger = TooltipPrimitive.Trigger

const TooltipContent = React.forwardRef<
  React.ElementRef<typeof TooltipPrimitive.Content>,
  React.ComponentPropsWithoutRef<typeof TooltipPrimitive.Content>
>(({ className, sideOffset = 4, ...props }, ref) => (
  <TooltipPrimitive.Portal>
    <TooltipPrimitive.Content
      ref={ref}
      sideOffset={sideOffset}
      className={cn(
        "z-[110] overflow-hidden rounded-md border bg-popover px-3 py-1.5 text-sm text-popover-foreground shadow-md animate-in fade-in-0 zoom-in-95 data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=closed]:zoom-out-95 data-[side=bottom]:slide-in-from-top-2 data-[side=left]:slide-in-from-right-2 data-[side=right]:slide-in-from-left-2 data-[side=top]:slide-in-from-bottom-2 origin-[--radix-tooltip-content-transform-origin]",
        className
      )}
      {...props}
    />
  </TooltipPrimitive.Portal>
))
TooltipContent.displayName = TooltipPrimitive.Content.displayName

type TipProps = React.HTMLAttributes<HTMLElement> & {
  /** The tooltip text; nothing is shown when empty. */
  label?: React.ReactNode
  side?: "top" | "right" | "bottom" | "left" | undefined
  align?: "start" | "center" | "end" | undefined
  children: React.ReactElement
}

/**
 * A tooltip on its single child, in place of a native `title`. Forwards its ref and props
 * to the child, so it can sit under another `asChild` trigger (menu, popover).
 */
const Tip = React.forwardRef<HTMLElement, TipProps>(({ label, side, align, children, ...props }, ref) => {
  // Same tree with or without a label, so the child keeps its state (focus…) when it changes.
  const empty = label === undefined || label === null || label === "" || label === false
  return (
    <Tooltip {...(empty ? { open: false } : {})}>
      <TooltipTrigger asChild ref={ref as React.Ref<HTMLButtonElement>} {...props}>{children}</TooltipTrigger>
      {!empty && (
        <TooltipContent side={side ?? "top"} align={align ?? "center"} className="max-w-sm whitespace-pre-line break-words px-2 py-1 text-xs">
          {label}
        </TooltipContent>
      )}
    </Tooltip>
  )
})
Tip.displayName = "Tip"

export { Tooltip, TooltipTrigger, TooltipContent, TooltipProvider, Tip }