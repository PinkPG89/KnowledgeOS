import { act, type ComponentProps } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'

import Navigation from '../navigation/Navigation'
import { markdownClient, markdownCreateClient } from '@/services/markdownClient'
import { searchClient } from '@/services/searchClient'
import { treeClient } from '@/services/treeClient'

describe('React Navigation', () => {
  let container: HTMLDivElement
  let root: Root

  afterEach(async () => {
    if (root) await act(async () => root.unmount())
    container?.remove()
    vi.restoreAllMocks()
  })

  async function mount(props: Omit<ComponentProps<typeof Navigation>, 'access'>) {
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
    await act(async () =>
      root.render(
        <Navigation
          {...props}
          access={{
            canEdit: true,
            root: '',
            draftNamespace: 'test',
            markdownClient: {
              readFile: markdownClient.readFile.bind(markdownClient),
              updateFile: markdownClient.updateFile.bind(markdownClient),
              createFile: markdownCreateClient.createFile.bind(markdownCreateClient),
            },
            treeClient,
            searchClient,
          }}
        />,
      ),
    )
  }

  it('loads child directories on expansion and opens a selected Markdown file', async () => {
    const listDirectory = vi.spyOn(treeClient, 'listDirectory').mockImplementation(async (path) => {
      if (!path)
        return {
          path,
          entries: [
            {
              kind: 'directory',
              name: 'notes',
              path: 'notes',
              modifiedAt: '2026-01-01T00:00:00.000Z',
            },
          ],
        }
      return {
        path,
        entries: [
          {
            kind: 'file',
            name: 'idea.md',
            path: 'notes/idea.md',
            size: 0,
            modifiedAt: '2026-01-01T00:00:00.000Z',
          },
        ],
      }
    })
    const onOpen = vi.fn()
    await mount({ activePath: null, onOpen, mode: 'files', onModeChange: vi.fn() })
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })

    const folder = container.querySelector('[role="treeitem"]') as HTMLLIElement
    await act(async () => folder.click())
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    expect(listDirectory).toHaveBeenNthCalledWith(2, 'notes')

    const file = [...container.querySelectorAll('[role="treeitem"]')].find((row) =>
      row.textContent?.includes('idea.md'),
    ) as HTMLLIElement
    await act(async () => file.click())
    expect(onOpen).toHaveBeenCalledWith('notes/idea.md')
  })

  it('submits search and opens a returned result', async () => {
    vi.spyOn(treeClient, 'listDirectory').mockResolvedValue({ path: '', entries: [] })
    vi.spyOn(searchClient, 'search').mockResolvedValue({
      query: 'garden',
      limit: 20,
      results: [{ path: 'notes/garden.md', title: 'Garden notes', snippet: 'plants', score: -1 }],
    })
    const onOpen = vi.fn()
    await mount({ activePath: null, onOpen, mode: 'search', onModeChange: vi.fn() })
    const input = container.querySelector('input[type="search"]') as HTMLInputElement
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!
      setter.call(input, 'garden')
      input.dispatchEvent(new Event('input', { bubbles: true }))
    })
    await act(async () =>
      container
        .querySelector('form')!
        .dispatchEvent(new Event('submit', { bubbles: true, cancelable: true })),
    )
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    const result = container.querySelector('[role="option"]') as HTMLButtonElement
    expect(result.textContent).toContain('Garden notes')
    await act(async () => result.click())
    expect(onOpen).toHaveBeenCalledWith('notes/garden.md')
  })

  it('creates a Markdown file inside the focused directory and opens it', async () => {
    vi.spyOn(treeClient, 'listDirectory').mockImplementation(async (path) => ({
      path,
      entries: path
        ? []
        : [
            {
              kind: 'directory',
              name: 'notes',
              path: 'notes',
              modifiedAt: '2026-01-01T00:00:00.000Z',
            },
          ],
    }))
    const createFile = vi.spyOn(markdownCreateClient, 'createFile').mockResolvedValue({
      path: 'notes/new-note.md',
      content: '',
      hash: `sha256:${'a'.repeat(64)}`,
      size: 0,
      modifiedAt: '2026-01-01T00:00:00.000Z',
    })
    const onOpen = vi.fn()
    await mount({ activePath: null, onOpen, mode: 'files', onModeChange: vi.fn() })
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    await act(async () => (container.querySelector('[role="treeitem"]') as HTMLLIElement).focus())
    await act(async () =>
      (container.querySelector('[aria-label="선택 위치에 새 문서"]') as HTMLButtonElement).click(),
    )

    const input = container.querySelector('#document-name') as HTMLInputElement
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!
      setter.call(input, 'new-note')
      input.dispatchEvent(new Event('input', { bubbles: true }))
    })
    await act(async () =>
      (container.querySelector('.navigation__inline-create') as HTMLFormElement).requestSubmit(),
    )
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })

    expect(createFile).toHaveBeenCalledWith('notes/new-note.md', '')
    expect(onOpen).toHaveBeenCalledWith('notes/new-note.md')
  })

  it('supports ArrowRight and Enter keyboard navigation in the tree', async () => {
    vi.spyOn(treeClient, 'listDirectory').mockImplementation(async (path) => ({
      path,
      entries: path
        ? [
            {
              kind: 'file',
              name: 'idea.md',
              path: 'notes/idea.md',
              size: 0,
              modifiedAt: '2026-01-01T00:00:00.000Z',
            },
          ]
        : [
            {
              kind: 'directory',
              name: 'notes',
              path: 'notes',
              modifiedAt: '2026-01-01T00:00:00.000Z',
            },
          ],
    }))
    const onOpen = vi.fn()
    await mount({ activePath: null, onOpen, mode: 'files', onModeChange: vi.fn() })
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    const folder = container.querySelector('[role="treeitem"]') as HTMLLIElement
    await act(async () => folder.focus())
    await act(async () =>
      folder.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true, cancelable: true }),
      ),
    )
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    const file = [...container.querySelectorAll('[role="treeitem"]')].find((row) =>
      row.textContent?.includes('idea.md'),
    ) as HTMLLIElement
    await act(async () =>
      file.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }),
      ),
    )
    expect(onOpen).toHaveBeenCalledWith('notes/idea.md')
  })
})
