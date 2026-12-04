import React, { useState, useRef, useEffect, useCallback } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { settingsApi } from '@/api/settings'
import { connectionsApi } from '@/api/connections'
import { ArrowUp, Bot, Copy, History, Play, X, Sparkles, RefreshCw, Square, SquarePen } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { cn, copyText } from '@/lib/utils'
import { useEditorStore } from '@/stores/editor.store'
import {
  useCopilotStore,
  setCopilotMessages,
  clearCopilotConversation,
  clearPendingExplain,
  setCopilotConversationId,
  openCopilotConversation,
} from '@/stores/copilot.store'
import { streamCopilot, copilotConversationsApi, type CopilotContext } from '@/api/copilot'
import { fromStored, type ConversationSummary } from '@/lib/copilot-history'
import { CopilotHistory } from './CopilotHistory'
import type { CopilotMessage } from '@/stores/copilot.store'
import { SqlHighlight } from './SqlHighlight'
import { useI18n, type TranslationKey } from '@/i18n'
import { speakReply, stopSpeaking } from '@/lib/voice'
import { AttachButton, AttachmentChips, useAttachments } from './attachments'
import { VoiceButton } from './VoiceButton'
import { Tip } from '@/components/ui/tooltip'

const emptyMessages: CopilotMessage[] = []

