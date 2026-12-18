# API Draft

- 상태: Draft
- 구현 상태: Health, 웹 세션, Markdown 파일 읽기·생성·수정·휴지통 이동/복원, 폴더 생성·이동(링크 갱신), Tree, Search, Metadata(링크·백링크), Attachments(이미지·PDF 읽기), PostgreSQL Object API(Ink 게시·조회·reconcile), AI 근거 초안·채택

## 원칙

API는 원본 파일과 Object 저장소에 인증·권한 및 도메인 조건을 적용한다. 로컬 및 중앙 실행의 Local-first 목표는 [아키텍처](architecture.md)를 따른다. 아래 endpoint는 구현된 계약과 기존 계획을 기록한다.

모든 path는 `knowledge/` 내부 상대 경로만 허용합니다.

상세 validation 규칙은 [Path Policy](path-policy.md)를 따릅니다.

```text
허용: projects/agent/README.md
금지: ../../etc/passwd
금지: /absolute/path/file.md
```

## 웹 세션과 Markdown 권한

- `POST /api/web/session`은 JSON `{"id":"editor","token":"<로그인 키>"}`를 받는다. 성공 시 계정 `id`, `role`, `root`와 HttpOnly, SameSite=Strict 쿠키를 반환한다. HTTPS에서는 Secure와 `__Host-` 접두사를 적용한다. 세션은 발급 후 8시간 유효하다.
- `GET /api/web/session`은 현재 계정 정보를 반환한다. `DELETE /api/web/session`은 세션을 폐기하고 쿠키를 만료시킨다.
- `/api/files`, `/api/files/{*path}`, `/api/attachments/{*path}`, `/api/metadata/{*path}`, `/api/tree`, `/api/search`는 웹 세션이 필요하다. `reader`는 계정의 `root` 아래를 조회·검색·링크 해석·첨부 열람할 수 있고 `editor`는 같은 범위에서 생성·수정할 수 있다. Tree는 루트에서 허용 폴더에 이르는 경로를 표시한다. 범위 제한 계정의 검색·메타데이터·첨부 조회는 허용 경로 안에서만 동작한다.
- 로그인·로그아웃·파일 생성·수정 요청은 설정한 브라우저 origin과 정확히 일치하는 `Origin`을 요구한다. React가 보내는 `X-KnowledgeOS-Account`는 현재 세션과 일치해야 한다.
- 인증이 없거나 만료되면 `401 web_login_required`, 권한 또는 origin 검증이 실패하면 `403 web_access_denied`를 반환한다. 웹 세션과 보호된 Markdown 응답은 `Cache-Control: no-store`를 사용한다.

