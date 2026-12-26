/**
 * [Markdown Safe HTML Renderer Service]
 *
 * markdown-it 파서를 활용하여 마크다운 텍스트를 HTML로 렌더링하고,
 * YAML frontmatter·위키링크([[...]])·할 일 체크리스트(- [ ])·형광펜(==...==)·콜아웃([!NOTE])·
 * 코드 블록 키워드 색상 토큰을 변환한 뒤 DOMPurify로 XSS 공격을 안전하게 차단합니다.
 */

import DOMPurify from 'dompurify'
import MarkdownIt from 'markdown-it'

const markdown = new MarkdownIt({
  breaks: true,
  html: false,
  linkify: true,
  typographer: false,
})

const CODE_KEYWORDS = new Set([
  'fn',
  'let',
  'mut',
  'pub',
  'crate',
  'super',
  'self',
  'struct',
  'enum',
  'impl',
  'trait',
  'type',
  'where',
  'use',
  'mod',
  'const',
  'static',
  'async',
  'await',
  'match',
  'if',
  'else',
  'for',
  'in',
  'while',
  'loop',
  'break',
  'continue',
  'return',
  'move',
  'def',
  'class',
  'import',
  'from',
  'elif',
  'try',
  'except',
  'finally',
  'with',
  'yield',
  'lambda',
  'function',
  'var',
  'val',
  'fun',
  'when',
  'export',
  'default',
  'interface',
  'extends',
  'implements',
  'new',
  'typeof',
  'throw',
  'catch',
  'switch',
  'case',
  'echo',
  'local',
  'then',
  'fi',
  'do',
  'done',
])

const SQL_KEYWORDS = new Set([
  'SELECT',
  'FROM',
  'WHERE',
  'JOIN',
  'LEFT',
  'RIGHT',
  'INNER',
  'ON',
  'AS',
  'AND',
  'OR',
  'NOT',
  'IN',
  'IS',
  'NULL',
  'INSERT',
  'INTO',
  'VALUES',
  'UPDATE',
  'SET',
  'DELETE',
  'CREATE',
  'ALTER',
  'DROP',
  'TABLE',
  'INDEX',
  'ORDER',
  'GROUP',
  'BY',
  'LIMIT',
])

const BUILTIN_TYPES = new Set([
  'bool',
  'char',
  'str',
  'u8',
  'u16',
  'u32',
  'u64',
  'usize',
  'i32',
  'i64',
  'isize',
  'f32',
  'f64',
  'string',
  'number',
  'boolean',
  'any',
  'void',
  'never',
  'unknown',
  'int',
  'float',
  'dict',
  'list',
])

const LITERAL_ATOMS = new Set([
  'true',
  'false',
  'True',
  'False',
  'null',
  'None',
  'undefined',
  'NaN',
])

// 외부 링크 보안 처리를 위해 rel="noopener noreferrer" 속성 자동 추가
const defaultLinkOpen =
  markdown.renderer.rules.link_open ??
  ((tokens, index, options, _environment, renderer) => renderer.renderToken(tokens, index, options))

markdown.renderer.rules.link_open = (tokens, index, options, environment, renderer) => {
  const token = tokens[index]
  token?.attrSet('rel', 'noopener noreferrer')
  return defaultLinkOpen(tokens, index, options, environment, renderer)
}

// 코드 블록(fence: ```lang) 렌더링 규칙 확장: 언어 표기·복사 버튼·키워드 색상 토큰 삽입
markdown.renderer.rules.fence = (tokens, index) => {
  const token = tokens[index]
  const language = token?.info.trim().split(/\s+/u)[0] ?? ''
  const renderedCode = renderHighlightedCodeBlock(token?.content ?? '', language)
  return renderCodeBlockContainer(renderedCode, language)
}

// 일반 코드 블록(code_block: 4칸 들여쓰기) 렌더링 규칙 확장
markdown.renderer.rules.code_block = (tokens, index) => {
  const token = tokens[index]
  const renderedCode = renderHighlightedCodeBlock(token?.content ?? '', '')
  return renderCodeBlockContainer(renderedCode, '')
}

