/**
 * [Canonical Path & Date Utilities]
 * 
 * 시스템 표준 상대 경로 규칙(정규화 상대 경로, 마크다운 확장자 검증, 부모 경로 추출, RFC3339 날짜 검증 등)을
 * 처리하는 공통 유틸리티 모듈입니다.
 */

/** 표준 정규화 상대 경로 검증 (슬래시 시작/끝 금지, 숨김 파일/. / .. 금지 등) */
export function isCanonicalRelativePath(path: string): boolean {
  if (!path || path.startsWith('/') || path.endsWith('/') || path.includes('\\')) return false

  return path.split('/').every((segment) => {
    if (!segment || segment === '.' || segment === '..' || segment.startsWith('.')) return false
    return !Array.from(segment).some((character) => {
      const codePoint = character.codePointAt(0)
      return codePoint !== undefined && (codePoint < 0x20 || codePoint === 0x7f)
    })
  })
}

/** 정규화 상대 경로 및 `.md` 확장자 여부 검증 */
export function isMarkdownPath(path: string): boolean {
  return isCanonicalRelativePath(path) && path.endsWith('.md')
}

/** 경로의 직전 부모 디렉토리 경로 추출 (루트인 경우 빈 문자열 반환) */
export function directParentPath(path: string): string {
  const separator = path.lastIndexOf('/')
  return separator === -1 ? '' : path.slice(0, separator)
}

/** 경로의 마지막 파일명/폴더명 세그먼트 추출 */
export function finalPathSegment(path: string): string {
  const separator = path.lastIndexOf('/')
  return separator === -1 ? path : path.slice(separator + 1)
}

/** URL 인코딩이 적용된 정규화 상대 경로 반환 */
export function encodeCanonicalPath(path: string): string {
  return path.split('/').map(encodeURIComponent).join('/')
}

/** ISO8601 / RFC3339 밀리초 단위 UTC 타임스탬프 규격 검증 (예: 2026-08-04T12:00:00.000Z) */
export function isRfc3339Milliseconds(value: string): boolean {
  if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/.test(value)) return false

  const timestamp = Date.parse(value)
  return !Number.isNaN(timestamp) && new Date(timestamp).toISOString() === value
}