[로컬 계정 구성 및 재현](development.md#로컬-실행)

## Endpoints

공통 오류 형식:

```json
{
  "error": {
    "code": "conflict",
    "message": "File changed on disk",
    "details": {
      "path": "projects/agent.md"
    }
  }
}
```

파일 읽기 오류 code:

- `invalid_path`: 400
- `path_not_allowed`: 403
- `file_not_found`: 404
- `read_conflict`: 409
- `file_too_large`: 413
- `not_a_markdown_file`, `not_a_regular_file`, `invalid_utf8`: 422
- `internal_error`: 500

파일 생성 오류 code:

- `invalid_request`, `invalid_path`: 400
- `path_not_allowed`: 403
- `parent_not_found`: 404
- `file_already_exists`: 409
- `file_too_large`: 413
- `not_a_markdown_file`, `parent_not_directory`: 422
- `internal_error`: 500

파일 수정 오류 code:

- `invalid_request`, `invalid_path`, `invalid_base_hash`: 400
- `path_not_allowed`: 403
- `file_not_found`: 404
- `write_conflict`: 409
- `file_too_large`: 413
- `not_a_markdown_file`, `not_a_regular_file`, `invalid_utf8`: 422
- `internal_error`: 500

### Health

상태: Implemented

backend는 이 endpoint를 제공하기 전에 설정된 단일 활성 Vault의 존재, directory 여부, 접근 가능성을 검증합니다.

```http
GET /api/health
```

응답:

```json
{
  "status": "ok",
  "version": "0.1.0",
  "knowledge_root": "knowledge"
}
```

### Tree

상태: Implemented

```http
GET /api/tree
```

쿼리:

- `path`: 생략하거나 빈 값이면 Vault root, 값이 있으면 해당 directory의 직계 children을 조회합니다.
- 응답 깊이는 항상 1이며 recursive `depth` parameter를 제공하지 않습니다.

응답 예시:

```json
{
  "path": "projects",
  "entries": [
    {
      "type": "directory",
      "path": "projects/agent",
      "name": "agent",
      "modified_at": "2026-07-19T12:00:00.000Z"
    },
    {
      "type": "file",
      "path": "projects/README.md",
      "name": "README.md",
      "size": 1200,
      "modified_at": "2026-07-19T12:00:00.000Z"
    }
  ]
}
```

상세 구현 계약은 [A10 Lazy Tree API Plan](a10-lazy-tree-plan.md)을 따릅니다.

- directory와 lowercase `.md` file만 반환합니다.
- hidden entry, descendant symlink, special file, non-Markdown file은 제외합니다.
- directory-first, 각 group 안에서 Rust 문자열 오름차순으로 정렬합니다.
- blocking filesystem scan은 Tokio blocking pool에서 실행합니다.

### Read File

상태: Implemented

```http
GET /api/files/{*path}
```

응답:

```json
{
  "path": "projects/agent.md",
  "content": "# Agent\n",
  "hash": "sha256:...",
  "size": 8,
  "modified_at": "2026-07-11T12:00:00.000Z"
}
```

- `content`는 parsing하지 않은 UTF-8 Markdown 원문입니다.
- `hash`는 원문 byte의 lowercase SHA-256입니다.
- `size`는 UTF-8 byte 수입니다.
- `modified_at`은 UTC RFC3339 millisecond 형식입니다.
- 기본 최대 크기는 5 MiB이며 `KNOWLEDGEOS_MAX_MARKDOWN_BYTES`로 변경할 수 있습니다.
- 읽기 전후 metadata가 다르면 한 번 재시도하고 반복 변경 시 `409 read_conflict`를 반환합니다.

### Write File

상태: Implemented

```http
PUT /api/files/{*path}
```

요청:

```json
{
  "content": "# Agent\nUpdated content\n",
  "base_hash": "sha256:..."
}
```

`base_hash`가 현재 파일 hash와 다르면 `409 Conflict`를 반환합니다.

성공 시 `200 OK`:

```json
{
  "path": "projects/agent.md",
  "content": "# Agent\nUpdated content\n",
  "hash": "sha256:new...",
  "size": 24,
  "modified_at": "2026-07-19T12:05:00.000Z"
}
```

- `base_hash`는 `sha256:`와 64자리 lowercase hexadecimal 형식이어야 합니다.
- 현재 hash가 다르면 원본을 유지하고 `409 write_conflict`와 `current_hash`를 반환합니다.
- 같은 directory의 temp 파일에 write·flush·file `fsync`한 뒤 atomic rename합니다.
- backend 내부 동시 write는 직렬화하며 같은 base hash를 사용한 요청 중 하나만 성공합니다.
- 외부 local process가 최종 hash 확인과 rename 사이에 파일을 바꾸는 좁은 TOCTOU race는 별도 보안 강화 단계에서 다룹니다.
- parent directory `fsync`는 수행하지 않으므로 전원 장애까지 포함한 rename 영속성 강화는 후속 운영 단계입니다.

### Create File

상태: Implemented

```http
POST /api/files
```

요청:

```json
{
  "path": "projects/new-note.md",
  "content": "# New Note\n"
}
```

성공 시 `201 Created`:

```json
{
  "path": "projects/new-note.md",
  "content": "# New Note\n",
  "hash": "sha256:...",
  "size": 11,
  "modified_at": "2026-07-18T12:00:00.000Z"
}
```

- 부모 directory는 미리 존재해야 하며 자동 생성하지 않습니다.
- 기존 file 또는 directory를 덮어쓰지 않고 `409 file_already_exists`를 반환합니다.
- 생성 content는 읽기 API와 동일한 UTF-8 byte 제한을 적용합니다.
- write, flush, file `fsync`가 완료된 뒤 성공을 반환합니다.

### Create Directory

상태: Implemented

```http
POST /api/directories
```

```json
{
  "path": "projects/new-project"
}
```

### Rename

상태: Implemented

```http
POST /api/move
```

```json
{
  "from": "projects/old.md",
  "to": "projects/new.md"
}
```

Markdown 파일 또는 폴더를 이동·이름 변경하고 계정 권한 범위 내 다른 문서의 상대 Markdown 링크와 `[[wikilink]]`를 자동 갱신합니다(`updated_links`에 갱신 파일과 건수 반환).

### Delete

상태: Implemented

```http
DELETE /api/files/{*path}
```

실제 삭제 대신 `_trash/<YYYY-MM-DD>/<original_path>`로 이동하고 검색 인덱스에서 제거합니다.

응답:

```json
{
  "path": "projects/old.md",
  "trashed_path": "_trash/2026-12-18/projects/old.md"
}
```

### Trash List & Restore

상태: Implemented

```http
GET /api/trash
POST /api/trash/restore
```

`POST /api/trash/restore` 요청은 `{"trashed_path":"_trash/...","target_path":null}`을 받아 계정 권한 범위 안의 원래 경로(또는 지정 경로)로 복원하고 검색 인덱스에 즉시 재반영합니다.

### Search

상태: Implemented

```http
GET /api/search?q=architecture
```

쿼리:

- `q`: 검색어입니다.
- `path_prefix`: 특정 디렉터리로 제한합니다.
- `limit`: 결과 수를 제한합니다.

응답:

```json
{
  "query": "architecture",
  "limit": 20,
  "results": [
    {
      "path": "projects/knowledgeos/architecture.md",
      "title": "KnowledgeOS Architecture",
      "snippet": "Filesystem-first architecture...",
      "score": 0.92
    }
  ]
}
```

`path_prefix`가 지정되면 응답에도 canonical prefix를 포함합니다. `limit` 기본값은 20이고
1–100을 허용합니다. `score`는 값이 클수록 관련성이 높은 relative BM25 값이며 절대 범위는
보장하지 않습니다. 검색어는 FTS operator가 아닌 literal token의 `AND` 조건으로 처리합니다.

### Reindex

상태: Planned

```http
POST /api/index/rebuild
```

DB/index가 깨져도 이 endpoint로 복구 가능해야 합니다.

### Metadata

상태: Implemented

```http
GET /api/metadata/{*path}
```

권한이 허용된 계정 범위(`root`) 안에서 문서의 제목, 태그, 헤딩 앵커, 상대 Markdown 링크·`[[wikilink]]`·`![[첨부]]` 해석 결과와 백링크를 반환합니다. 동명 노트나 첨부가 여러 개 있으면 `status: "ambiguous"`와 후보 경로 목록을 반환하며, 권한 범위 밖의 문서·첨부·백링크는 노출하지 않습니다.

응답:

```json
{
  "path": "team/notes/회의 메모.md",
  "title": "회의 메모",
  "tags": ["mac", "links"],
  "headings": [
    { "level": 1, "text": "회의 메모", "anchor": "회의 메모", "line": 6 },
    { "level": 2, "text": "핵심 안건", "anchor": "핵심 안건", "line": 8 }
  ],
  "links": [
    {
      "kind": "wiki",
      "raw": "[[공통 노트#상세|공통 보기]]",
      "target": "공통 노트",
      "anchor": "상세",
      "label": "공통 보기",
      "target_kind": "note",
      "status": "ambiguous",
      "candidates": ["team/notes/a/공통 노트.md", "team/notes/b/공통 노트.md"]
    },
    {
      "kind": "wiki_embed",
      "raw": "![[설계 도표.png]]",
      "target": "설계 도표.png",
      "label": "설계 도표.png",
      "target_kind": "attachment",
      "status": "resolved",
      "candidates": ["team/notes/_attachments/설계 도표.png"]
    }
  ],
  "backlinks": [
    {
      "path": "team/notes/a/공통 노트.md",
      "title": "공통 노트 A",
      "raw": "[[회의 메모#핵심 안건]]",
      "anchor": "핵심 안건",
      "ambiguous": false
    }
  ]
}
```

### Read Attachment

상태: Implemented

```http
GET /api/attachments/{*path}
```

- 허용된 이미지(`.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`)와 `.pdf` 파일의 원본 바이트를 변형 없이 반환합니다.
- `Content-Type`, `X-Content-Type-Options: nosniff`, `Content-Disposition: inline`, `ETag`, `X-Content-Sha256`, `Cache-Control: no-store` 헤더를 포함합니다.
- 기본 최대 크기는 25 MiB이며 `KNOWLEDGEOS_MAX_ATTACHMENT_BYTES`로 변경할 수 있습니다.
- 허용되지 않은 확장자는 `422 unsupported_attachment_type`, 계정 `root` 밖 경로는 `403 web_access_denied`, 심볼릭링크나 Vault 밖 경로는 `403 path_not_allowed`를 반환합니다.

### PostgreSQL Knowledge Object API

상태: Implemented (`KNOWLEDGEOS_POSTGRES_URL` 설정 시 활성화)

- `POST /api/objects/ink`: `editor` 권한 + `Idempotency-Key` 헤더(또는 body 필드) + strict `InkDocument` JSON으로 Ink Object를 게시합니다. 동일 키·동일 payload 재전송 시 `200 OK`와 `replayed: true`를 반환하고 중복 revision을 만들지 않습니다. 다른 payload면 `409 idempotency_conflict`입니다.
- `GET /api/objects`: 계정 권한 범위 안의 Object 목록을 반환합니다.
- `GET /api/objects/{object_id}`: DB 메타데이터와 `ObjectStore` manifest, 원본 `InkDocument`를 무결성 검증 후 반환합니다.
- `GET /api/objects/{object_id}/blobs/{blob_id}`: 해당 Object가 참조하는 원본 blob 바이트를 SHA-256 검증 후 반환합니다.
- `POST /api/objects/reconcile`: PostgreSQL 레코드와 `ObjectStore`/`BlobStore` 파일 원본 간 정합성을 전수 검증합니다. 상세 계약은 [PostgreSQL · Object 저장 계약](object-storage-contract.md)을 따릅니다.

### Local-first 동기화 API

상태: Planned. 등록·snapshot/cursor·operation·원본 전송 API와 기존 Object 수정 API의 확장은 [동기화 계약](data-model.md#https-동기화-프로토콜)을 기준으로 한다. 현재 REST와 Ink 멱등 게시를 양방향 동기화가 완료된 상태로 간주하지 않는다.

### AI Grounded Drafts

상태: Implemented

- `POST /api/ai/drafts`: `{"query":"...","title":"...(선택)","limit":5}`로 계정 권한 범위 안의 Markdown 문서와 Ink Object만 인용한 초안(`citations`, `draft_markdown`)을 생성합니다.
- `POST /api/ai/drafts/accept`: `editor` 권한으로 검토한 초안을 허용 경로에 새 `.md` 파일로 저장하고 검색 인덱스에 즉시 반영합니다.

### Git Version Snapshot

상태: Planned

```http
POST /api/git/commit
```

요청:

```json
{
  "message": "Manual version snapshot"
}
```

MVP에서는 내부 관리자 전용으로 제한합니다. 이 endpoint는 local commit을 생성하며 별도 repository push와 offsite backup 성공을 의미하지 않습니다.

## 보안 기준

- 모든 path는 lexical validation 후 `knowledge/` 내부 containment를 확인합니다.
- dot으로 시작하는 hidden segment는 API에서 허용하지 않습니다.
- symlink는 MVP에서 허용하지 않습니다.
- 파일 크기 제한과 확장자 allowlist를 둡니다.
- Git commit, reindex 같은 운영 endpoint는 관리자 권한이 필요합니다.