/**
 * 마크다운 원문(String)을 XSS로부터 정화(Sanitize)된 안전한 HTML 문자열로 렌더링합니다.
 */
export function renderMarkdown(source: string): string {
  const { frontmatterHtml, body } = extractFrontmatter(source)
  const preprocessed = preprocessExtendedMarkdown(body)
  const rawHtml = frontmatterHtml + enhanceRenderedHtml(markdown.render(preprocessed))
  return DOMPurify.sanitize(rawHtml, {
    ADD_ATTR: [
      'data-attachment-target',
      'data-callout',
      'data-checked',
      'data-copy-code',
      'data-wikilink-raw',
    ],
    FORBID_ATTR: ['style'],
    FORBID_TAGS: ['style'],
    USE_PROFILES: { html: true },
  })
}

function extractFrontmatter(source: string): { frontmatterHtml: string; body: string } {
  const match = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/u.exec(source)
  if (!match) {
    return { frontmatterHtml: '', body: source }
  }
  const yaml = match[1] ?? ''
  if (!yaml.split(/\r?\n/u).some((line) => line.includes(':'))) {
    return { frontmatterHtml: '', body: source }
  }
  const rows = yaml
    .split(/\r?\n/u)
    .map((line) => {
      const colonIdx = line.indexOf(':')
      if (colonIdx > 0 && !line.trimStart().startsWith('-')) {
        const key = markdown.utils.escapeHtml(line.slice(0, colonIdx).trim())
        const val = markdown.utils.escapeHtml(line.slice(colonIdx + 1).trim())
        return `<div class="markdown-frontmatter__row"><span class="tok-type">${key}:</span> <span>${val}</span></div>`
      }
      return `<div class="markdown-frontmatter__row"><span>${markdown.utils.escapeHtml(line)}</span></div>`
    })
    .join('')
  const frontmatterHtml = `<details class="markdown-frontmatter"><summary>문서 속성 (YAML)</summary><div class="markdown-frontmatter__body">${rows}</div></details>\n`
  return { frontmatterHtml, body: source.slice(match[0].length) }
}

/**
 * 코드 펜스 내부를 건드리지 않고 Obsidian 위키링크([[노트|별칭]])를 안전한 상대 Markdown 링크로 변환합니다.
 */
function preprocessExtendedMarkdown(body: string): string {
  const lines = body.split('\n')
  let fence: { ch: string; len: number } | null = null
  const out: string[] = []

  for (const line of lines) {
    const clean = line.replace(/\r$/u, '')
    const openMatch = /^ {0,3}(`{3,}|~{3,})([^`]*)$/u.exec(clean)
    if (!fence && openMatch && openMatch[1]) {
      fence = { ch: openMatch[1][0] ?? '`', len: openMatch[1].length }
      out.push(line)
      continue
    }
    if (fence) {
      const closeRe = new RegExp(`^ {0,3}${fence.ch}{${fence.len},}\\s*$`, 'u')
      if (closeRe.test(clean)) {
        fence = null
      }
      out.push(line)
      continue
    }

    out.push(transformInlineOutsideCode(line))
  }
  return out.join('\n')
}

