import { readFileSync } from 'node:fs'

import { describe, expect, it } from 'vitest'

import { documentUrl, readWorkspaceRoute } from '../route'

describe('React workspace entry', () => {
  it('boots the React workspace from the normal application entry', () => {
    const html = readFileSync('index.html', 'utf8')

    expect(html).toContain('src="/src/react/main.tsx"')
  })

  it('round-trips Unicode, spaces and encoded delimiters exactly once', () => {
    const path = '자료 폴더/요약 #%2F.md'

    expect(documentUrl(path)).toBe(
      '/files/%EC%9E%90%EB%A3%8C%20%ED%8F%B4%EB%8D%94/%EC%9A%94%EC%95%BD%20%23%252F.md',
    )
    expect(readWorkspaceRoute(documentUrl(path))).toEqual({ kind: 'document', path })
  })

  it('distinguishes the workspace, unknown routes and malformed document links', () => {
    expect(readWorkspaceRoute('/')).toEqual({ kind: 'workspace' })
    expect(readWorkspaceRoute('/other')).toEqual({ kind: 'not-found' })
    expect(readWorkspaceRoute('/files/%ZZ')).toEqual({ kind: 'not-found' })
    expect(readWorkspaceRoute('/files/folder%2Ffile.md')).toEqual({ kind: 'not-found' })
    expect(readWorkspaceRoute('/files/%2E%2E/note.md')).toEqual({ kind: 'not-found' })
  })
})
