# Architecture

- 상태: Accepted
- 최종 갱신: 2026-12-11

## 결론

KnowledgeOS의 핵심 아키텍처는 원본 보존과 governed retrieval을 분리하는 파일·객체 중심
구조입니다. DB를 원본으로 두지 않으며, AI는 권한에 따라 direct filesystem 또는
retrieval broker를 사용합니다.

```text
Human
  ↓
Mobile PWA / Web UI
  ↓
Backend + Governed Retrieval Broker
  ↓
Portable/Secure Knowledge Store
  ↑                         ↑
Local trusted Agent     Remote AI / MCP
```

## 선택 이유

AI Agent 관점에서 가장 저렴하고 안정적인 인터페이스는 파일 직접 접근입니다.

```text
read file
write file
rename file
delete file
search text
git diff
```

MCP, REST API, DB model을 항상 통과시키면 메타데이터와 JSON wrapper 때문에 토큰 사용량이 증가합니다. 따라서 AI의 기본 경로는 filesystem이어야 합니다.

## 핵심 원칙

### 1. 원본은 mode에 따라 보호하며 표현과 분리

Legacy Markdown은 계속 원본으로 지원합니다. Knowledge Object에서는 original media,
manifest, 사용자 artifact가 영속 원본이고 Markdown은 선택적 human-readable projection입니다.

```text
knowledge/
├── ai/
├── projects/
├── linux/
└── daily/
```

파일명, 경로, 본문, frontmatter가 실제 상태입니다.

### 2. 검색 인덱스와 영속 상태