function transformInlineOutsideCode(line: string): string {
  // Split around inline backtick code spans so backtick contents stay untouched.
  const parts = line.split(/(`+[^`]*`+)/gu)
  return parts
    .map((part) => {
      if (part.startsWith('`') && part.endsWith('`') && part.length >= 2) {
        return part
      }
      return part.replace(/(!?)\[\[([^\]]+)\]\]/gu, (_full, bang: string, inner: string) => {
        const [rawDest = '', rawAlias] = inner.split('|', 2)
        const dest = rawDest.trim()
        const label = (rawAlias ?? rawDest).trim()
        if (!dest) return _full
        if (bang === '!') {
          return `[첨부: ${label}](#attachment:${encodeURIComponent(dest)})`
        }
        const [notePart = '', anchorPart] = dest.split('#', 2)
        if (!notePart) {
          return `[#${anchorPart ?? label}](#${encodeURIComponent(anchorPart ?? '')})`
        }
        const withExt = /\.[a-z0-9]+$/iu.test(notePart) ? notePart : `${notePart}.md`
        const rel = withExt
          .split('/')
          .map((seg) => encodeURIComponent(seg))
          .join('/')
        const suffix = anchorPart ? `#${encodeURIComponent(anchorPart)}` : ''
        return `[${label}](./${rel}${suffix})`
      })
    })
    .join('')
}

