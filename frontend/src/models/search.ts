/**
 * [Search API Models]
 * 
 * FTS5 검색 결과 및 API 응답 인터페이스 모델 정의입니다.
 */

/** 단일 검색 결과 항목 */
export interface SearchResult {
  path: string
  title: string
  snippet: string
  score: number
}

/** 검색 API 응답 객체 */
export interface SearchResponse {
  query: string
  pathPrefix?: string
  limit: number
  results: SearchResult[]
}

