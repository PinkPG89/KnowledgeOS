/**
 * [Markdown Safe HTML Renderer Service]
 * 
 * markdown-it 파서를 활용하여 마크다운 텍스트를 HTML로 렌더링하고,
 * DOMPurify를 사용해 XSS 공격을 안전하게 차단(Sanitize)하며,
 * 코드 블록 툴바(복사 버튼, 언어 라벨) 및 링크 속성(rel="noopener noreferrer")을 자동 주입합니다.
 */

import DOMPurify from 'dompurify'
import MarkdownIt from 'markdown-it'

const markdown = new MarkdownIt({
  breaks: true,
  html: false,
  linkify: true,
  typographer: false,
})

// 외부 링크 보안 처리를 위해 rel="noopener noreferrer" 속성 자동 추가
const defaultLinkOpen =
  markdown.renderer.rules.link_open ??
  ((tokens, index, options, _environment, renderer) => renderer.renderToken(tokens, index, options))

markdown.renderer.rules.link_open = (tokens, index, options, environment, renderer) => {
  const token = tokens[index]
  token?.attrSet('rel', 'noopener noreferrer')
  return defaultLinkOpen(tokens, index, options, environment, renderer)
}

const defaultFence = markdown.renderer.rules.fence
const defaultCodeBlock = markdown.renderer.rules.code_block

// 코드 블록(fence: ```lang) 렌더링 규칙 확장: 언어 표기 및 복사 버튼 툴바 래퍼 삽입
markdown.renderer.rules.fence = (tokens, index, options, environment, renderer) => {
  const token = tokens[index]
  const renderedCode = defaultFence
    ? defaultFence(tokens, index, options, environment, renderer)
    : renderPlainCodeBlock(token?.content ?? '')
  const language = token?.info.trim().split(/\s+/u)[0] ?? ''
  return renderCodeBlockContainer(renderedCode, language)
}

// 일반 코드 블록(code_block: 4칸 들여쓰기) 렌더링 규칙 확장
markdown.renderer.rules.code_block = (tokens, index, options, environment, renderer) => {
  const token = tokens[index]
  const renderedCode = defaultCodeBlock
    ? defaultCodeBlock(tokens, index, options, environment, renderer)
    : renderPlainCodeBlock(token?.content ?? '')
  return renderCodeBlockContainer(renderedCode, '')
}

/**
 * 마크다운 원문(String)을 XSS로부터 정화(Sanitize)된 안전한 HTML 문자열로 렌더링합니다.
 */
export function renderMarkdown(source: string): string {
  return DOMPurify.sanitize(markdown.render(source), {
    FORBID_ATTR: ['style'],
    FORBID_TAGS: ['style'],
    USE_PROFILES: { html: true },
  })
}

/** 이스케이프 처리된 기본 <pre><code> 코드 블록 HTML 생성 */
function renderPlainCodeBlock(content: string): string {
  return `<pre><code>${markdown.utils.escapeHtml(content)}</code></pre>\n`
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