Markdown FTS5 인덱스는 원본에서 다시 만들 수 있습니다. Vault 식별자, 키 수명주기와 작업 이력은 별도의 영속 상태로 관리합니다. 호스팅 설계에서 PostgreSQL은 Knowledge Object의 revision, 권한, 기기 동기화 상태를 맡습니다. [디렉터리와 상태 파일](directory-structure.md#서버-상태와-설정) · [호스팅 설계](hosting-redesign.md#서버와-저장소-경계)

### 3. 인덱스는 재생성 가능

Typesense, SQLite FTS, Tantivy, Meilisearch 같은 검색 엔진을 붙일 수 있지만, 모두 재생성 가능한 파생 데이터여야 합니다.

### 4. AI 접근은 권한 경계를 따른다

Portable Vault의 local trusted Agent는 KnowledgeOS 내부 API 없이 filesystem을 사용할 수
있습니다. Secure Vault와 remote AI는 broker/API를 통해 필요한 evidence만 읽고 쓰며,
원본 전체 공유를 기본값으로 사용하지 않습니다.

```text
AI Agent
  ↓
/data/.../KnowledgeOS/knowledge
  ↓
Markdown files
```

MCP는 고급 검색, 요약, 링크 추천, batch operation이 필요할 때만 선택적으로 사용합니다.

## 컴포넌트

```text
Frontend PWA
  ↓ REST
Backend API
  ↓ validated filesystem operations
knowledge/
  ↑ direct file access
AI Agent

Backend API
  ↓ rebuildable projections
.knowledgeos/index.sqlite
```

Application state 위치는 `KNOWLEDGEOS_STATE_ROOT`로 Vault와 별도 지정합니다. Docker에서는 `/data/knowledge`와 `/data/state`를 서로 다른 bind mount로 사용해 index 장애나 삭제가 Markdown 원본에 영향을 주지 않도록 합니다.

### Frontend

- 모바일 우선 PWA
- 파일 트리
- Markdown editor
- 검색
- 파일 작업
- 태그/백링크 보기

Frontend 결정 상태:

- 제품 PWA는 React와 TypeScript를 사용합니다. Vue와 Pinia는 전환 비교 테스트에 사용합니다.
- PWA: Accepted
- CodeMirror 6: Provisional, B06 구현 완료 및 iPhone/Android 실기기 검증 대기
- CSS custom properties와 component-scoped CSS: Accepted for B01–B02
- styling framework: Deferred

### Backend

- 파일 시스템 API
- path traversal 방어
- Markdown 읽기/쓰기
- 파일 잠금 또는 optimistic concurrency
- 검색 인덱스 재생성
- Git 자동 백업
- 인증

선택 기술:

- Rust 2024 edition
- Axum과 Tokio
- Serde와 tracing
- SQLite FTS 또는 ripgrep
- notify crate
- Git CLI

### External AI Access and RAG

외부 AI는 `knowledge/` filesystem을 직접 공유하지 않습니다. `Governed Retrieval Broker`가
인증, object scope, 민감도 정책과 audit를 적용한 뒤 최소 context만 전달합니다.

- Portable Vault의 Codex, Claude Code, local agent는 compatibility 목적의 direct filesystem
  client로 유지합니다.
- backend 내부에 LLM provider나 AI framework를 포함하지 않습니다.
- remote ChatGPT/MCP는 별도 governed adapter로 분리하고 local protected retrieval을
  우선합니다.
- ciphertext 자체를 embedding하지 않으며, Secure Vault의 index도 보호된 local state로
  취급합니다.

선택 adapter는 원본이 아니며 삭제해도 Markdown workspace가 완전해야 합니다.

### Storage Layer

- `knowledge/`: legacy Markdown와 Portable Knowledge Object의 원본입니다. Secure Vault의
  보호된 원본은 broker가 관리하는 별도 storage boundary를 사용합니다.
- `.knowledgeos/`: Markdown 인덱스, 활성 Vault 식별자, 키 메타데이터와 관련 lock을 둡니다.
- Vault Git repository: version history와 감사 로그입니다.
- 별도 bare repository 또는 offsite storage: 장치 장애 복구용 복제본입니다.
- Browser IndexedDB: 저장 전 editor draft를 복구하기 위한 임시 projection입니다.

Portable Markdown 파일은 인덱스 없이 열 수 있습니다. 키 수명주기와 작업 이력을 복구하려면 Vault 식별자와 키 메타데이터도 보존해야 합니다. [서버 상태와 설정](directory-structure.md#서버-상태와-설정)

Browser IndexedDB draft도 source of truth가 아니며 browser profile이나 origin이 바뀌면 사라질 수 있습니다. Draft는 path와 server base hash를 함께 저장하고 hash 불일치 시 자동 적용하지 않습니다.

MVP는 process 하나당 하나의 활성 Vault를 사용합니다. `KNOWLEDGEOS_KNOWLEDGE_ROOT` 변경 후 재시작해 다른 Vault를 선택합니다. 상세 경계는 [Vault Policy](vault-policy.md)를 따릅니다.

## 데이터 흐름

### 사람이 수정

```text
PWA editor
  ↓ PUT /api/files/{path}
Backend checks session, path scope and base hash
  ↓
Write markdown file
  ↓
Update the Markdown search projection
  ↓
Optional Git version snapshot
```

파일 읽기와 같은 blocking filesystem operation은 Tokio blocking pool에서 실행해 async HTTP worker를 점유하지 않습니다.

### AI가 수정

```text
AI writes knowledge/*.md
  ↓
Reconcile on backend startup
  ↓
UI reflects updated file
  ↓
Optional Git version snapshot
```

## 운영 고려사항

- AI 대량 수정 전에는 `git diff`와 snapshot을 남겨야 합니다.
- local Git commit과 장치 장애 backup을 혼동하지 않으며, Vault를 물리적으로 분리된 repository 또는 offsite storage로 복제합니다.
- 삭제는 즉시 삭제보다 `_trash/` 이동이 안전합니다.
- 모바일 네트워크 끊김을 고려해 저장 실패 UI가 필요합니다.
- 동시 수정은 초기에는 last-write 방지용 `etag` 또는 file hash로 처리합니다.
- 나중에 CRDT/실시간 협업을 붙일 수 있지만 MVP 범위에서는 제외합니다.

## 아키텍처 대안

### Many Notes fork

장점은 모바일 UX를 빠르게 확보할 수 있다는 점입니다. 단점은 DB 중심 상태 모델을 filesystem-first로 바꾸는 비용이 큽니다.

### Flatnotes fork

장점은 파일 기반 철학이 이미 맞다는 점입니다. 단점은 flat folder 중심 UX라서 KnowledgeOS의 tree, attachment, AI workflow 요구와 차이가 있습니다.

### 신규 구현

장점은 `knowledge/`를 원본으로 하는 아키텍처를 처음부터 강제할 수 있다는 점입니다. 단점은 초기 구현량이 늘어납니다.

현재 결정은 신규 구현입니다. 두 프로젝트는 코드 병합 대상이 아니라 UX와 저장 철학의 참고 구현으로 사용합니다.
