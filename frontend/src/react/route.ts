import { encodeCanonicalPath, isMarkdownPath } from '@/utils/canonicalPath'

type WorkspaceRoute =
  | { kind: 'workspace' }
  | { kind: 'document'; path: string }
  | { kind: 'not-found' }

export function documentUrl(path: string): string {
  return `/files/${encodeCanonicalPath(path)}`
}

export function readWorkspaceRoute(pathname: string): WorkspaceRoute {
  if (pathname === '/') return { kind: 'workspace' }
  if (!pathname.startsWith('/files/')) return { kind: 'not-found' }

  try {
    const segments = pathname.slice('/files/'.length).split('/').map(decodeURIComponent)
    const path = segments.join('/')
    if (segments.every((segment) => !segment.includes('/')) && isMarkdownPath(path)) {
      return { kind: 'document', path }
    }
  } catch {
    return { kind: 'not-found' }
  }

  return { kind: 'not-found' }
}
