export interface ObjectSummary {
  object_id: string
  object_type: 'voice_note' | 'ink_note'
  revision: number
  title: string
  tags: string[]
  owner_account: string
  scope_root: string
  manifest_hash: string
  original_blob_id: string
  original_media_type: string
  original_size_bytes: number
  captured_at: string
  received_at: string
  updated_at: string
}

export interface InkCanvasV1 {
  width_um: number
  height_um: number
  background: string
}

export interface InkTimelineV1 {
  duration_us: number
  clock: string
}

export interface InkBrushV1 {
  color: string
  size_um: number
}

export interface InkSampleV1 {
  x_um: number
  y_um: number
  elapsed_us: number
  pressure_milli: number
  tilt_millirad: number
  orientation_millirad: number
}

export interface InkStrokeV1 {
  stroke_id: string
  tool: 'pen' | 'highlighter'
  brush: InkBrushV1
  samples: InkSampleV1[]
}

export interface InkLayerV1 {
  layer_id: string
  name: string
  visible: boolean
  locked: boolean
  strokes: InkStrokeV1[]
}

export interface InkDocumentView {
  schema_version: number
  document_id: string
  canvas: InkCanvasV1
  timeline: InkTimelineV1
  layers: InkLayerV1[]
  extensions?: Record<string, unknown>
}

export interface ObjectDetail {
  object: ObjectSummary
  manifest: Record<string, unknown>
  ink_document?: InkDocumentView
}

export interface ObjectClient {
  listObjects(): Promise<ObjectSummary[]>
  getObject(objectId: string): Promise<ObjectDetail>
}

export class HttpObjectClient implements ObjectClient {
  constructor(private readonly fetchImpl: typeof fetch = fetch) {}

  async listObjects(): Promise<ObjectSummary[]> {
    const response = await this.fetchImpl('/api/objects', { cache: 'no-store' })
    if (!response.ok) {
      throw new Error(`Object list failed (${response.status})`)
    }
    const data = (await response.json()) as { objects: ObjectSummary[] }
    return data.objects
  }

  async getObject(objectId: string): Promise<ObjectDetail> {
    const response = await this.fetchImpl(`/api/objects/${encodeURIComponent(objectId)}`, {
      cache: 'no-store',
    })
    if (!response.ok) {
      throw new Error(`Object load failed (${response.status})`)
    }
    return (await response.json()) as ObjectDetail
  }
}
