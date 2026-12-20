# API 명세

- 상태: Active (구현 기준선 + 계획 계약)
- 갱신: 2026-12-20
- 구현 상태: Health, 웹 세션, Markdown 파일 읽기·생성·수정·휴지통 이동/복원, 폴더 생성·이동(링크 갱신), Tree, Search, Metadata(링크·백링크), Attachments(이미지·PDF 읽기), Knowledge Object API(`KnowledgeObjectStorage`: PostgreSQL·SQLite 지원, Ink 게시·CAS 수정·조회·reconcile), AI 근거 초안·채택, Local-first Portable Markdown 동기화 API(`/api/sync/v1/*`)

## 원칙

API는 원본 파일과 Object 저장소에 인증·권한 및 도메인 조건을 적용한다. 로컬 및 중앙 실행의 Local-first 목표는 [아키텍처](../architecture/overview.md)를 따른다.

모든 path는 `knowledge/` 내부 상대 경로만 허용한다. 상세 validation 규칙은 [Vault·경로·백업 정책](vault-and-backup-policy.md#경로-정책)을 따른다.

```text
허용: projects/agent/README.md
금지: ../../etc/passwd
금지: /absolute/path/file.md
```

## 웹 세션과 Markdown 권한

- `POST /api/web/session`은 JSON `{"id":"editor","token":"<로그인 키>"}`를 받는다. 성공 시 계정 `id`, `role`, `root`와 `HttpOnly`, `SameSite=Strict` 쿠키를 반환한다. HTTPS에서는 `Secure`와 `__Host-` 접두사를 적용한다. 세션은 발급 후 8시간 유효하다.
- `GET /api/web/session`은 현재 계정 정보를 반환한다. `DELETE /api/web/session`은 세션을 폐기하고 쿠키를 만료시킨다.
- `/api/files`, `/api/files/{*path}`, `/api/attachments/{*path}`, `/api/metadata/{*path}`, `/api/tree`, `/api/search`는 웹 세션이 필요하다. `reader`는 계정의 `root` 아래를 조회·검색·링크 해석·첨부 열람할 수 있고 `editor`는 같은 범위에서 생성·수정할 수 있다. Tree는 루트에서 허용 폴더에 이르는 경로를 표시한다. 범위 제한 계정의 검색·메타데이터·첨부 조회는 허용 경로 안에서만 동작한다.
- 로그인·로그아웃·파일 생성·수정 요청은 설정한 브라우저 origin과 정확히 일치하는 `Origin`을 요구한다. React가 보내는 `X-KnowledgeOS-Account`는 현재 세션과 일치해야 한다.
- 인증이 없거나 만료되면 `401 web_login_required`, 권한 또는 origin 검증이 실패하면 `403 web_access_denied`를 반환한다. 웹 세션과 보호된 Markdown 응답은 `Cache-Control: no-store`를 사용한다.

[로컬 계정 구성 및 재현](../guides/development.md#로컬-실행)

## 공통 오류 형식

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

- **파일 읽기**: `invalid_path` (400), `path_not_allowed` (403), `file_not_found` (404), `read_conflict` (409), `file_too_large` (413), `not_a_markdown_file`/`not_a_regular_file`/`invalid_utf8` (422), `internal_error` (500)
- **파일 생성**: `invalid_request`/`invalid_path` (400), `path_not_allowed` (403), `parent_not_found` (404), `file_already_exists` (409), `file_too_large` (413), `not_a_markdown_file`/`parent_not_directory` (422), `internal_error` (500)
- **파일 수정**: `invalid_request`/`invalid_path`/`invalid_base_hash` (400), `path_not_allowed` (403), `file_not_found` (404), `write_conflict` (409), `file_too_large` (413), `not_a_markdown_file`/`not_a_regular_file`/`invalid_utf8` (422), `internal_error` (500)

## Endpoints

### Health

상태: Implemented — backend는 제공 전에 단일 활성 Vault의 존재·directory 여부·접근 가능성을 검증한다.

```http
GET /api/health
```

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
GET /api/tree?path=projects
```

- `path`를 생략하거나 비우면 Vault root, 값이 있으면 해당 directory의 직계 children(깊이 1 고정)을 반환한다.
- directory와 lowercase `.md` file만 반환하며 hidden entry, descendant symlink, special file, non-Markdown file은 제외한다.
- directory-first, 각 group 안에서 Rust 문자열 오름차순으로 정렬하며 blocking filesystem scan은 Tokio blocking pool에서 실행한다.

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

### Read File

상태: Implemented

```http
GET /api/files/{*path}
```

```json
{
  "path": "projects/agent.md",
  "content": "# Agent\n",
  "hash": "sha256:...",
  "size": 8,
  "modified_at": "2026-07-11T12:00:00.000Z"
}
```

- `content`는 파싱하지 않은 UTF-8 Markdown 원문, `hash`는 원문 byte의 lowercase SHA-256, `modified_at`은 UTC RFC3339 millisecond 형식이다.
- 기본 최대 크기는 5 MiB이며 `KNOWLEDGEOS_MAX_MARKDOWN_BYTES`로 변경할 수 있다.
- 읽기 전후 metadata가 다르면 한 번 재시도하고 반복 변경 시 `409 read_conflict`를 반환한다.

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

- `base_hash`는 `sha256:`와 64자리 lowercase hex여야 한다. 현재 파일 hash와 다르면 원본을 유지하고 `409 write_conflict`와 `current_hash`를 반환한다.
- 같은 directory의 temp 파일에 write·flush·`fsync`한 뒤 atomic rename하며 backend 내부 동시 write는 직렬화한다.

### Create File

상태: Implemented

```http
POST /api/files
```

```json
{
  "path": "projects/new-note.md",
  "content": "# New Note\n"
}
```

- 성공 시 `201 Created`. 부모 directory는 미리 존재해야 하며 기존 file/directory가 있으면 `409 file_already_exists`를 반환한다.

### Create Directory & Move / Rename

상태: Implemented

```http
POST /api/directories
{"path": "projects/new-project"}

POST /api/move
{"from": "projects/old.md", "to": "projects/new.md"}
```

- `POST /api/move`는 Markdown 파일 또는 폴더를 이동·이름 변경하고 계정 권한 범위 내 다른 문서의 상대 Markdown 링크와 `[[wikilink]]`를 자동 갱신한다(`updated_links` 반환).

### Delete, Trash List & Restore

상태: Implemented

```http
DELETE /api/files/{*path}
GET /api/trash
POST /api/trash/restore
```

- `DELETE`는 실제 삭제 대신 `_trash/<YYYY-MM-DD>/<original_path>`로 이동하고 검색 인덱스에서 제거한다.
- `POST /api/trash/restore`는 `{"trashed_path":"_trash/...","target_path":null}`을 받아 계정 권한 범위 안의 원래 경로(또는 지정 경로)로 복원하고 검색 인덱스에 즉시 재반영한다.

### Search

상태: Implemented

```http
GET /api/search?q=architecture&path_prefix=projects&limit=20
```

- `limit` 기본값은 20(허용 1–100). `score`는 relative BM25 값이며 검색어는 FTS operator가 아닌 literal token의 `AND` 조건으로 처리한다.

### Metadata

상태: Implemented

```http
GET /api/metadata/{*path}
```

- 권한이 허용된 계정 범위(`root`) 안에서 문서의 제목, 태그, 헤딩 앵커, 상대 Markdown 링크·`[[wikilink]]`·`![[첨부]]` 해석 결과와 백링크를 반환한다.
- 동명 노트나 첨부가 여러 개 있으면 `status: "ambiguous"`와 후보 경로 목록을 반환하며 권한 범위 밖의 항목은 노출하지 않는다.

### Read Attachment

상태: Implemented

```http
GET /api/attachments/{*path}
```

- 허용된 이미지(`.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`)와 `.pdf` 파일의 원본 바이트를 변형 없이 반환한다.
- `Content-Type`, `X-Content-Type-Options: nosniff`, `Content-Disposition: inline`, `ETag`, `X-Content-Sha256`, `Cache-Control: no-store` 헤더를 포함한다.
- 기본 최대 크기는 25 MiB(`KNOWLEDGEOS_MAX_ATTACHMENT_BYTES`). 미허용 확장자는 `422 unsupported_attachment_type`, 범위 밖은 `403 web_access_denied`, symlink/Vault 밖은 `403 path_not_allowed`.

### Knowledge Object API

상태: Implemented (`KnowledgeObjectStorage` trait — `KNOWLEDGEOS_POSTGRES_URL` 설정 시 `PgObjectStorage`, 미설정 시 로컬 `SqliteObjectStorage` 자동 활성화)

- `POST /api/objects/ink`: `editor` 권한 + `Idempotency-Key` 헤더(또는 body 필드) + strict `InkDocument` JSON으로 Ink Object를 게시한다. 동일 키·동일 payload 재전송 시 `200 OK`와 `replayed: true`, 다른 payload면 `409 idempotency_conflict`.
- `PUT /api/objects/{object_id}/ink`: `editor` 권한 + `base_manifest_hash` CAS + strict `InkDocument` JSON으로 기존 Ink Object를 `revision + 1`로 갱신하고 새 immutable blob을 저장한다. 오래된 hash면 `409 object_conflict`와 `current_manifest_hash`를 반환한다.
- `GET /api/objects`: 계정 권한 범위 안의 Object 목록을 반환한다.
- `GET /api/objects/{object_id}`: DB 메타데이터와 `ObjectStore` manifest, 원본 `InkDocument`를 무결성 검증 후 반환한다.
- `GET /api/objects/{object_id}/blobs/{blob_id}`: 해당 Object가 참조하는 원본 blob 바이트를 SHA-256 검증 후 반환한다.
- `POST /api/objects/reconcile`: DB 레코드와 `ObjectStore`/`BlobStore` 파일 원본 간 정합성을 전수 검증한다. 상세 계약은 [Object 저장 계약](object-storage.md)을 따른다.

### AI Grounded Drafts

상태: Implemented

- `POST /api/ai/drafts`: `{"query":"...","title":"...(선택)","limit":5}`로 계정 권한 범위 안의 Markdown 문서와 Ink Object만 인용한 초안(`citations`, `draft_markdown`)을 생성한다.
- `POST /api/ai/drafts/accept`: `editor` 권한으로 검토한 초안을 허용 경로에 새 `.md` 파일로 저장하고 검색 인덱스에 즉시 반영한다.

### Local-first Sync API (Portable Vault + Knowledge Object)

상태: Implemented (SQLite `sync-state.sqlite` + `BlobStore` + `KnowledgeObjectStorage`, `Cache-Control: no-store`; 중앙 PostgreSQL 동기화 어댑터는 후속)

- `POST /api/sync/v1/devices`: 웹 세션(`Origin` 검증)으로 기기를 등록하고 `device_id`, 1회 노출 `device_token`(서버에는 도메인 분리 SHA-256 해시만 저장), `sync_vault_id`, `log_generation`, 계정 `role`/`root`를 반환한다(`201 Created`).
- `DELETE /api/sync/v1/devices/{device_id}`: 웹 세션(`Origin` 검증)으로 본인 계정의 등록 기기를 즉시 폐기한다(`204 No Content`). 폐기된 토큰은 즉시 `401 unauthorized`를 반환한다.
- `GET /api/sync/v1/snapshot`: `Authorization: Bearer <device_token>` 인증. 매 요청 시 라이브 계정 권한과 `root` 범위를 재검증하며, REST·AI·외부 디스크(Markdown·허용 첨부) 및 Knowledge Object 변경을 변경 로그에 동기화한 뒤 허용 범위의 entity 목록과 `snapshot_cursor`·`log_generation`을 페이지 단위로 반환한다.
- `GET /api/sync/v1/changes?cursor=<seq>&log_generation=<uuid>&limit=<n>`: `Bearer` 기기 인증. 허용 범위의 확정 변경 이벤트를 서버 시퀀스 순으로 반환한다. 서버 복원 등으로 `log_generation`이 달라지면 `409 resnapshot_required`와 `current_generation`을 반환한다.
- `POST /api/sync/v1/blobs`: `Bearer` 기기 인증 + `editor` 권한. 첨부 바이너리 바이트를 업로드하고(선택적 `X-Content-Sha256` 검증, `max_attachment_bytes` 제한) `BlobStore`에 저장한 뒤 `blob_id`와 `size_bytes`를 반환한다(`201 Created`).
- `POST /api/sync/v1/operations`: `Bearer` 기기 인증 + `editor` 권한. `operation_id`(UUIDv7)와 `Create`(Markdown·Folder·Attachment)·`Replace`·`ReplaceAttachment`·`Move`·`MoveWithLinks`(다중 파일 링크 갱신 원자 묶음)·`Trash`·`Restore`·`UpsertInkObject`(CAS 기반 Ink Object 생성·수정) payload를 제출한다. 동일 `(account, device, operation_id)`·동일 payload 재전송은 `200 OK`(`replayed: true`), 다른 payload는 `409 idempotency_conflict`, Windows 비호환 파일명·경로는 `422 invalid_portable_path`, 대소문자 경로 충돌·오래된 `base_revision`/`base_hash`·tombstone 수정 시도는 `409 sync_conflict`를 반환한다. 커밋 후 검색 인덱스(FTS5)를 갱신한다.
- `GET /api/sync/v1/blobs/{blob_id}?entity_id=<uuid>`: `Bearer` 기기 인증. 대상 `entity_id`가 호출자 허용 `root` 범위 안이고 해당 `blob_id`를 실제로 참조할 때만 `BlobStore` SHA-256 무결성 검증을 거쳐 원본 바이트를 반환한다.
- `GET /api/sync/v1/objects/{object_id}`: `Bearer` 기기 인증. 계정 허용 범위 안의 Knowledge Object 메타데이터와 원본 `InkDocument`를 무결성 검증 후 반환한다.
- `/api/sync/v1/local/{status,scan-outbox,apply-snapshot,apply-changes,record-receipt,record-conflict,reset-cursor,conflicts/{entity_id}/resolve}`: 독립 실행 데스크톱 앱이 내장 로컬 백엔드의 단일 SQLite writer를 통해 양방향 동기화·충돌 해결(`keep_local`/`accept_server`)을 구동하는 로컬 웹 세션 브리지.

### Planned Endpoints

- **중앙 PostgreSQL 동기화 어댑터**: 다중 노드 중앙 운영 시 `sync-state.sqlite`와 동일 계약을 PostgreSQL로 확장. 상세 계약은 [데이터 모델과 동기화 계약](../architecture/data-and-sync.md#https-동기화-프로토콜).
- **Reindex** (`POST /api/index/rebuild`): 관리자 전용 인덱스 재구축.
- **Git Version Snapshot** (`POST /api/git/commit`): 관리자 전용 로컬 스냅샷 커밋.

## 내장 MCP (계획)

현재 `backend/src/main.rs`와 `backend/src/api/mod.rs`에는 MCP 서버가 연결되어 있지 않다.

### 첫 범위와 구현 순서

- **전송·프로토콜**: 착수 시 대상 MCP 클라이언트 하나와 실행 형태를 정한다(원격이면 Axum의 Streamable HTTP, 로컬 하위 프로세스면 `stdio`). 클라이언트와 SDK가 함께 지원하는 프로토콜 버전을 명시한다(`2026-07-28`은 `server/discover`, 이전 세대는 `initialize` 기반). [MCP 전송](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports) · [MCP 도구 규격](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)
- **첫 도구 범위**: 합성 **Portable Vault의 Markdown 읽기 두 가지**(`search`, `fetch`). 원격 쓰기와 Secure Vault 접근은 후속 범위다([Secure RAG](secure-rag.md)).
- **공통 경계 재사용**: `backend/src/api/search.rs`, `backend/src/api/files.rs`, `backend/src/application/web_access/permissions.rs`의 권한 판정과 저장소 검증을 공유해 호출자가 전달한 경로나 검색 prefix를 인증된 계정 범위 안에서 해석한다.
- **인증**: HTTP 클라이언트의 인증·토큰 검증·Origin 처리를 선택한 전송 규격에 맞춰 정하며 인증 정보와 문서 원문을 로그·예제에 남기지 않는다. [MCP HTTP 인증](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization)

### 완료 기준

| 검증 | 합성 Vault에서 확인할 결과 |
| --- | --- |
| 실제 클라이언트 연결 | 기록한 프로토콜 버전으로 연결하고 `tools/list`·`tools/call`로 `search`·`fetch`를 실행한다. 한글 질의 참조로 기대한 Markdown과 인용 식별자가 반환된다. |
| 인증 및 폴더 권한 | 권한이 다른 두 계정으로 미인증·범위 밖 prefix·타 계정 참조를 차단한다. 경로·제목·본문이 노출되지 않는다. |
| 입력 및 응답 경계 | 잘못된 도구·입력, 비정상 상대 경로, 크기 제한 초과에서 계약 오류를 반환한다. canonical path와 Vault 경계를 통과한 문서만 읽는다. |
| 기존 기능 회귀 | REST 읽기·검색·권한·저장·`409`·로그아웃 계약 테스트가 통과하고 MCP 호출 전후 Vault 파일이 일치한다. |

## 보안 기준

- 모든 path는 lexical validation 후 `knowledge/` 내부 containment를 확인한다.
- dot으로 시작하는 hidden segment와 symlink는 허용하지 않는다.
- 파일 크기 제한과 확장자 allowlist를 적용하며, 운영 endpoint(reindex, Git commit 등)는 관리자 권한을 요구한다.
