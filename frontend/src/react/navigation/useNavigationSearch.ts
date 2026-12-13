import { useCallback, useEffect, useRef, useState } from 'react'

import type { SearchResult } from '@/models/search'
import { SearchClientError, type SearchClient } from '@/services/searchClient'

import type { SearchPanelProps } from './SearchPanel'

type LoadStatus = SearchPanelProps['status']

export function useNavigationSearch(
  searchClient: SearchClient,
  onOpen: SearchPanelProps['onOpen'],
): SearchPanelProps {
  const [query, setQuery] = useState('')
  const [submittedQuery, setSubmittedQuery] = useState('')
  const [results, setResults] = useState<SearchResult[]>([])
  const [status, setStatus] = useState<LoadStatus>('idle')
  const [error, setError] = useState('')
  const [focusIndex, setFocusIndex] = useState(-1)
  const controller = useRef<AbortController | null>(null)
  const generation = useRef(0)

  useEffect(() => () => controller.current?.abort(), [])

  const runSearch = useCallback(
    async (value: string) => {
      controller.current?.abort()
      const requestGeneration = ++generation.current
      if (!value) {
        setSubmittedQuery('')
        setResults([])
        setError('')
        setStatus('idle')
        return
      }
      const requestController = new AbortController()
      controller.current = requestController
      setSubmittedQuery(value)
      setResults([])
      setError('')
      setStatus('loading')
      setFocusIndex(-1)
      try {
        const response = await searchClient.search(value, requestController.signal)
        if (requestGeneration !== generation.current) return
        setResults(response.results)
        setStatus('loaded')
      } catch (caught: unknown) {
        if (requestGeneration !== generation.current) return
        if (caught instanceof SearchClientError && caught.code === 'request_aborted') return
        setError(
          caught instanceof SearchClientError ? caught.message : '검색 요청을 처리하지 못했습니다.',
        )
        setStatus('error')
      } finally {
        if (requestGeneration === generation.current) controller.current = null
      }
    },
    [searchClient],
  )

  return {
    query,
    onQueryChange: setQuery,
    submittedQuery,
    results,
    status,
    error,
    focusIndex,
    onFocusIndexChange: setFocusIndex,
    onSearch: (value) => void runSearch(value),
    onOpen,
  }
}
