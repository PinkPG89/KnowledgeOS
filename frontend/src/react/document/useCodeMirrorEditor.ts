import { cssLanguage } from '@codemirror/lang-css'
import { htmlLanguage } from '@codemirror/lang-html'
import {
  javascriptLanguage,
  jsxLanguage,
  tsxLanguage,
  typescriptLanguage,
} from '@codemirror/lang-javascript'
import { markdown } from '@codemirror/lang-markdown'
import {
  HighlightStyle,
  LanguageDescription,
  LanguageSupport,
  syntaxHighlighting,
} from '@codemirror/language'
import {
  closeSearchPanel,
  highlightSelectionMatches,
  openSearchPanel,
  search,
  searchKeymap,
  searchPanelOpen,
} from '@codemirror/search'
import {
  Decoration,
  EditorView,
  keymap,
  MatchDecorator,
  ViewPlugin,
  type ViewUpdate,
} from '@codemirror/view'
import { tags } from '@lezer/highlight'
import { minimalSetup } from 'codemirror'
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type MutableRefObject,
} from 'react'

const codeLanguages = [
  LanguageDescription.of({
    name: 'javascript',
    alias: ['js', 'mjs', 'cjs'],
    support: new LanguageSupport(javascriptLanguage),
  }),
  LanguageDescription.of({
    name: 'typescript',
    alias: ['ts'],
    support: new LanguageSupport(typescriptLanguage),
  }),
  LanguageDescription.of({
    name: 'jsx',
    support: new LanguageSupport(jsxLanguage),
  }),
  LanguageDescription.of({
    name: 'tsx',
    support: new LanguageSupport(tsxLanguage),
  }),
  LanguageDescription.of({
    name: 'html',
    alias: ['xml', 'svg'],
    support: new LanguageSupport(htmlLanguage),
  }),
  LanguageDescription.of({
    name: 'css',
    alias: ['scss'],
    support: new LanguageSupport(cssLanguage),
  }),
]

const knowledgeOsHighlightStyle = HighlightStyle.define([
  {
    tag: [tags.heading1, tags.heading2, tags.heading3, tags.heading4],
    color: 'var(--accent-strong)',
    fontWeight: '750',
  },
  { tag: tags.strong, color: '#132a1f', fontWeight: '750' },
  { tag: tags.emphasis, color: '#28536b', fontStyle: 'italic' },
  { tag: tags.strikethrough, color: 'var(--muted)', textDecoration: 'line-through' },
  {
    tag: [tags.monospace, tags.special(tags.string)],
    color: '#9a3412',
    backgroundColor: 'color-mix(in srgb, var(--accent) 8%, var(--canvas))',
    borderRadius: '0.25rem',
  },
  { tag: [tags.link, tags.url], color: '#0369a1', textDecoration: 'underline' },
  { tag: tags.quote, color: '#3b5d4f', fontStyle: 'italic' },
  {
    tag: [tags.keyword, tags.controlKeyword, tags.definitionKeyword, tags.moduleKeyword],
    color: '#6d28d9',
    fontWeight: '650',
  },
  {
    tag: [tags.typeName, tags.className, tags.propertyName, tags.attributeName, tags.tagName],
    color: '#0e7490',
  },
  { tag: [tags.string, tags.attributeValue], color: '#15803d' },
  { tag: [tags.number, tags.bool, tags.null, tags.atom], color: '#b45309' },
  { tag: [tags.comment, tags.lineComment, tags.blockComment, tags.meta], color: '#64748b' },
])

const EXTENDED_TOKEN_RE =
  /!\[\[[^\]]+\]\]|\[\[[^\]]+\]\]|==\S(?:.*?[^\s=])?==|\[!(?:NOTE|TIP|IMPORTANT|WARNING|CAUTION|ERROR|INFO)\][+-]?|(?<=^|\s)#[\p{L}\p{N}_/-]*[\p{L}][\p{L}\p{N}_/-]*|\b(?:TODO|FIXME|BUG|WARNING|IMPORTANT|NOTE|DONE|pub|fn|async|await|let|mut|struct|enum|impl|trait|use|mod|const|def|import|from|return|SELECT|FROM|WHERE|INSERT|UPDATE|DELETE)\b/gu

