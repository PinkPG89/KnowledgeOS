import { markdown } from '@codemirror/lang-markdown'
import { EditorView, minimalSetup } from 'codemirror'
import { useEffect, useLayoutEffect, useRef, useState, type MutableRefObject } from 'react'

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
  }, [documentPath])

  useLayoutEffect(() => {
    if (!editorHost.current || !documentPath || !editing) return
    const view = new EditorView({
      doc: initialDraft.current,
      parent: editorHost.current,
      extensions: [
        minimalSetup,
        markdown(),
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
  }, [documentPath, editing])

  useLayoutEffect(() => {
    const view = editorView.current
    if (!view || view.composing || composingRef.current) return
    if (view.state.doc.toString() !== draft) {
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: draft } })
    }
  }, [draft, editing])

  return { editorHost, editorView, compositionActive }
}
