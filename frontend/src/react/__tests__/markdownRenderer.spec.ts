import { describe, expect, it } from 'vitest'

import { renderMarkdown } from '@/services/markdownRenderer'

describe('renderMarkdown', () => {
  it('renders Korean links, auto-linked URLs, and safe rel attributes', () => {
    const html = renderMarkdown(
      [
        '# 한글 문서 링크 점검',
        '',
        '[운영 가이드](https://example.com/문서/가이드?tab=보안#개요)',
        '',
        '자동 링크: https://example.com/한글-경로',
      ].join('\n'),
    )

    const container = document.createElement('div')
    container.innerHTML = html

    const anchors = container.querySelectorAll('a')
    expect(anchors).toHaveLength(2)
    expect(anchors[0]?.textContent).toBe('운영 가이드')
    expect(anchors[0]?.getAttribute('href')).toContain('https://example.com/')
    expect(anchors[0]?.getAttribute('rel')).toBe('noopener noreferrer')
    expect(anchors[1]?.getAttribute('href')).toContain('https://example.com/')
    expect(anchors[1]?.getAttribute('rel')).toBe('noopener noreferrer')
  })

  it('strips raw HTML, style tags, inline styles, and unsafe link protocols', () => {
    const html = renderMarkdown(
      [
        '<script>alert("xss")</script>',
        '<style>body { display: none; }</style>',
        '<img src="x" onerror="alert(1)" style="color:red">',
        '[위험 링크](javascript:alert(1))',
        '[데이터 링크](data:text/html,<script>alert(1)</script>)',
        '[안전 링크](https://example.com/safe)',
      ].join('\n\n'),
    )

    const container = document.createElement('div')
    container.innerHTML = html

    expect(container.querySelector('script')).toBeNull()
    expect(container.querySelector('style')).toBeNull()
    expect(container.querySelector('img')).toBeNull()
    expect(container.querySelector('[style]')).toBeNull()
    expect(container.querySelector('a[href^="javascript:"]')).toBeNull()
    expect(container.querySelector('a[href^="data:"]')).toBeNull()
    expect(container.querySelector('a[href="https://example.com/safe"]')?.getAttribute('rel')).toBe(
      'noopener noreferrer',
    )
  })

  it('wraps fenced and indented code blocks with escaped language labels and copy buttons', () => {
    const html = renderMarkdown(
      ['```ts<script>', 'const greeting = "안녕"', '```', '', '    cargo test'].join('\n'),
    )

    const container = document.createElement('div')
    container.innerHTML = html

    const blocks = container.querySelectorAll('.markdown-code-block')
    expect(blocks).toHaveLength(2)
    expect(blocks[0]?.querySelector('.markdown-code-block__language')?.textContent).toBe(
      'ts<script>',
    )
    expect(blocks[1]?.querySelector('.markdown-code-block__language')?.textContent).toBe('code')
    expect(container.querySelectorAll('[data-copy-code]')).toHaveLength(2)
    expect(container.querySelector('script')).toBeNull()
  })
})
