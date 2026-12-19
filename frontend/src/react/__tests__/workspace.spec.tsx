import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { createMemoryRouter, RouterProvider } from 'react-router'
import { afterEach, describe, expect, it, vi } from 'vitest'

import PwaNotice from '../workspace/PwaNotice'
import Workspace from '../workspace/Workspace'
import type { WorkspaceAccess } from '../session/webSession'

const registerSwMock = vi.fn()

vi.mock('virtual:pwa-register', () => ({
  registerSW: (options: unknown) => registerSwMock(options),
}))

function createAccess(): WorkspaceAccess {
  return {
    canEdit: true,
    root: '',
    draftNamespace: 'owner',
    markdownClient: {
      readFile: vi.fn().mockResolvedValue({
        path: 'notes/가이드.md',
        content: '# 한글 가이드',
        hash: `sha256:${'a'.repeat(64)}`,
        size: 16,
        modifiedAt: '2026-12-18T00:00:00.000Z',
      }),
      updateFile: vi.fn(),
      createFile: vi.fn(),
    },
    treeClient: {
      listDirectory: vi.fn().mockResolvedValue({ path: '', entries: [] }),
    },
    searchClient: {
      search: vi.fn().mockResolvedValue({ query: '', limit: 20, results: [] }),
    },
  }
}

describe('React Workspace & PwaNotice', () => {
  let container: HTMLDivElement
  let root: Root

  afterEach(async () => {
    if (root) await act(async () => root.unmount())
    container?.remove()
    registerSwMock.mockReset()
    vi.restoreAllMocks()
  })

  it('tracks online/offline status and renders unknown routes safely', async () => {
    registerSwMock.mockReturnValue(vi.fn().mockResolvedValue(undefined))
    const access = createAccess()
    const router = createMemoryRouter(
      [
        {
          path: '*',
          element: (
            <Workspace
              account="owner"
              access={access}
              onLogout={vi.fn()}
              logoutPending={false}
              logoutError=""
            />
          ),
        },
      ],
      { initialEntries: ['/unknown-route'] },
    )

    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)

    await act(async () => {
      root.render(<RouterProvider router={router} />)
    })

    expect(container.textContent).toContain('문서를 찾을 수 없습니다')

    const status = container.querySelector('.workspace-connection') as HTMLSpanElement
    expect(status.dataset.online).toBe('true')
    expect(status.textContent).toContain('온라인')

    Object.defineProperty(navigator, 'onLine', { configurable: true, value: false })
    await act(async () => {
      window.dispatchEvent(new Event('offline'))
    })
    expect(status.dataset.online).toBe('false')
    expect(status.textContent).toContain('오프라인')

    Object.defineProperty(navigator, 'onLine', { configurable: true, value: true })
    await act(async () => {
      window.dispatchEvent(new Event('online'))
    })
    expect(status.dataset.online).toBe('true')
  })

  it('shows PWA offline-ready and update notices and confirms before reloading dirty drafts', async () => {
    let callbacks: {
      onOfflineReady?: () => void
      onNeedRefresh?: () => void
    } = {}
    const updateServiceWorker = vi.fn().mockResolvedValue(undefined)
    registerSwMock.mockImplementation((opts) => {
      callbacks = opts as typeof callbacks
      return updateServiceWorker
    })

    const confirmSpy = vi
      .spyOn(window, 'confirm')
      .mockReturnValueOnce(false)
      .mockReturnValueOnce(true)

    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)

    await act(async () => {
      root.render(<PwaNotice dirty={true} />)
    })
    await act(async () => {
      await Promise.resolve()
    })

    await act(async () => {
      callbacks.onOfflineReady?.()
    })
    expect(container.textContent).toContain('오프라인에서 작업 화면을 열 수 있습니다.')

    await act(async () => {
      callbacks.onNeedRefresh?.()
    })
    expect(container.textContent).toContain('새 버전이 준비됐습니다.')

    const updateButton = Array.from(container.querySelectorAll('button')).find(
      (b) => b.textContent === '업데이트',
    ) as HTMLButtonElement

    // First click cancelled by user confirmation because draft is dirty
    await act(async () => {
      updateButton.click()
    })
    expect(confirmSpy).toHaveBeenCalledTimes(1)
    expect(updateServiceWorker).not.toHaveBeenCalled()

    // Second click confirmed -> triggers reload update
    await act(async () => {
      updateButton.click()
    })
    expect(confirmSpy).toHaveBeenCalledTimes(2)
    expect(updateServiceWorker).toHaveBeenCalledWith(true)
  })
})
