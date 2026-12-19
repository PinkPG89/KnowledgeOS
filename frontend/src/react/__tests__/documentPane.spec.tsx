import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'

import DocumentPane from '../document/DocumentPane'
import type { WorkspaceAccess } from '../session/webSession'
import { MarkdownClientError } from '@/services/markdownClient'
import { searchClient } from '@/services/searchClient'
import { treeClient } from '@/services/treeClient'

const HASH_V1 = `sha256:${'1'.repeat(64)}`
const HASH_V2 = `sha256:${'2'.repeat(64)}`

function createAccess(overrides: Partial<WorkspaceAccess> = {}): WorkspaceAccess {
  return {
    canEdit: true,
    root: '',
    draftNamespace: 'test-account',
    markdownClient: {
      readFile: vi.fn().mockResolvedValue({
        path: 'notes/guide.md',
        content: '# 운영 가이드\n\n[다른 문서](./next.md)\n\n```bash\necho "안녕"\n```\n',
        hash: HASH_V1,
        size: 64,
        modifiedAt: '2026-12-18T00:00:00.000Z',
      }),
      updateFile: vi.fn().mockResolvedValue({
        path: 'notes/guide.md',
        content: '# 운영 가이드\n\n수정됨\n',
        hash: HASH_V2,
        size: 32,
        modifiedAt: '2026-12-18T00:01:00.000Z',
      }),
      createFile: vi.fn(),
    },
    treeClient,
    searchClient,
    ...overrides,
  }
}

describe('React DocumentPane', () => {
  let container: HTMLDivElement
  let root: Root

  afterEach(async () => {
    if (root) await act(async () => root.unmount())
    container?.remove()
    vi.restoreAllMocks()
  })

  async function flush() {
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
  }

  it('loads document preview, routes relative Markdown links, and copies code blocks', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    })

    const access = createAccess()
    const onOpen = vi.fn()
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)

    try {
      await act(async () =>
        root.render(
          <DocumentPane
            access={access}
            path="notes/guide.md"
            onDirtyChange={vi.fn()}
            onOpen={onOpen}
          />,
        ),
      )
      await flush()

      expect(container.querySelector('h1')?.textContent).toBe('guide.md')
      expect(container.querySelector('.react-document__path')?.textContent).toBe('notes')
      expect(container.querySelector('.react-document__preview h1')?.textContent).toBe(
        '운영 가이드',
      )

      const link = container.querySelector('.react-document__preview a') as HTMLAnchorElement
      await act(async () => {
        link.click()
      })
      expect(onOpen).toHaveBeenCalledWith('notes/next.md')

      const copyButton = container.querySelector('[data-copy-code]') as HTMLButtonElement
      await act(async () => {
        copyButton.click()
      })
      await flush()
      expect(writeText).toHaveBeenCalledWith('echo "안녕"\n')
      expect(copyButton.textContent).toBe('복사됨')
    } finally {
      if (originalClipboard) {
        Object.defineProperty(navigator, 'clipboard', originalClipboard)
      } else {
        Reflect.deleteProperty(navigator, 'clipboard')
      }
    }
  })

  it('hides edit and save controls for read-only accounts', async () => {
    const access = createAccess({ canEdit: false })
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)

    await act(async () =>
      root.render(
        <DocumentPane
          access={access}
          path="notes/guide.md"
          onDirtyChange={vi.fn()}
          onOpen={vi.fn()}
        />,
      ),
    )
    await flush()

    expect(container.querySelector('.react-document__controls')).toBeNull()
    expect(container.querySelector('.react-document__save')).toBeNull()
  })

  it('renders retryable load errors and reloads when requested', async () => {
    const readFile = vi
      .fn()
      .mockRejectedValueOnce(new MarkdownClientError('server_error', '일시적 오류', 503))
      .mockResolvedValueOnce({
        path: 'notes/guide.md',
        content: '# 복구됨',
        hash: HASH_V1,
        size: 12,
        modifiedAt: '2026-12-18T00:00:00.000Z',
      })
    const access = createAccess({
      markdownClient: {
        readFile,
        updateFile: vi.fn(),
        createFile: vi.fn(),
      },
    })

    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)

    await act(async () =>
      root.render(
        <DocumentPane
          access={access}
          path="notes/guide.md"
          onDirtyChange={vi.fn()}
          onOpen={vi.fn()}
        />,
      ),
    )
    await flush()

    expect(container.textContent).toContain('문서를 열지 못했습니다.')
    const retryButton = Array.from(container.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('다시 시도'),
    )
    expect(retryButton).toBeTruthy()
    await act(async () => {
      retryButton!.click()
    })
    await flush()

    expect(readFile).toHaveBeenCalledTimes(2)
    expect(container.querySelector('.react-document__preview h1')?.textContent).toBe('복구됨')
  })

  it('handles 409 write conflict by preserving the draft and blocking blind overwrite', async () => {
    const updateFile = vi
      .fn()
      .mockRejectedValue(new MarkdownClientError('write_conflict', '충돌', 409, HASH_V2))
    const access = createAccess({
      markdownClient: {
        readFile: vi.fn().mockResolvedValue({
          path: 'notes/guide.md',
          content: '# 원문',
          hash: HASH_V1,
          size: 8,
          modifiedAt: '2026-12-18T00:00:00.000Z',
        }),
        updateFile,
        createFile: vi.fn(),
      },
    })
    const onDirtyChange = vi.fn()

    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)

    await act(async () =>
      root.render(
        <DocumentPane
          access={access}
          path="notes/guide.md"
          onDirtyChange={onDirtyChange}
          onOpen={vi.fn()}
        />,
      ),
    )
    await flush()

    // Switch to edit mode
    const editButton = Array.from(container.querySelectorAll('button')).find(
      (b) => b.textContent === '편집',
    ) as HTMLButtonElement
    await act(async () => {
      editButton.click()
    })

    // Type via toolbar button (prefix H1 -> changes content in CodeMirror)
    const h1Button = container.querySelector('button[aria-label="굵게"]') as HTMLButtonElement
    await act(async () => {
      h1Button.click()
    })
    await flush()

    expect(onDirtyChange).toHaveBeenLastCalledWith(true)

    const saveButton = container.querySelector('.react-document__save') as HTMLButtonElement
    expect(saveButton.disabled).toBe(false)
    await act(async () => {
      saveButton.click()
    })
    await flush()

    expect(updateFile).toHaveBeenCalledTimes(1)
    expect(container.textContent).toContain('서버의 문서가 먼저 변경되었습니다.')
    expect(saveButton.disabled).toBe(true)
  })
})
