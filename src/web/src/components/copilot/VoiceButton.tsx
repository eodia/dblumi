import { Mic, Square } from 'lucide-react'
import { toast } from 'sonner'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { useDictation } from '@/lib/voice'
import { Tip } from '@/components/ui/tooltip'

/**
 * The microphone of the copilot's field: what is said is written as it comes, then sent once one
 * stops speaking — and its answer read aloud. Not offered where the browser cannot listen.
 */
export function VoiceButton({
  onText,
  onSend,
  disabled,
}: {
  onText: (text: string) => void
  onSend: (text: string) => void
  disabled?: boolean
}) {
  const { t, locale } = useI18n()
  const { supported, listening, start, stop } = useDictation({
    locale,
    onText,
    onFinal: onSend,
    onError: (reason) =>
      toast.error(
        reason === 'not-allowed' || reason === 'service-not-allowed'
          ? t('copilot.voice.denied')
          : t('copilot.voice.error', { reason }),
      ),
  })
  if (!supported) return null
  const label = listening ? t('copilot.voice.stop') : t('copilot.voice.speak')
  return (
    <Tip label={label}><button
      type="button"
      onClick={listening ? stop : start}
      disabled={disabled}
      aria-label={label}
      aria-pressed={listening}
      className={cn(
        'relative inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-full transition-colors disabled:opacity-40',
        listening ? 'bg-red-500 text-white' : 'text-text-muted hover:bg-surface-overlay hover:text-foreground',
      )}
    >
      {listening ? <span className="absolute inset-0 animate-ping rounded-full bg-red-500/40" /> : null}
      {listening ? <Square className="relative h-3 w-3 fill-current" /> : <Mic className="h-3.5 w-3.5" />}
    </button></Tip>
  )
}
