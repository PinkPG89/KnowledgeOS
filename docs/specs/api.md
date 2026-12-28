# API 명세

- 상태: Active (구현 기준선 + 계획 계약)
- 갱신: 2026-12-24
- 구현 상태: Health, 웹 세션(독립·리허설 JSON + 호스팅 PostgreSQL 영속 세션), Tailscale 폐쇄망 호스팅 회원가입·초대·관리자 API(`/api/web/{auth-config,invites,register,tokens}`, `/api/admin/{users,invites,audit}`), Markdown 파일 읽기·생성·수정·휴지통 이동/복원, 폴더 생성·이동(링크 갱신), Tree, Search, Metadata(링크·백링크), Attachments(이미지·PDF 읽기), Knowledge Object API(`KnowledgeObjectStorage`: PostgreSQL·SQLite 지원, Ink 게시·CAS 수정·조회·reconcile), AI 근거 초안·채택, Local-first Portable Markdown 동기화 API(`/api/sync/v1/*`), 내장 MCP 서버(Streamable HTTP `POST /mcp` + 호스팅 Scoped MCP 토큰 + 로컬 `mcp-stdio`, 읽기·쓰기)

## 원칙

API는 원본 파일과 Object 저장소에 인증·권한 및 도메인 조건을 적용한다. 로컬 및 중앙 실행의 Local-first 목표는 [아키텍처](../architecture/overview.md)를 따른다.