const extendedKeywordDecorator = new MatchDecorator({
  regexp: EXTENDED_TOKEN_RE,
  decoration: (match) => {
    const token = match[0]
    if (token.startsWith('![[')) return Decoration.mark({ class: 'cm-kos-embed' })
    if (token.startsWith('[[')) return Decoration.mark({ class: 'cm-kos-wikilink' })
    if (token.startsWith('==')) return Decoration.mark({ class: 'cm-kos-highlight' })
    if (token.startsWith('[!')) return Decoration.mark({ class: 'cm-kos-callout' })
    if (token.startsWith('#')) return Decoration.mark({ class: 'cm-kos-tag' })
    if (token === 'FIXME' || token === 'BUG') return Decoration.mark({ class: 'cm-kos-kw-danger' })
    if (token === 'TODO' || token === 'WARNING') return Decoration.mark({ class: 'cm-kos-kw-warn' })
    if (token === 'DONE') return Decoration.mark({ class: 'cm-kos-kw-ok' })
    if (token === 'NOTE' || token === 'IMPORTANT')
      return Decoration.mark({ class: 'cm-kos-kw-info' })
    return Decoration.mark({ class: 'cm-kos-kw-code' })
  },
})

const extendedKeywordPlugin = ViewPlugin.fromClass(
  class {
    decorations
    constructor(view: EditorView) {
      this.decorations = extendedKeywordDecorator.createDeco(view)
    }
    update(update: ViewUpdate) {
      this.decorations = extendedKeywordDecorator.updateDeco(update, this.decorations)
    }
  },
  {
    decorations: (instance) => instance.decorations,
  },
)

interface UseCodeMirrorEditorOptions {
  documentPath: string | null
  draft: string
  editing: boolean
  onDraftChange: (documentPath: string, draft: string) => void
  composingRef: MutableRefObject<boolean>
}

export function useCodeMirrorEditor({
  documentPath,
  draft,
  editing,
  onDraftChange,
  composingRef,
}: UseCodeMirrorEditorOptions) {
  const editorHost = useRef<HTMLDivElement>(null)
  const editorView = useRef<EditorView | null>(null)
  const [compositionActive, setCompositionActive] = useState(false)
  const initialDraft = useRef(draft)
  const onDraftChangeRef = useRef(onDraftChange)
  initialDraft.current = draft
  onDraftChangeRef.current = onDraftChange

  useEffect(() => {
    composingRef.current = false
    setCompositionActive(false)
  }, [composingRef, documentPath])

  useLayoutEffect(() => {
    if (!editorHost.current || !documentPath || !editing) return
    const view = new EditorView({
      doc: initialDraft.current,
      parent: editorHost.current,
      extensions: [
        minimalSetup,
        markdown({ codeLanguages }),
        syntaxHighlighting(knowledgeOsHighlightStyle),
        extendedKeywordPlugin,
        search({ top: true }),
        highlightSelectionMatches(),
        keymap.of(searchKeymap),
        EditorView.lineWrapping,
        EditorView.contentAttributes.of({
          'aria-label': `${documentPath} Markdown 편집기`,
          autocapitalize: 'sentences',
          autocorrect: 'on',
          spellcheck: 'true',
        }),
        EditorView.updateListener.of((update) => {
          if (!update.docChanged) return
          const nextDraft = update.state.doc.toString()
          onDraftChangeRef.current(documentPath, nextDraft)
        }),
        EditorView.domEventHandlers({
          compositionstart: () => {
            composingRef.current = true
            setCompositionActive(true)
            return false
          },
          compositionend: () => {
            composingRef.current = false
            setCompositionActive(false)
            return false
          },
        }),
      ],
    })
    editorView.current = view
    return () => {
      view.destroy()
      if (editorView.current === view) editorView.current = null
    }
  }, [composingRef, documentPath, editing])

  useLayoutEffect(() => {
    const view = editorView.current
    if (!view || view.composing || composingRef.current) return
    if (view.state.doc.toString() !== draft) {
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: draft } })
    }
  }, [composingRef, draft, editing])

  const toggleSearch = useCallback(() => {
    const view = editorView.current
    if (!view) return
    if (searchPanelOpen(view.state)) {
      closeSearchPanel(view)
    } else {
      openSearchPanel(view)
    }
  }, [])

  return { editorHost, editorView, compositionActive, toggleSearch }
}
