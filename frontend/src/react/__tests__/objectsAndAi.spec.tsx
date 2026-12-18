import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'

import AiDraftPanel from '../ai/AiDraftPanel'
import ObjectsPanel from '../objects/ObjectsPanel'
import type { AiDraftClient } from '@/services/aiDraftClient'
import type { ObjectClient } from '@/services/objectClient'

describe('React ObjectsPanel & AiDraftPanel', () => {
  let container: HTMLDivElement
  let root: Root

  afterEach(async () => {
    if (root) await act(async () => root.unmount())
    container?.remove()
    vi.restoreAllMocks()
  })

  it('lists PostgreSQL-backed Ink objects and renders detail with SVG stroke preview', async () => {
    const objectClient: ObjectClient = {
      listObjects: vi.fn().mockResolvedValue([
        {
          object_id: '01985000-0000-7000-8000-000000000010',
          object_type: 'ink_note',
          revision: 1,
          title: '합성 필기 노트',
          tags: ['ink'],
          owner_account: 'editor',
          scope_root: 'team/notes',
          manifest_hash: 'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
          original_blob_id:
            'sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
          original_media_type: 'application/vnd.knowledgeos.ink+json',
          original_size_bytes: 512,
          captured_at: '2026-12-18T00:00:00Z',
          received_at: '2026-12-18T00:00:01Z',
          updated_at: '2026-12-18T00:00:01Z',
        },
      ]),
      getObject: vi.fn().mockResolvedValue({
        object: {
          object_id: '01985000-0000-7000-8000-000000000010',
          object_type: 'ink_note',
          revision: 1,
          title: '합성 필기 노트',
          tags: ['ink'],
          owner_account: 'editor',
          scope_root: 'team/notes',
          manifest_hash: 'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
          original_blob_id:
            'sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
          original_media_type: 'application/vnd.knowledgeos.ink+json',
          original_size_bytes: 512,
          captured_at: '2026-12-18T00:00:00Z',
          received_at: '2026-12-18T00:00:01Z',
          updated_at: '2026-12-18T00:00:01Z',
        },
        manifest: {},
        ink_document: {
          schema_version: 1,
          document_id: '01985000-0000-7000-8000-000000000011',
          canvas: {
            width_um: 420000,
            height_um: 297000,
            background: '#ffffffff',
          },
          timeline: {
            duration_us: 12000,
            clock: 'capture_monotonic',
          },
          layers: [
            {
              layer_id: '01985000-0001-7000-8000-000000000012',
              name: 'page-1',
              visible: true,
              locked: false,
              strokes: [
                {
                  stroke_id: '01985000-0002-7000-8000-000000000013',
                  tool: 'pen',
                  brush: {
                    color: '#1f2937ff',
                    size_um: 700,
                  },
                  samples: [
                    {
                      x_um: 12000,
                      y_um: 18000,
                      elapsed_us: 0,
                      pressure_milli: 500,
                      tilt_millirad: 100,
                      orientation_millirad: 200,
                    },
                    {
                      x_um: 50000,
                      y_um: 80000,
                      elapsed_us: 12000,
                      pressure_milli: 620,
                      tilt_millirad: 120,
                      orientation_millirad: 220,
                    },
                  ],
                },
              ],
            },
          ],
        },
      }),
    }

    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
    await act(async () => root.render(<ObjectsPanel client={objectClient} />))

    const itemButton = Array.from(container.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('합성 필기 노트'),
    )
    expect(itemButton).toBeTruthy()
    await act(async () => {
      itemButton!.click()
    })

    expect(container.textContent).toContain('01985000-0000-7000-8000-000000000010')
    expect(container.textContent).toContain('rev 1')
    expect(container.querySelector('svg polyline')).toBeTruthy()
  })

  it('generates grounded AI draft with clickable citations and accepts it as a note', async () => {
    const onOpen = vi.fn()
    const aiClient: AiDraftClient = {
      generateDraft: vi.fn().mockResolvedValue({
        query: '아키텍처',
        title: '아키텍처 정리 초안',
        citations: [
          {
            source_kind: 'markdown',
            path: 'team/notes/아키텍처 결정.md',
            title: '아키텍처 결정',
            snippet: '단일 Axum 백엔드',
            hash: 'sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc',
          },
        ],
        draft_markdown: '# 아키텍처 정리 초안\n\n[[team/notes/아키텍처 결정|아키텍처 결정]]\n',
      }),
      acceptDraft: vi.fn().mockResolvedValue({
        path: 'team/notes/아키텍처 정리 초안.md',
        content: '# 아키텍처 정리 초안\n',
        hash: 'sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd',
      }),
    }

    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
    await act(async () =>
      root.render(
        <AiDraftPanel client={aiClient} canEdit={true} root="team/notes" onOpen={onOpen} />,
      ),
    )

    const input = container.querySelector('input[type="text"]') as HTMLInputElement
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!
      setter.call(input, '아키텍처')
      input.dispatchEvent(new Event('input', { bubbles: true }))
    })

    const form = container.querySelector('form')!
    await act(async () => {
      form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    })

    expect(aiClient.generateDraft).toHaveBeenCalledWith('아키텍처')
    const citeButton = Array.from(container.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('아키텍처 결정 (team/notes/아키텍처 결정.md)'),
    )
    expect(citeButton).toBeTruthy()
    await act(async () => {
      citeButton!.click()
    })
    expect(onOpen).toHaveBeenCalledWith('team/notes/아키텍처 결정.md')

    const acceptButton = Array.from(container.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('노트로 채택'),
    )
    expect(acceptButton).toBeTruthy()
    await act(async () => {
      acceptButton!.click()
    })
    expect(aiClient.acceptDraft).toHaveBeenCalledWith(
      'team/notes/아키텍처 정리 초안.md',
      '# 아키텍처 정리 초안\n\n[[team/notes/아키텍처 결정|아키텍처 결정]]\n',
      ['team/notes/아키텍처 결정.md'],
    )
    expect(onOpen).toHaveBeenCalledWith('team/notes/아키텍처 정리 초안.md')
  })
})
