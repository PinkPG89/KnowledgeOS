import { beforeEach, vi } from 'vitest'

import { createMatchMediaController } from './matchMedia'

vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)

function createMemoryStorage(): Storage {
  const entries = new Map<string, string>()

  return {
    get length() {
      return entries.size
    },
    clear() {
      entries.clear()
    },
    getItem(key: string) {
      return entries.has(String(key)) ? (entries.get(String(key)) ?? null) : null
    },
    key(index: number) {
      return Array.from(entries.keys())[index] ?? null
    },
    removeItem(key: string) {
      entries.delete(String(key))
    },
    setItem(key: string, value: string) {
      entries.set(String(key), String(value))
    },
  }
}

function installStorage(name: 'localStorage' | 'sessionStorage'): Storage {
  const storage = createMemoryStorage()
  Object.defineProperty(globalThis, name, {
    configurable: true,
    enumerable: true,
    writable: true,
    value: storage,
  })
  if (typeof window !== 'undefined' && window !== globalThis) {
    Object.defineProperty(window, name, {
      configurable: true,
      enumerable: true,
      writable: true,
      value: storage,
    })
  }
  return storage
}

Range.prototype.getClientRects = vi.fn(() => ({
  length: 0,
  item: () => null,
  [Symbol.iterator]: function* () {},
})) as typeof Range.prototype.getClientRects

Range.prototype.getBoundingClientRect = vi.fn(
  () => new DOMRect(),
) as typeof Range.prototype.getBoundingClientRect

beforeEach(() => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  installStorage('localStorage')
  installStorage('sessionStorage')
  const controller = createMatchMediaController(true)
  vi.stubGlobal(
    'matchMedia',
    vi.fn(() => controller.mediaQuery),
  )
  vi.stubGlobal(
    'fetch',
    vi.fn(
      async () =>
        new Response(JSON.stringify({ path: '', entries: [] }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }),
    ),
  )
})