// ── Markdown inline: **bold**, *italic*, `code` ──
function parseInline(text: string): React.ReactNode[] {
  const segments = text.split(/(\*\*[^*\n]+\*\*|\*[^*\n]+\*|`[^`\n]+`)/g)
  return segments.map((seg, i) => {
    if (seg.startsWith('**') && seg.endsWith('**') && seg.length > 4)
      return <strong key={i} className="font-semibold">{seg.slice(2, -2)}</strong>
    if (seg.startsWith('*') && seg.endsWith('*') && seg.length > 2)
      return <em key={i}>{seg.slice(1, -1)}</em>
    if (seg.startsWith('`') && seg.endsWith('`') && seg.length > 2)
      return <code key={i} className="px-1 py-0.5 rounded bg-surface-overlay text-xs font-mono text-primary">{seg.slice(1, -1)}</code>
    return seg || null
  })
}

// ── Markdown block renderer ──
function renderMarkdown(text: string): React.ReactNode {
  const lines = text.split('\n')
  const result: React.ReactNode[] = []
  let listItems: string[] = []
  let listType: 'ul' | 'ol' | null = null

  const flushList = () => {
    if (!listItems.length) return
    result.push(
      listType === 'ul'
        ? <ul key={result.length} className="list-disc list-inside space-y-0.5 my-1 ml-1">{listItems.map((item, i) => <li key={i}>{parseInline(item)}</li>)}</ul>
        : <ol key={result.length} className="list-decimal list-inside space-y-0.5 my-1 ml-1">{listItems.map((item, i) => <li key={i}>{parseInline(item)}</li>)}</ol>
    )
    listItems = []
    listType = null
  }

  for (const line of lines) {
    const ul = line.match(/^[-*+]\s+(.+)/)
    const ol = line.match(/^\d+\.\s+(.+)/)
    if (ul) {
      if (listType === 'ol') flushList()
      listType = 'ul'; listItems.push(ul[1]!)
      continue
    }
    if (ol) {
      if (listType === 'ul') flushList()
      listType = 'ol'; listItems.push(ol[1]!)
      continue
    }
    flushList()
    const h3 = line.match(/^###\s+(.+)/)
    const h2 = line.match(/^##\s+(.+)/)
    const h1 = line.match(/^#\s+(.+)/)
    if (h3) result.push(<h3 key={result.length} className="text-[13px] font-semibold mt-2 mb-0.5">{parseInline(h3[1]!)}</h3>)
    else if (h2) result.push(<h2 key={result.length} className="text-sm font-semibold mt-2 mb-0.5">{parseInline(h2[1]!)}</h2>)
    else if (h1) result.push(<h1 key={result.length} className="text-sm font-bold mt-2 mb-1">{parseInline(h1[1]!)}</h1>)
    else if (line.trim()) result.push(<p key={result.length}>{parseInline(line)}</p>)
  }
  flushList()
  return <>{result}</>
}

// ── Full message renderer with SQL syntax highlighting ──
export function MessageContent({ content, onInsertSql, t }: { content: string; onInsertSql: (sql: string) => void; t: (key: TranslationKey, replacements?: Record<string, string | number>) => string }) {
  const parts = content.split(/(```[\s\S]*?```)/g)

  return (
    <div className="text-[13px] leading-relaxed space-y-2">
      {parts.map((part, i) => {
        // SQL, a mongosh command (the MongoDB copilot answers in javascript blocks) or redis-cli commands.
        const sqlMatch = part.match(/^```(sql|javascript|js|mongodb|mongo|redis)\n?([\s\S]*?)```$/)
        if (sqlMatch) {
          const lang = sqlMatch[1] === 'sql' ? 'sql' : sqlMatch[1] === 'redis' ? 'redis-cli' : 'mongosh'
          const sql = sqlMatch[2]?.trim() ?? ''
          return (
            <div key={i} className="relative group/sql rounded-md border border-border-subtle bg-background overflow-hidden">
              <div className="flex items-center justify-between px-3 py-1.5 border-b border-border-subtle bg-surface">
                <span className="text-[10px] font-mono text-text-muted uppercase tracking-wide">{lang}</span>
                <div className="flex items-center gap-1">
                  <Tip label={t('copilot.copySql')}><Button aria-label={t('copilot.copySql')} variant="ghost" size="sm" className="h-5 px-1.5 text-[10px] gap-1"
                    onClick={() => copyText(sql)}>
                    <Copy className="h-3 w-3" />
                  </Button></Tip>
                  <Tip label={t('copilot.insertToEditor')}><Button variant="ghost" size="sm" className="h-5 px-1.5 text-[10px] gap-1 text-primary"
                    onClick={() => onInsertSql(sql)}>
                    <Play className="h-3 w-3" />
                    {t('copilot.insert')}
                  </Button></Tip>
                </div>
              </div>
              <pre className="px-3 py-2 overflow-x-auto whitespace-pre-wrap">
                <SqlHighlight code={sql} />
              </pre>
            </div>
          )
        }

        const codeMatch = part.match(/^```\w*\n?([\s\S]*?)```$/)
        if (codeMatch) {
          return (
            <pre key={i} className="px-3 py-2 text-xs font-mono rounded-md border border-border-subtle bg-background overflow-x-auto whitespace-pre-wrap">
              {codeMatch[1]?.trim()}
            </pre>
          )
        }

        return part.trim() ? <div key={i}>{renderMarkdown(part)}</div> : null
      })}
    </div>
  )
}

export function CopilotPanel({ onClose }: { onClose: () => void }) {
  const { t } = useI18n()
  const { activeConnectionId, setSql, tabs, activeTabId, setActiveConnection } = useEditorStore()
  const activeTab = tabs.find((t) => t.id === activeTabId)
  const qc = useQueryClient()
  const [showHistory, setShowHistory] = useState(false)

  const { data: copilotInfo } = useQuery({
    queryKey: ['copilot-info'],
    queryFn: settingsApi.getCopilotInfo,
    staleTime: Infinity,
  })

  const connId = activeConnectionId ?? ''
  const messages = useCopilotStore((s) => s.conversations[connId] ?? emptyMessages)
  const pendingExplain = useCopilotStore((s) => s.pendingExplain)
  const conversationId = useCopilotStore((s) => s.conversationIds[connId] ?? null)

  const setMessages = useCallback(
    (msgs: CopilotMessage[] | ((prev: CopilotMessage[]) => CopilotMessage[])) => {
      if (!activeConnectionId) return
      const prev = useCopilotStore.getState().conversations[activeConnectionId] ?? emptyMessages
      const next = typeof msgs === 'function' ? msgs(prev) : msgs
      setCopilotMessages(activeConnectionId, next)
    },
    [activeConnectionId],
  )

  const [input, setInput] = useState('')
  const [isStreaming, setIsStreaming] = useState(false)
  const scrollRef = useRef<HTMLDivElement>(null)
  const inputRef = useRef<HTMLTextAreaElement>(null)
  const typingTimerRef = useRef<number | null>(null)
  const abortRef = useRef<AbortController | null>(null)
  const attachments = useAttachments()

  useEffect(() => () => { abortRef.current?.abort(); stopSpeaking() }, [])

  useEffect(() => {
    scrollRef.current?.scrollTo({ top: scrollRef.current.scrollHeight, behavior: 'smooth' })
  }, [messages])

  useEffect(() => { inputRef.current?.focus() }, [])

  const resizeInput = useCallback(() => {
    const el = inputRef.current
    if (!el) return
    el.style.height = 'auto'
    el.style.height = `${Math.min(el.scrollHeight, 120)}px`
  }, [])

  const stopTyping = useCallback(() => {
    if (typingTimerRef.current !== null) {
      window.clearInterval(typingTimerRef.current)
      typingTimerRef.current = null
    }
  }, [])

  useEffect(() => () => stopTyping(), [stopTyping])

  const typeSuggestion = useCallback((text: string) => {
    stopTyping()
    setInput('')
    inputRef.current?.focus()
    let i = 0
    typingTimerRef.current = window.setInterval(() => {
      i += 1
      setInput(text.slice(0, i))
      resizeInput()
      if (i >= text.length) stopTyping()
    }, 18)
  }, [stopTyping, resizeInput])

  const handleInsertSql = useCallback((sql: string) => {
    const current = activeTab?.sql ?? ''
    setSql(current ? `${current}\n\n${sql}` : sql)
  }, [activeTab, setSql])

  const buildContext = useCallback((): CopilotContext | undefined => {
    if (!activeTab || activeTab.kind === 'api') return undefined
    return { tabKind: activeTab.kind, tabName: activeTab.name, sql: activeTab.sql }
  }, [activeTab])

  const streamResponse = useCallback(async (messagesToSend: CopilotMessage[], regenerate = false) => {
    if (!activeConnectionId) return
    const connectionId = activeConnectionId
    setIsStreaming(true)
    setMessages([...messagesToSend, { role: 'assistant', content: '' }])
    const controller = new AbortController()
    abortRef.current = controller
    let fullText = ''
    const savedId = useCopilotStore.getState().conversationIds[connectionId] ?? null

    try {
      const chunks = streamCopilot(connectionId, messagesToSend, {
        context: buildContext(),
        conversationId: savedId,
        regenerate,
        signal: controller.signal,
      })
      for await (const chunk of chunks) {
        if (chunk.type === 'conversation') {
          setCopilotConversationId(connectionId, chunk.id)
        } else if (chunk.type === 'text') {
          fullText += chunk.text
          setMessages((prev) => {
            const updated = [...prev]
            updated[updated.length - 1] = { role: 'assistant', content: fullText }
            return updated
          })
        } else if (chunk.type === 'error') {
          setMessages((prev) => {
            const updated = [...prev]
            updated[updated.length - 1] = { role: 'assistant', content: `**Error:** ${chunk.message}` }
            return updated
          })
        }
      }
    } catch {
      if (!controller.signal.aborted) {
        setMessages((prev) => {
          const updated = [...prev]
          updated[updated.length - 1] = { role: 'assistant', content: `**Error:** ${t('copilot.errorContact')}` }
          return updated
        })
      }
    } finally {
      abortRef.current = null
      setIsStreaming(false)
      // Stopped before a word: no empty answer is left in the conversation.
      if (controller.signal.aborted && !fullText) setMessages((prev) => prev.slice(0, -1))
      if (!controller.signal.aborted) speakReply(fullText)
      void qc.invalidateQueries({ queryKey: ['copilot-conversations'] })
    }
  }, [activeConnectionId, buildContext, setMessages, t, qc])

  const openConversation = useCallback(async (summary: ConversationSummary) => {
    if (!activeConnectionId || isStreaming) return
    try {
      const { conversation, messages: stored } = await copilotConversationsApi.get(summary.id)
      let target = activeConnectionId
      if (conversation.connectionId && conversation.connectionId !== activeConnectionId) {
        const { connections } = await qc.fetchQuery({ queryKey: ['connections'], queryFn: connectionsApi.list })
        if (connections.some((c) => c.id === conversation.connectionId)) {
          target = conversation.connectionId
          setActiveConnection(target, conversation.database)
        } else {
          toast.info(t('copilot.history.unavailable'))
        }
      } else if (!conversation.connectionId) {
        toast.info(t('copilot.history.unavailable'))
      }
      openCopilotConversation(target, conversation.id, fromStored(stored))
      setShowHistory(false)
    } catch (e) {
      toast.error(e instanceof Error ? e.message : t('copilot.history.error'))
    }
  }, [activeConnectionId, isStreaming, qc, setActiveConnection, t])

  const newConversation = useCallback(() => {
    if (!activeConnectionId || isStreaming) return
    clearCopilotConversation(activeConnectionId)
    setShowHistory(false)
    inputRef.current?.focus()
  }, [activeConnectionId, isStreaming])

  useEffect(() => {
    if (!pendingExplain || isStreaming || !activeConnectionId) return
    clearPendingExplain()
    const msgs = useCopilotStore.getState().conversations[activeConnectionId] ?? []
    streamResponse(msgs)
  }, [pendingExplain, isStreaming, activeConnectionId, streamResponse])

  const handleSubmit = useCallback(async (said?: string) => {
    const text = (said ?? input).trim()
    const files = attachments.files
    if ((!text && files.length === 0) || !activeConnectionId || isStreaming) return
    stopTyping()
    const userMsg: CopilotMessage = {
      role: 'user',
      content: text,
      ...(files.length ? { files: files.map(({ name, size, type, data, src }) => ({ name, size, type, data, src })) } : {}),
    }
    attachments.clear()
    setInput('')
    await streamResponse([...messages, userMsg])
  }, [input, attachments, activeConnectionId, isStreaming, messages, streamResponse, stopTyping])

  const handleRegenerate = useCallback(async () => {
    if (isStreaming || messages.length < 2) return
    // Remove last assistant message, keep everything up to the last user message
    const withoutLastAssistant = messages.slice(0, -1)
    await streamResponse(withoutLastAssistant, true)
  }, [isStreaming, messages, streamResponse])

  if (!activeConnectionId) {
    return (
      <div className="flex flex-col items-center justify-center h-full gap-2 text-text-muted p-4">
        <Bot className="h-8 w-8 opacity-20" />
        <span className="text-xs text-center">{t('copilot.selectConnection')}</span>
      </div>
    )
  }

  return (
    <div className="flex flex-col h-full bg-background">
      {/* Header */}
      <div className="flex items-center gap-2 h-8 px-3 border-b border-border-subtle bg-surface flex-shrink-0">
        <Sparkles className="h-3.5 w-3.5 text-primary" />
        <span className="text-xs font-semibold">{t('copilot.title')}</span>
        <span className="text-[10px] text-text-muted">
          {copilotInfo?.provider === 'openai'
            ? t('copilot.subtitleOpenai')
            : copilotInfo?.provider === 'openai-compatible'
            ? t('copilot.subtitleCompatible')
            : copilotInfo?.provider === 'mistral'
            ? t('copilot.subtitleMistral')
            : t('copilot.subtitle')}
          {copilotInfo?.model && (
            <span className="ml-1 opacity-60">· {copilotInfo.model}</span>
          )}
        </span>
        <div className="flex-1" />
        <Tip label={t('copilot.history.new')}><Button variant="ghost" size="sm" className="h-5 w-5 p-0"
          aria-label={t('copilot.history.new')} disabled={isStreaming || (messages.length === 0 && !showHistory)}
          onClick={newConversation}>
          <SquarePen className="h-3 w-3" />
        </Button></Tip>
        <Tip label={t(showHistory ? 'copilot.history.back' : 'copilot.history.open')}><Button variant="ghost" size="sm" className={cn('h-5 w-5 p-0', showHistory && 'bg-primary/15 text-primary')}
          aria-label={t(showHistory ? 'copilot.history.back' : 'copilot.history.open')} aria-pressed={showHistory}
          disabled={isStreaming} onClick={() => setShowHistory((v) => !v)}>
          <History className="h-3 w-3" />
        </Button></Tip>
        <Button variant="ghost" size="sm" className="h-5 w-5 p-0" onClick={onClose}>
          <X className="h-3 w-3" />
        </Button>
      </div>

      {showHistory ? (
        <div className="flex-1 min-h-0">
          <CopilotHistory currentId={conversationId} onOpen={(c) => void openConversation(c)} />
        </div>
      ) : (<>
      {/* Messages */}
      <div ref={scrollRef} className="flex-1 overflow-y-auto p-3 space-y-4">
        {messages.length === 0 && (
          <div className="flex flex-col items-center justify-center h-full gap-3 text-text-muted">
            <Bot className="h-10 w-10 opacity-15" />
            <p className="text-xs text-center max-w-[200px]">
              {t('copilot.emptyHint')}
            </p>
            <div className="flex flex-wrap gap-1.5 justify-center">
              {[
                t('copilot.suggestion1'),
                t('copilot.suggestion2'),
                t('copilot.suggestion3'),
                t('copilot.suggestion4'),
              ].map((suggestion) => (
                <button
                  key={suggestion}
                  onClick={() => typeSuggestion(suggestion)}
                  className="px-2.5 py-1 rounded-full border border-border-subtle text-[11px] text-text-muted hover:text-foreground hover:border-primary/30 transition-colors"
                >
                  {suggestion}
                </button>
              ))}
            </div>
          </div>
        )}

        {messages.map((msg, i) => (
          <div key={i} className={cn('flex gap-2', msg.role === 'user' ? 'justify-end' : 'justify-start')}>
            {msg.role === 'assistant' && (
              <div className="flex-shrink-0 mt-0.5">
                <div className="h-5 w-5 rounded-full bg-primary/10 flex items-center justify-center">
                  <Sparkles className="h-3 w-3 text-primary" />
                </div>
              </div>
            )}
            <div className={cn(
              'max-w-[85%] rounded-lg px-3 py-2',
              msg.role === 'user'
                ? 'bg-primary text-primary-foreground text-[13px]'
                : 'bg-surface-raised border border-border-subtle',
            )}>
              {msg.role === 'assistant' ? (
                <>
                  {msg.content
                    ? <MessageContent content={msg.content} onInsertSql={handleInsertSql} t={t} />
                    : isStreaming && i === messages.length - 1
                      ? <span className="text-[13px] text-text-muted animate-pulse">{t('copilot.thinking')}</span>
                      : null}
                  {isStreaming && i === messages.length - 1 && msg.content && (
                    <span className="inline-block w-1.5 h-4 bg-primary/60 animate-pulse rounded-sm ml-0.5" />
                  )}
                  {!isStreaming && i === messages.length - 1 && messages.length >= 2 && (
                    <Tip label={t('copilot.regenerate')}><button
                      onClick={handleRegenerate}
                      className="flex items-center gap-1 mt-1.5 text-[11px] text-text-muted hover:text-foreground transition-colors"
                    >
                      <RefreshCw className="h-3 w-3" />
                      {t('copilot.regenerate')}
                    </button></Tip>
                  )}
                </>
              ) : (
                <div className="space-y-1.5">
                  <AttachmentChips files={msg.files ?? []} tone="onPrimary" />
                  {msg.content ? <p className="whitespace-pre-wrap">{msg.content}</p> : null}
                </div>
              )}
            </div>
          </div>
        ))}
      </div>

      {/* Input: the words, then the files, the microphone and the arrow. */}
      <form
        className="flex-shrink-0 p-3"
        {...attachments.dropZone}
        onSubmit={(e) => { e.preventDefault(); void handleSubmit() }}
      >
        <div
          className={cn(
            'rounded-xl border border-border-subtle bg-surface-overlay transition-colors focus-within:border-primary/50',
            attachments.dragging && 'border-primary bg-primary/5',
          )}
        >
          <AttachmentChips files={attachments.files} onRemove={attachments.remove} className="px-2.5 pt-2.5" />
          <textarea
            ref={inputRef}
            value={input}
            onChange={(e) => {
              stopTyping()
              setInput(e.target.value)
            }}
            onPaste={attachments.onPaste}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault()
                void handleSubmit()
              }
            }}
            placeholder={attachments.dragging ? t('copilot.files.dropHere') : t('copilot.placeholder')}
            rows={1}
            className="block w-full resize-none bg-transparent px-3 pt-2.5 pb-1 text-sm placeholder:text-text-muted focus:outline-none min-h-[36px] max-h-[120px]"
            style={{ height: 'auto', overflow: 'hidden' }}
            onInput={(e) => {
              const el = e.currentTarget
              el.style.height = 'auto'
              el.style.height = `${Math.min(el.scrollHeight, 120)}px`
            }}
          />
          <div className="flex items-center gap-1 px-1.5 pb-1.5">
            <AttachButton attachments={attachments} disabled={isStreaming} />
            <div className="flex-1" />
            <VoiceButton onText={setInput} onSend={(said) => void handleSubmit(said)} disabled={isStreaming} />
            {isStreaming ? (
              <Tip label={t('copilot.stop')}><button
                type="button"
                onClick={() => abortRef.current?.abort()}
                aria-label={t('copilot.stop')}
                className="flex h-7 w-7 items-center justify-center rounded-full bg-foreground text-background transition-transform hover:scale-105"
              >
                <Square className="h-2.5 w-2.5 fill-current" />
              </button></Tip>
            ) : (
              <Tip label={t('copilot.send')}><button
                type="submit"
                disabled={!input.trim() && attachments.files.length === 0}
                aria-label={t('copilot.send')}
                className="flex h-7 w-7 items-center justify-center rounded-full bg-primary text-primary-foreground transition-transform hover:scale-105 disabled:scale-100 disabled:bg-surface-raised disabled:text-text-muted"
              >
                <ArrowUp className="h-4 w-4" strokeWidth={2.4} />
              </button></Tip>
            )}
          </div>
        </div>
      </form>
      </>)}
    </div>
  )
}
