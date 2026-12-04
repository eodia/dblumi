import { useEffect, useRef } from 'react'
import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection, dropCursor, rectangularSelection, crosshairCursor, placeholder as cmPlaceholder } from '@codemirror/view'
import { EditorState, Compartment, type Extension } from '@codemirror/state'
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands'
import { bracketMatching, foldGutter, foldKeymap, indentOnInput, syntaxHighlighting, defaultHighlightStyle } from '@codemirror/language'
import { closeBrackets, closeBracketsKeymap } from '@codemirror/autocomplete'
import { searchKeymap, highlightSelectionMatches } from '@codemirror/search'
import { javascript } from '@codemirror/lang-javascript'
import { sql } from '@codemirror/lang-sql'
import { oneDark } from '@codemirror/theme-one-dark'
import { useThemeStore } from '@/stores/theme.store'
import { cn } from '@/lib/utils'
import { useSearchPanel } from '@/components/editor/SearchPanel'

export type CodeLanguage = 'javascript' | 'json' | 'sql' | 'text'

const baseTheme = EditorView.theme({
  '&': { height: '100%', fontSize: '12px' },
  '.cm-scroller': { overflow: 'auto', fontFamily: "var(--font-mono, 'JetBrains Mono', monospace)" },
  '&.cm-focused': { outline: 'none' },
  '.cm-gutters': { minWidth: '32px' },
})

const lightTheme = EditorView.theme({
  '&': { backgroundColor: 'transparent' },
  '.cm-gutters': { backgroundColor: 'transparent', borderRight: '1px solid hsl(var(--border))' },
})

function languageOf(lang: CodeLanguage): Extension {
  if (lang === 'sql') return sql()
  // No JSON grammar is installed: JavaScript highlights JSON well enough.
  return lang === 'text' ? [] : javascript()
}

/** A small CodeMirror editor following the app theme. */
export function CodeEditor({
  value,
  onChange,
  language = 'javascript',
  readOnly = false,
  className,
  placeholder,
  wrap = false,
}: {
  value: string
  onChange?: ((value: string) => void) | undefined
  language?: CodeLanguage | undefined
  readOnly?: boolean | undefined
  className?: string | undefined
  placeholder?: string | undefined
  wrap?: boolean | undefined
}) {
  const host = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView | null>(null)
  const onChangeRef = useRef(onChange)
  onChangeRef.current = onChange
  const theme = useThemeStore((s) => s.theme)
  const themeComp = useRef(new Compartment())
  const langComp = useRef(new Compartment())
  const roComp = useRef(new Compartment())
  const wrapComp = useRef(new Compartment())
  const searchPanel = useSearchPanel()

  useEffect(() => {
    if (!host.current) return
    const v = new EditorView({
      parent: host.current,
      state: EditorState.create({
        doc: value,
        extensions: [
          lineNumbers(),
          highlightActiveLineGutter(),
          foldGutter(),
          history(),
          drawSelection(),
          dropCursor(),
          // Several cursors: Ctrl+D (next occurrence), Ctrl+Shift+L (all), Ctrl+Alt+Up/Down, Ctrl+click;
          // column selection with Alt+drag.
          EditorState.allowMultipleSelections.of(true),
          rectangularSelection(),
          crosshairCursor(),
          highlightSelectionMatches(),
          indentOnInput(),
          bracketMatching(),
          closeBrackets(),
          highlightActiveLine(),
          searchPanel.extension,
          syntaxHighlighting(defaultHighlightStyle, { fallback: true }),
          keymap.of([indentWithTab, ...closeBracketsKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap, ...defaultKeymap]),
          baseTheme,
          placeholder ? cmPlaceholder(placeholder) : [],
          themeComp.current.of(theme === 'dark' ? oneDark : lightTheme),
          langComp.current.of(languageOf(language)),
          roComp.current.of([EditorState.readOnly.of(readOnly), EditorView.editable.of(!readOnly)]),
          wrapComp.current.of(wrap ? EditorView.lineWrapping : []),
          EditorView.updateListener.of((u) => {
            if (u.docChanged) onChangeRef.current?.(u.state.doc.toString())
          }),
        ],
      }),
    })
    view.current = v
    return () => { v.destroy(); view.current = null }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  useEffect(() => {
    const v = view.current
    if (!v) return
    const current = v.state.doc.toString()
    if (current !== value) v.dispatch({ changes: { from: 0, to: current.length, insert: value } })
  }, [value])

  useEffect(() => {
    view.current?.dispatch({ effects: themeComp.current.reconfigure(theme === 'dark' ? oneDark : lightTheme) })
  }, [theme])
  useEffect(() => {
    view.current?.dispatch({ effects: langComp.current.reconfigure(languageOf(language)) })
  }, [language])
  useEffect(() => {
    view.current?.dispatch({ effects: roComp.current.reconfigure([EditorState.readOnly.of(readOnly), EditorView.editable.of(!readOnly)]) })
  }, [readOnly])
  useEffect(() => {
    view.current?.dispatch({ effects: wrapComp.current.reconfigure(wrap ? EditorView.lineWrapping : []) })
  }, [wrap])

  return (
    <>
      <div ref={host} className={cn('h-full min-h-0 overflow-hidden rounded-md border border-border', className)} />
      {searchPanel.portal}
    </>
  )
}