function enhanceRenderedHtml(html: string): string {
  let next = html

  // 1. Obsidian Callout blockquotes: <blockquote>\n<p>[!NOTE] Title...
  next = next.replace(
    /<blockquote>\s*<p>\[!([A-Za-z0-9_-]+)\][+-]?[ \t]*([^\n<]*)(?:<br\s*\/?>|\n)?([\s\S]*?)<\/blockquote>/gu,
    (_m, rawKind: string, rawTitle: string, rest: string) => {
      const kind = rawKind.toLowerCase()
      const badge = calloutLabel(kind)
      const title = rawTitle.trim() ? `${badge} · ${rawTitle.trim()}` : badge
      const bodyPart = rest.trim() ? `<p>${rest}` : '</p>'
      const normalizedBody = bodyPart.endsWith('</p>') ? bodyPart : `${bodyPart}`
      return `<blockquote class="markdown-callout" data-callout="${markdown.utils.escapeHtml(kind)}"><div class="markdown-callout__title">${title}</div>${rest.trim() === '</p>' ? '' : normalizedBody}</blockquote>`
    },
  )

  // 2. Task list items: <li>[ ] text or <li>[x] text
  next = next.replace(/<li>\s*\[([ xX])\]\s+/gu, (_m, mark: string) => {
    const done = mark.toLowerCase() === 'x'
    return `<li class="markdown-task-item" data-checked="${done}"><span class="markdown-task-box" data-checked="${done}" aria-hidden="true">${done ? '☑' : '☐'}</span> `
  })

  // 3. Highlight ==text== and inline #tags outside <pre>/<code> tags
  const tokens = next.split(/(<pre[\s\S]*?<\/pre>|<code[\s\S]*?<\/code>|<[^>]+>)/gu)
  next = tokens
    .map((chunk) => {
      if (chunk.startsWith('<')) return chunk
      return chunk
        .replace(/==(\S(?:.*?[^\s=])?)==/gu, '<mark class="markdown-highlight">$1</mark>')
        .replace(
          /(^|\s)(#[\p{L}\p{N}_/-]*[\p{L}][\p{L}\p{N}_/-]*)/gu,
          '$1<span class="markdown-tag">$2</span>',
        )
    })
    .join('')

  return next
}

function calloutLabel(kind: string): string {
  switch (kind) {
    case 'tip':
    case 'hint':
      return '팁'
    case 'important':
      return '중요'
    case 'warning':
    case 'attention':
      return '주의'
    case 'caution':
    case 'danger':
    case 'error':
      return '경고'
    default:
      return '참고'
  }
}

/** 코드 블록의 각 토큰을 이스케이프한 뒤 키워드·타입·문자열·숫자·주석 클래스로 감싸 반환 */
function renderHighlightedCodeBlock(content: string, language: string): string {
  const lang = language.trim().toLowerCase()
  const highlighted = content
    .split('\n')
    .map((line) => highlightCodeLine(line, lang))
    .join('\n')
  return `<pre><code>${highlighted}</code></pre>\n`
}

function highlightCodeLine(line: string, lang: string): string {
  if (!line) return ''
  const hashComments = new Set([
    'py',
    'python',
    'sh',
    'bash',
    'zsh',
    'shell',
    'yaml',
    'yml',
    'toml',
    'rb',
    'ruby',
  ]).has(lang)
  const sqlMode = new Set(['sql', 'sqlite', 'postgres', 'postgresql']).has(lang)

  let out = ''
  let i = 0
  while (i < line.length) {
    const rest = line.slice(i)
    if (
      rest.startsWith('//') ||
      (hashComments && rest.startsWith('#')) ||
      (sqlMode && rest.startsWith('--'))
    ) {
      out += `<span class="tok-comment">${markdown.utils.escapeHtml(rest)}</span>`
      break
    }
    if (rest.startsWith('/*')) {
      const end = rest.indexOf('*/')
      const seg = end >= 0 ? rest.slice(0, end + 2) : rest
      out += `<span class="tok-comment">${markdown.utils.escapeHtml(seg)}</span>`
      i += seg.length
      continue
    }

    const ch = line[i]!
    if (ch === '"' || ch === "'" || ch === '`') {
      let j = i + 1
      let escaped = false
      while (j < line.length) {
        const c = line[j]!
        if (escaped) {
          escaped = false
        } else if (c === '\\') {
          escaped = true
        } else if (c === ch) {
          j += 1
          break
        }
        j += 1
      }
      const lit = line.slice(i, j)
      const isKey = ch === '"' && line.slice(j).trimStart().startsWith(':')
      const cls = isKey ? 'tok-type' : 'tok-string'
      out += `<span class="${cls}">${markdown.utils.escapeHtml(lit)}</span>`
      i = j
      continue
    }

    if (/[0-9]/u.test(ch)) {
      const numMatch = /^[0-9A-Za-z._]+/u.exec(rest)
      const seg = numMatch?.[0] ?? ch
      out += `<span class="tok-number">${markdown.utils.escapeHtml(seg)}</span>`
      i += seg.length
      continue
    }

    if (/[\p{L}_]/u.test(ch)) {
      const idMatch = /^[\p{L}\p{N}_-]+/u.exec(rest)
      const ident = idMatch?.[0] ?? ch
      const after = rest.slice(ident.length)
      if (after.startsWith('!') && !after.startsWith('!=')) {
        out += `<span class="tok-number">${markdown.utils.escapeHtml(`${ident}!`)}</span>`
        i += ident.length + 1
        continue
      }
      const cls = classifyToken(ident, sqlMode)
      if (cls) {
        out += `<span class="${cls}">${markdown.utils.escapeHtml(ident)}</span>`
      } else {
        out += markdown.utils.escapeHtml(ident)
      }
      i += ident.length
      continue
    }

    out += markdown.utils.escapeHtml(ch)
    i += 1
  }
  return out
}

function classifyToken(ident: string, sqlMode: boolean): string | null {
  if (LITERAL_ATOMS.has(ident)) return 'tok-number'
  if (sqlMode && SQL_KEYWORDS.has(ident.toUpperCase())) return 'tok-keyword'
  if (CODE_KEYWORDS.has(ident)) return 'tok-keyword'
  if (BUILTIN_TYPES.has(ident) || /^[A-Z][A-Za-z0-9_]*$/u.test(ident)) return 'tok-type'
  return null
}

/** 코드 블록을 감싸는 툴바(언어 이름 + 복사 버튼) 래퍼 HTML 생성 */
function renderCodeBlockContainer(renderedCode: string, language: string): string {
  const escapedLanguage = markdown.utils.escapeHtml(language)
  const languageLabel = escapedLanguage || 'code'
  return [
    '<div class="markdown-code-block">',
    '<div class="markdown-code-block__toolbar">',
    `<span class="markdown-code-block__language">${languageLabel}</span>`,
    '<button type="button" class="markdown-code-block__copy" data-copy-code',
    ' aria-label="코드 블록 복사" aria-live="polite">복사</button>',
    '</div>',
    renderedCode,
    '</div>\n',
  ].join('')
}