모든 path는 `knowledge/` 내부 상대 경로만 허용한다. 상세 validation 규칙은 [Vault·경로·백업 정책](vault-and-backup-policy.md#경로-정책)을 따른다.

```text
허용: projects/agent/README.md
금지: ../../etc/passwd
금지: /absolute/path/file.md
```

## 웹 세션과 Markdown 권한

- `POST /api/web/session`은 호스팅 계정의 JSON `{"id":"person","password":"<비밀번호>"}`를 받는다. 기존 웹·앱 클라이언트의 `token` 필드는 호환되며, 호스팅 모드에서는 그 입력도 PostgreSQL 계정의 Argon2id 비밀번호로 검증한다. 독립 실행·리허설 모드에서는 SHA-256 기반 랜덤 로그인 키를 `token`으로 전달한다. `password`와 `token`을 함께 지정하면 `400`을 반환한다. 성공 시 계정 `id`, `role`, `root`, `platform_role`(`"user" | "ops_admin"`)과 `HttpOnly`, `SameSite=Strict` 쿠키를 반환한다. HTTPS에서는 `Secure`와 `__Host-` 접두사를 적용한다. 세션은 발급 후 8시간 유효하며, 호스팅 모드(`KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL`)에서는 `knowledgeos_auth.web_sessions`에 영속 저장된다.
- `(계정 ID, 클라이언트 IP)`별 실패 Rate Limiter가 반복 로그인 실패 시 `429 web_login_rate_limited`로 제한하며, 코어 비례 bounded concurrency pool로 타 계정의 정상 로그인 가용성을 보호한다.
- `GET /api/web/session`은 현재 계정 정보(`id`, `role`, `root`, `platform_role`)를 반환한다. `DELETE /api/web/session`은 세션을 폐기하고 쿠키를 만료시킨다.
- `GET /api/web/auth-config`는 호스팅 계정 모드 활성화 여부(`hosted_accounts`)와 초대 없는 가입 신청 토글(`allow_self_registration`)을 반환한다.
- `/api/files`, `/api/files/{*path}`, `/api/attachments/{*path}`, `/api/metadata/{*path}`, `/api/tree`, `/api/search`는 웹 세션이 필요하다. `reader`는 계정의 `root` 아래를 조회·검색·링크 해석·첨부 열람할 수 있고 `editor`는 같은 범위에서 생성·수정할 수 있다. Tree는 루트에서 허용 폴더에 이르는 경로를 표시한다. 범위 제한 계정의 검색·메타데이터·첨부 조회는 허용 경로 안에서만 동작한다.
- 로그인·로그아웃·회원가입·관리자 변경·파일 생성·수정 요청은 설정한 브라우저 origin과 정확히 일치하는 `Origin`을 요구한다. React가 보내는 `X-KnowledgeOS-Account`는 현재 세션과 일치해야 한다.
- 인증이 없거나 만료되면 `401 web_login_required`, 권한 또는 origin 검증이 실패하거나 `pending_approval`/`disabled` 상태면 `403 web_access_denied`를 반환한다. 웹 세션과 보호된 응답은 `Cache-Control: no-store`를 사용한다.

### 호스팅 회원가입 · Scoped MCP 토큰 · 관리자 API (Tailscale 폐쇄망)

상태: Implemented (`KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL` 설정 시 활성화, 미설정 시 독립 실행·로컬 JSON 모드 100% 하위 호환)

- `GET /api/web/invites/{token}`: 1회용 초대 토큰의 비밀이 아닌 메타데이터(`suggested_user_id`, `display_name`, `doc_role`, `scope_root`, `auto_create_user_folder`, `expires_at`)를 미리 확인한다. 만료·폐기·사용 완료 시 `404 invalid_invite`.
- `POST /api/web/register`: `Origin` 검증 필수.
  - `invite_token` 제공 시: 1회용 초대를 원자적으로 소비해 `active` 계정을 생성하고(`201 Created`), `auto_create_user_folder=true`이면 Vault 내부 `users/<id>` 개인 폴더를 안전하게 생성·바인딩한다.
  - `invite_token` 미제공 시: `KNOWLEDGEOS_ALLOW_SELF_REGISTRATION=1`일 때만 `pending_approval` 계정을 등록한다(`202 Accepted`). 승인 전까지 모든 API는 `403 web_access_denied`(Zero-Access)로 차단된다.
- `GET /api/web/tokens`, `POST /api/web/tokens`, `DELETE /api/web/tokens/{token_id}`: 활성 호스팅 사용자가 본인 권한(`role`, `root`) 이내의 Scoped MCP 토큰(`kos_pat_...`, DB에는 도메인 분리 SHA-256만 저장)을 발급·조회·폐기한다.
- `/api/admin/*`: `AuthenticatedWebRequest`에서 `platform_role == "ops_admin"` 및 `Origin` 검증을 통과한 운영 관리자만 접근할 수 있다(일반 `reader`/`editor` 접근 시 `403 web_access_denied`).
  - `GET /api/admin/invites`, `POST /api/admin/invites`, `DELETE /api/admin/invites/{invite_id}`: 1회용 초대 링크 발급(원문 토큰 1회만 반환)·목록·폐기.
  - `GET /api/admin/users`, `PATCH /api/admin/users/{id}`: 계정 목록, 가입 승인(`pending_approval` → `active`), 문서 역할(`reader`/`editor`)·폴더 범위(`scope_root` 또는 `auto_create_user_folder`) 수정, 계정 비활성화(`disabled`)/재활성화. 비활성화 트랜잭션에서 해당 계정의 `web_sessions`, `api_tokens`, `sync_devices`를 즉시 일괄 폐기한다. 마지막 활성 `ops_admin`은 보호(`409 last_admin_protected`)된다.
  - `GET /api/admin/users/{id}/tokens`, `POST /api/admin/users/{id}/tokens`, `DELETE /api/admin/users/{id}/tokens/{token_id}`: 관리자용 사용자 Scoped MCP 토큰 관리.
  - `GET /api/admin/audit?limit=50&before_seq=<seq>`: 불변 권한·계정 감사 로그(`knowledgeos_auth.audit_events`) 조회.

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

### Health & Readiness

상태: Implemented — 공개 liveness(`/api/health`)와 의존성 readiness(`/api/ready`)를 분리하며, 두 엔드포인트 모두 서버 내부 파일시스템 경로(`knowledge_root` 등)를 노출하지 않는다.

```http
GET /api/health
```

```json
{
  "status": "ok",
  "version": "0.1.0"
}
```

```http
GET /api/ready
```

```json
{
  "status": "ok",
  "version": "0.1.0",
  "checks": {
    "vault": "ok",
    "hosted_auth": "disabled",
    "search_index": "ok",
    "sync_store": "ok",
    "object_storage": "ok"
  }
}
```

- 필수 의존성(`vault`, 호스팅 모드가 활성화된 경우 `hosted_auth`) 실패 시 `503 Service Unavailable`과 `status: "not_ready"`를 반환한다. 쓰기가 필요한 구성(호스팅 모드, 기본 로컬 모드 또는 `editor` 계정이 포함된 구성)에서는 숨김 임시 파일(`.knowledgeos-ready-probe-*.tmp`) 생성·쓰기·동기화·즉시 삭제 프로브로 Vault 쓰기 가능 여부(권한 거부·`ENOSPC`·I/O 오류)까지 검사하며 사용자 노트·색인·동기화 로그를 오염시키지 않는다.
- 선택 의존성(`search_index`, `sync_store`, `object_storage`)이 초기화되지 않았거나 일시 장애 상태이면 핵심 Markdown CRUD를 유지한 채 `200 OK`와 `status: "degraded"`를 반환한다.
- k3s `livenessProbe`는 `/api/health`, `startupProbe`·`readinessProbe`와 Docker `HEALTHCHECK`는 `/api/ready`를 사용한다.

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

## 내장 MCP

상태: Implemented (`backend/src/mcp/`, 통합 계약 테스트 `backend/tests/mcp_contract.rs`)

### 전송 및 프로토콜

- **프로토콜 버전**: JSON-RPC 2.0 기반 MCP `2025-06-18`, `2025-03-26`, `2024-11-05` 협상(`initialize` → `notifications/initialized` → `tools/list` / `tools/call` / `ping`).
- **Streamable HTTP (`POST /mcp`)**: 기존 Axum 서버에 내장한다.
  - **인증**: 호스팅 모드에서는 `Authorization: Bearer kos_pat_<64hex>`(또는 `<account_id>:kos_pat_<64hex>`) Scoped MCP 토큰을 `knowledgeos_auth.api_tokens`와 소유자 활성 권한의 교집합(`intersection(user_access, token_access)`)으로 실시간 검증한다. 독립·리허설 모드에서는 기존 `Authorization: Bearer <account_id>:<login_token>` 또는 `Authorization: Bearer <login_token>` + `X-KnowledgeOS-Account: <account_id>`를 `KNOWLEDGEOS_WEB_ACCOUNTS_FILE`로 constant-time 검증한다. 미인증/오류 시 `401 Unauthorized` + `WWW-Authenticate: Bearer realm="knowledgeos-mcp"`.
  - **Origin 보호**: 브라우저 `Origin` 헤더가 있으면 `KNOWLEDGEOS_TRUSTED_ORIGIN`과 정확히 일치해야 하며, 불일치 시 `403 forbidden_origin`을 반환한다(비-브라우저 MCP 클라이언트가 `Origin`을 생략한 경우는 허용).
  - **응답**: JSON-RPC 요청은 `200 OK`, notification(`id` 없음)은 `202 Accepted`, `GET /mcp`는 `405 Method Not Allowed`, `DELETE /mcp`는 `204 No Content`, 모든 응답에 `Cache-Control: no-store`를 적용한다.
- **로컬 `stdio` (`knowledgeos-backend mcp-stdio`)**:
  - `knowledgeos-backend mcp-stdio [--role reader|editor] [--root <relative-path>]` (또는 `--mcp-stdio`, 환경 변수 `KNOWLEDGEOS_MCP_STDIO_ROLE`·`KNOWLEDGEOS_MCP_STDIO_ROOT`).
  - `stdout`은 줄 단위(NDJSON) JSON-RPC 응답 전용으로 유지하며 `tracing` 로그는 `stderr`로만 출력한다.

### 도구 목록과 권한 경계

REST와 동일한 `WebAccess`(`role`, `root`) 및 `CanonicalPath`/`MarkdownPath` 검증을 공유한다. `reader`는 `tools/list`에서 읽기 도구 4종만 볼 수 있으며 쓰기 도구를 직접 호출해도 `access_denied`로 차단된다.

| 도구 | 필요 역할 | 설명 |
| --- | --- | --- |
| `search` | `reader` / `editor` | 허용 폴더 범위 내 FTS5 전문 검색(`query`, 선택 `path_prefix`, `limit` 1–100) |
| `fetch` | `reader` / `editor` | Markdown 원문, `hash`(`base_hash`), 크기, 수정 시각 및 선택적 헤딩·링크·백링크 메타데이터 |
| `list_tree` | `reader` / `editor` | 허용 폴더 범위 내 직계 디렉터리·파일 목록 조회 |
| `list_trash` | `reader` / `editor` | 허용 폴더 범위 내 `_trash/` 복구 가능 항목 조회 |
| `create_note` | `editor` | 새 `.md` 파일 원자적 생성 및 검색 인덱스 즉시 갱신 |
| `update_note` | `editor` | **`base_hash` 필수** 낙관적 동시성 제어(OCC) 원자적 수정(불일치 시 `write_conflict`) |
| `create_directory` | `editor` | 허용 폴더 범위 내 새 디렉터리 생성 |
| `move_entry` | `editor` | 파일/폴더 이동·이름 변경 및 범위 내 링크 자동 갱신 |
| `trash_note` | `editor` | `.md` 문서를 `_trash/`로 복구 가능하게 이동 |
| `restore_trash` | `editor` | `_trash/` 문서를 원래 경로 또는 지정 `target_path`로 복원 |

- Secure Vault 암호화 원본 접근은 본 범위에서 제외하며 [Secure RAG](secure-rag.md)의 후속 계약에서 다룬다.

## 보안 기준

- 모든 path는 lexical validation 후 `knowledge/` 내부 containment를 확인한다.
- dot으로 시작하는 hidden segment와 symlink는 허용하지 않는다.
- 파일 크기 제한과 확장자 allowlist를 적용하며, 운영 endpoint(reindex, Git commit 등)는 관리자 권한을 요구한다.
