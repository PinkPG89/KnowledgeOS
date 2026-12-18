import { useCallback, useEffect, useState } from 'react'

import type { ObjectClient, ObjectDetail, ObjectSummary } from '@/services/objectClient'

export interface ObjectsPanelProps {
  client?: ObjectClient
}

export default function ObjectsPanel({ client }: ObjectsPanelProps) {
  const [objects, setObjects] = useState<ObjectSummary[]>([])
  const [selected, setSelected] = useState<ObjectDetail | null>(null)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState('')

  const reload = useCallback(async () => {
    if (!client) return
    setLoading(true)
    setError('')
    try {
      const list = await client.listObjects()
      setObjects(list)
    } catch {
      setError('PostgreSQL Object 저장소에 연결할 수 없습니다.')
    } finally {
      setLoading(false)
    }
  }, [client])

  useEffect(() => {
    void reload()
  }, [reload])

  async function openObject(objectId: string) {
    if (!client) return
    setLoading(true)
    setError('')
    try {
      const detail = await client.getObject(objectId)
      setSelected(detail)
    } catch {
      setError('Object 상세 정보를 불러오지 못했습니다.')
    } finally {
      setLoading(false)
    }
  }

  const inkDoc = selected?.ink_document
  const visibleLayers = inkDoc?.layers.filter((layer) => layer.visible) ?? []

  return (
    <section className="navigation__panel" aria-label="Knowledge Objects">
      <div
        style={{
          display: 'flex',
          justifyContent: 'space-between',
          alignItems: 'center',
          marginBottom: 8,
        }}
      >
        <strong>객체 ({objects.length})</strong>
        <button type="button" onClick={() => void reload()} disabled={loading || !client}>
          새로고침
        </button>
      </div>
      {error && <p role="alert">{error}</p>}
      {!error && !loading && objects.length === 0 && <p>게시된 Object가 없습니다.</p>}
      <ul style={{ listStyle: 'none', padding: 0, margin: 0, display: 'grid', gap: 6 }}>
        {objects.map((item) => (
          <li key={item.object_id}>
            <button
              type="button"
              onClick={() => void openObject(item.object_id)}
              style={{ width: '100%', textAlign: 'left', padding: '6px 8px' }}
            >
              <div>{item.title}</div>
              <small>
                rev {item.revision} · {item.object_id.slice(0, 13)}…
              </small>
            </button>
          </li>
        ))}
      </ul>
      {selected && (
        <article
          aria-label="선택된 Object 상세"
          style={{ marginTop: 12, padding: 10, border: '1px solid currentColor', borderRadius: 6 }}
        >
          <h3 style={{ margin: '0 0 4px' }}>{selected.object.title}</h3>
          <p style={{ margin: '0 0 4px', fontSize: 12 }}>
            ID: <code>{selected.object.object_id}</code> · rev {selected.object.revision}
          </p>
          <p style={{ margin: '0 0 8px', fontSize: 12 }}>
            원본 Blob: <code>{selected.object.original_blob_id.slice(0, 23)}…</code>
          </p>
          {inkDoc && (
            <svg
              role="img"
              aria-label="필기 원본 미리보기"
              viewBox={`0 0 ${inkDoc.canvas.width_um} ${inkDoc.canvas.height_um}`}
              style={{
                width: '100%',
                maxHeight: 220,
                background: inkDoc.canvas.background || '#ffffffff',
                border: '1px solid rgba(148, 163, 184, 0.4)',
                borderRadius: 4,
              }}
            >
              {visibleLayers.flatMap((layer) =>
                layer.strokes.map((stroke) => {
                  const strokeWidth = Math.max(stroke.brush.size_um, 1400)
                  if (stroke.samples.length === 1) {
                    const only = stroke.samples[0]
                    if (!only) return null
                    return (
                      <circle
                        key={stroke.stroke_id}
                        cx={only.x_um}
                        cy={only.y_um}
                        r={strokeWidth / 2}
                        fill={stroke.brush.color}
                      />
                    )
                  }
                  return (
                    <polyline
                      key={stroke.stroke_id}
                      fill="none"
                      stroke={stroke.brush.color}
                      strokeWidth={strokeWidth}
                      strokeLinecap={stroke.tool === 'highlighter' ? 'square' : 'round'}
                      strokeLinejoin="round"
                      points={stroke.samples.map((s) => `${s.x_um},${s.y_um}`).join(' ')}
                    />
                  )
                }),
              )}
            </svg>
          )}
        </article>
      )}
    </section>
  )
}
