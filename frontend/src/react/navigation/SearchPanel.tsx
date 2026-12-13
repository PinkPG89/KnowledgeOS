import { useRef, type FormEvent, type KeyboardEvent } from 'react'

import type { SearchResult } from '@/models/search'

type LoadStatus = 'idle' | 'loading' | 'loaded' | 'error'

export interface SearchPanelProps {
  query: string
  onQueryChange: (query: string) => void
  submittedQuery: string
  results: SearchResult[]
  status: LoadStatus
  error: string
  focusIndex: number
  onFocusIndexChange: (index: number) => void
  onSearch: (query: string) => void
  onOpen: (path: string) => void
}

export default function SearchPanel({
  query,
  onQueryChange,
  submittedQuery,
  results,
  status,
  error,
  focusIndex,
  onFocusIndexChange,
  onSearch,
  onOpen,
}: SearchPanelProps) {
  const refs = useRef(new Map<number, HTMLButtonElement>())
  const submit = (event: FormEvent) => {
    event.preventDefault()
    onSearch(query.trim())
  }

  return (
    <section
      className="navigation__panel navigation__search"
      aria-labelledby="navigation-search-title"
    >
      <div className="navigation__heading">
        <h2 id="navigation-search-title">문서 검색</h2>
      </div>
      <form className="navigation__search-form" role="search" onSubmit={submit}>
        <label htmlFor="navigation-query">검색어</label>
        <div>
          <input
            id="navigation-query"
            type="search"
            maxLength={512}
            autoComplete="off"
            autoFocus
            placeholder="제목, 태그, 본문 검색"
            value={query}
            onChange={(event) => onQueryChange(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'ArrowDown' && results.length) {
                event.preventDefault()
                refs.current.get(0)?.focus()
              }
            }}
          />
          <button type="submit" disabled={status === 'loading'}>
            검색
          </button>
        </div>
      </form>
      {status === 'idle' ? (
        <div className="navigation__state" role="status">
          <strong>검색어를 입력하세요.</strong>
          <p>Vault의 제목, 태그와 본문을 함께 검색합니다.</p>
        </div>
      ) : status === 'loading' ? (
        <div className="navigation__state" role="status">
          <span className="navigation__spinner" aria-hidden="true" />
          <strong>검색 중입니다.</strong>
        </div>
      ) : status === 'error' ? (
        <div className="navigation__state navigation__state--error" role="alert">
          <strong>검색하지 못했습니다.</strong>
          <p>{error}</p>
          <button type="button" onClick={() => onSearch(submittedQuery)}>
            다시 시도
          </button>
        </div>
      ) : results.length === 0 ? (
        <div className="navigation__state" role="status">
          <strong>검색 결과가 없습니다.</strong>
          <p>“{submittedQuery}”에 해당하는 문서를 찾지 못했습니다.</p>
        </div>
      ) : (
        <ul className="navigation__results" role="listbox" aria-label="검색 결과">
          {results.map((result, index) => (
            <li key={result.path}>
              <button
                ref={(element) => {
                  if (element) refs.current.set(index, element)
                  else refs.current.delete(index)
                }}
                type="button"
                role="option"
                tabIndex={index === 0 ? 0 : -1}
                aria-selected={focusIndex === index}
                onFocus={() => onFocusIndexChange(index)}
                onClick={() => onOpen(result.path)}
                onKeyDown={(event) =>
                  handleSearchKeyDown(event, index, results, refs.current, onOpen)
                }
              >
                <span className="navigation__result-title">{result.title}</span>
                <span className="navigation__result-path">{result.path}</span>
                {result.snippet && (
                  <span className="navigation__result-snippet">{result.snippet}</span>
                )}
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}

function handleSearchKeyDown(
  event: KeyboardEvent<HTMLButtonElement>,
  index: number,
  results: SearchResult[],
  refs: Map<number, HTMLButtonElement>,
  onOpen: (path: string) => void,
) {
  let next: number | null = null
  if (event.key === 'ArrowDown') next = Math.min(index + 1, results.length - 1)
  else if (event.key === 'ArrowUp') next = Math.max(index - 1, 0)
  else if (event.key === 'Home') next = 0
  else if (event.key === 'End') next = results.length - 1
  else if (event.key === 'Enter') {
    event.preventDefault()
    onOpen(results[index]!.path)
    return
  } else return
  event.preventDefault()
  refs.get(next)?.focus()
}
