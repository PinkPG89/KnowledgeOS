# PostgreSQL · Object API 저장 계약

- 상태: 중앙 서버 구현 계약 · Local-first 후속 설계 연결
- 작성일: 2026-12-18
- 관련 결정: [ADR-011](decision-record.md#adr-011-단일-axum-백엔드와-postgresql을-사용한다) · [호스팅 재설계](hosting-redesign.md#서버와-저장소-경계)

## 1. 목적과 저장소 경계

중앙 KnowledgeOS 서버는 **원본 파일(`BlobStore`·`ObjectStore`)**과 **PostgreSQL 메타데이터·최초 게시 멱등 상태**를 같은 Rust/Axum에서 조율한다. 이 문서의 현재 구현은 최초 Ink 게시와 조회·재전송·정합성 검증을 기준으로 한다.

| 계층 | 저장 경로 / 테이블 | 역할 |
| --- | --- | --- |
| Immutable 원본 Blob | `${KNOWLEDGEOS_OBJECT_ROOT}/blobs/sha256/<2자리>/<digest>` | Ink JSON(`application/vnd.knowledgeos.ink+json`), 음성 등 원본 바이트의 영구 저장 (SHA-256 검증) |
| Object Manifest | `${KNOWLEDGEOS_OBJECT_ROOT}/objects/<object_id>/object.json` | 스키마 버전, `object_id`, `object_type`, `revision`, 제목, 태그, artifact 참조 목록 (atomic staging publish & CAS update) |
| PostgreSQL 상태 | `knowledge_objects`, `object_revisions`, `object_idempotency_keys` | 노트 ID, 현재 revision, 계정 권한(`owner_account`, `scope_root`), 원본 파일 참조(`manifest_hash`, `original_blob_id`), 재전송 멱등 키 관리 |

기본 `KNOWLEDGEOS_OBJECT_ROOT`는 `${KNOWLEDGEOS_STATE_ROOT}/object-store`이며 환경 변수로 별도 경로를 지정할 수 있습니다. PostgreSQL 연결은 `KNOWLEDGEOS_POSTGRES_URL` 환경 변수로 지정합니다.

## 2. 식별자 · Revision · 권한 계약

- **노트 ID (`object_id`)**: UUIDv7 문자열. 클라이언트가 멱등 게시를 위해 전달하거나 생략 시 서버가 생성합니다.
- **Revision (`revision`)**: 1부터 시작하는 단조 증가 양의 정수(`BIGINT`, `>= 1`). ObjectStore의 갱신 계약은 `current_revision + 1`과 `base_manifest_hash` 비교를 사용한다. PostgreSQL HTTP 게시의 현재 범위는 revision 1 생성과 같은 요청의 재전송이며, 기존 Object의 수정 API 및 양방향 sync는 후속 구현이다.
- **권한 경계 (`owner_account`, `scope_root`)**:
  - 게시(`POST /api/objects/ink`)는 `editor` 역할의 웹 세션과 trusted `Origin`이 필요합니다.
  - `scope_root`는 게시한 계정의 `root`(Vault 전체 계정이면 빈 문자열 `""`)로 기록됩니다.
  - 조회(`GET /api/objects`, `GET /api/objects/{object_id}`, `GET /api/objects/{object_id}/blobs/{blob_id}`)는 인증된 계정의 `root`가 해당 Object의 `scope_root`를 포함할 때만 허용합니다. 범위 밖 Object는 존재 여부와 무관하게 `403 web_access_denied`를 반환합니다.

## 3. PostgreSQL 스키마

```sql
CREATE TABLE IF NOT EXISTS knowledge_objects (
    object_id TEXT PRIMARY KEY,
    object_type TEXT NOT NULL,
    revision BIGINT NOT NULL CHECK (revision >= 1),
    title TEXT NOT NULL,
    tags_json TEXT NOT NULL,
    owner_account TEXT NOT NULL,
    scope_root TEXT NOT NULL,
    manifest_hash TEXT NOT NULL,
    original_blob_id TEXT NOT NULL,
    original_media_type TEXT NOT NULL,
    original_size_bytes BIGINT NOT NULL CHECK (original_size_bytes > 0),
    captured_at TEXT NOT NULL,
    received_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS object_revisions (
    object_id TEXT NOT NULL REFERENCES knowledge_objects(object_id) ON DELETE CASCADE,
    revision BIGINT NOT NULL CHECK (revision >= 1),
    manifest_hash TEXT NOT NULL,
    original_blob_id TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    PRIMARY KEY (object_id, revision)
);

CREATE TABLE IF NOT EXISTS object_idempotency_keys (
    owner_account TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_sha256 TEXT NOT NULL,
    object_id TEXT NOT NULL REFERENCES knowledge_objects(object_id) ON DELETE CASCADE,
    revision BIGINT NOT NULL,
    manifest_hash TEXT NOT NULL,
    original_blob_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (owner_account, idempotency_key)
);
```

## 4. 재전송 중복 방지 (Idempotency)

- `POST /api/objects/ink` 요청은 `Idempotency-Key` HTTP 헤더(1~128자 출력 가능 ASCII) 또는 요청 JSON의 `idempotency_key`를 받습니다.
- 서버는 `(owner_account, idempotency_key)`를 키로 정규화된 요청 payload의 `request_sha256`을 기록합니다.
- **응답 유실 후 동일 요청 재전송**:
  - `request_sha256`이 일치하면 새 `object_id`나 새 `revision`을 만들지 않고 기존 게시 결과와 `replayed: true`를 `200 OK`로 반환합니다.
  - `request_sha256`이 다르면 `409 idempotency_conflict`를 반환해 오용을 차단합니다.

## 5. DB · 원본 파일 간 부분 실패 처리

쓰기 순서는 항상 **원본 파일 선행 → PostgreSQL 트랜잭션 커밋**입니다.

1. `InkDocument` strict 검증 (`InkDocument::parse_strict`).
2. `BlobStore::store`로 원본 Ink JSON 바이트를 content-addressed immutable blob에 저장(중복 바이트는 자동 deduplicate).
3. `ObjectStore::create`로 manifest(`objects/<object_id>/object.json`)를 staging + `fsync` + atomic rename으로 게시.
4. PostgreSQL 단일 트랜잭션에서 `knowledge_objects`, `object_revisions`, `object_idempotency_keys`를 기록하고 커밋.

**부분 실패 복구 규칙:**
- **2단계 실패**: staging 파일 정리 후 오류 반환. DB와 ObjectStore 모두 깨끗합니다.
- **3단계 성공 후 4단계(DB 커밋) 실패**:
  - 클라이언트가 같은 `object_id` + `Idempotency-Key`로 재전송하면 현재 `PgObjectStorage::publish_ink`의 복구 분기는 이미 게시된 `ObjectStore` manifest의 blob·제목을 요청과 비교하고 일치할 때 PostgreSQL 커밋을 완료한다. 전체 요청과 권한·태그를 결합한 안전한 복구는 동기화 journal 도입 시 검증한다.
  - `POST /api/objects/reconcile` 호출 시 DB의 모든 행과 `ObjectStore`/`BlobStore`의 `manifest_hash`·`original_blob_id` 무결성을 대조해 불일치를 보고합니다.

## 6. 공통 백업 · 복구 지점

- **백업 범위**:
  1. PostgreSQL 논리/물리 백업 (`pg_dump --format=custom` 또는 SQL dump)
  2. `${KNOWLEDGEOS_OBJECT_ROOT}/blobs` 및 `${KNOWLEDGEOS_OBJECT_ROOT}/objects` 디렉터리 스냅샷
  3. Markdown Vault (`${KNOWLEDGEOS_KNOWLEDGE_ROOT}`)
- **복구 절차**:
  1. 쓰기 서비스 중지 후 별도 PostgreSQL DB와 별도 파일 경로에 DB dump와 `blobs/`·`objects/`를 복원합니다.
  2. 복원된 경로로 Axum을 기동하고 `POST /api/objects/reconcile`로 모든 Object의 `object_id`, `revision`, `manifest_hash`, `original_blob_id`가 파일 원본과 100% 일치함을 검증합니다.
  3. 허용된 계정의 웹 API(`GET /api/objects`, `GET /api/objects/{object_id}`, `GET /api/objects/{object_id}/blobs/{blob_id}`)에서 동일한 노트 ID, revision, 원본 Ink 데이터를 조회합니다.

## 7. 로컬 Object 저장과 동기화 확장 (설계)

현재 `state.rs`의 `initialize_object_storage`는 PostgreSQL 연결이 없으면 Object API 저장소를 초기화하지 않는다. 독립형 데스크톱에서는 검증된 `BlobStore`, `ObjectStore`, domain/strict Ink 모델을 공유하고 로컬 SQLite 메타데이터에 맞는 저장 어댑터를 구성한다. 기존 서버의 PostgreSQL 인터페이스와 파일 API 계약은 유지하며 필요한 공통 application 경계를 추출한다.

- 로컬에서 생성한 Object의 ID는 서버 게시 후에도 유지한다. working manifest와 마지막 중앙 확정 revision/hash를 구분한다.
- 변경 시 base revision 및 base manifest hash를 제출한다. 중앙 서버가 확정한 새 manifest와 receipt를 기록한다. 기존 최초 게시 테스트와 함께 기존 Object 수정·재시도·경합·응답 유실을 검증한다.
- blob은 SHA-256과 크기를 검증한 immutable 원본으로 게시한다. 충돌·전송 불완전·DB 실패에 대비해 참조의 확정 시점과 부분 실패 journal을 관리한다. blob ID만으로 권한을 부여하지 않는다.
- DB와 manifest의 사전/사후 상태 및 미전송 operation을 복구할 수 있어야 한다. 현재 reconcile의 불일치 보고 기능과 복구 작업은 구별한다.

공통 snapshot·operation·변경 로그·삭제·권한·복구 세부 기준은 [데이터 모델](data-model.md)에서 관리한다.
