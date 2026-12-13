import { describe, expect, it } from 'vitest'

import { resolveMarkdownLink } from '../document/document'

describe('resolveMarkdownLink', () => {
  it('opens a relative Markdown link from the current document directory', () => {
    expect(resolveMarkdownLink('notes/a.md', 'b.md')).toBe('notes/b.md')
  })

  it('supports parent-relative links while keeping paths canonical', () => {
    expect(resolveMarkdownLink('notes/guides/a.md', '../b.md')).toBe('notes/b.md')
    expect(resolveMarkdownLink('a.md', '../outside.md')).toBeNull()
  })

  it('rejects malformed escapes and encoded path separators', () => {
    expect(resolveMarkdownLink('notes/a.md', 'bad%.md')).toBeNull()
    expect(resolveMarkdownLink('notes/a.md', 'folder%2Fb.md')).toBeNull()
  })

  it('does not route external, absolute, or non-Markdown links into the workspace', () => {
    expect(resolveMarkdownLink('notes/a.md', 'https://example.com/b.md')).toBeNull()
    expect(resolveMarkdownLink('notes/a.md', '/notes/b.md')).toBeNull()
    expect(resolveMarkdownLink('notes/a.md', 'image.png')).toBeNull()
    expect(resolveMarkdownLink('notes/a.md', 'b.MD')).toBeNull()
  })
})
