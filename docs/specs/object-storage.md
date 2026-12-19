# Knowledge Object 저장 계약 (PostgreSQL · SQLite · Ink · Voice)

- 상태: 중앙 서버 및 로컬 어댑터 구현 계약 + Ink/Voice 원본 스키마
- 갱신: 2026-12-19
- 관련 결정: [ADR-008](../architecture/decisions.md#adr-008-portable-knowledge-object-bundle을-원본-단위로-추가한다) · [ADR-010](../architecture/decisions.md#adr-010-ink를-원본-evidence로-보존하고-native-android-capture로-수집한다) · [ADR-011](../architecture/decisions.md#adr-011-단일-axum-백엔드와-postgresql을-사용한다)

## 1. 목적과 저장소 경계

KnowledgeOS는 **원본 파일(`BlobStore`·`ObjectStore`)**과 **카탈로그 DB(중앙 PostgreSQL / 로컬 SQLite)**를 `KnowledgeObjectStorage` trait(`backend/src/infrastructure/object_storage.rs`) 및 공통 `CatalogObjectStorage<C>`로 조율한다.

| 계층 | 저장 경로 / 구현 | 역할 |
| --- | --- | --- |
| Immutable 원본 Blob | `${KNOWLEDGEOS_OBJECT_ROOT}/blobs/sha256/<2자리>/<digest>` (`BlobStore`) | Ink JSON(`application/vnd.knowledgeos.ink+json`), 음성 등 원본 바이트의 영구 저장 (SHA-256 검증·중복 제거) |
| Object Manifest | `${KNOWLEDGEOS_OBJECT_ROOT}/objects/<object_id>/object.json` (`ObjectStore`) | 스키마 버전, `object_id`, `object_type`, `revision`, 제목, 태그, artifact 참조 목록 (atomic staging publish & CAS update) |
| 카탈로그 DB | `PgObjectStorage`(PostgreSQL) / `SqliteObjectStorage`(SQLite) — `knowledge_objects`, `object_revisions`, `object_idempotency_keys` | 노트 ID, 현재 revision, 계정 권한(`owner_account`, `scope_root`), 원본 참조(`manifest_hash`, `original_blob_id`), 재전송 멱등 키 관리 |
| 파생 캐시 | `${KNOWLEDGEOS_STATE_ROOT}/derived/`, `object-index.sqlite`, `jobs.sqlite` | 전사, 요약, OCR, 미리보기, 검색 projection (원본에서 재생성 가능) |

기본 `KNOWLEDGEOS_OBJECT_ROOT`는 `${KNOWLEDGEOS_STATE_ROOT}/object-store`이며 환경 변수로 재지정할 수 있다. PostgreSQL 연결은 `KNOWLEDGEOS_POSTGRES_URL`로 지정하며, 로컬 독립형 데스크톱은 PostgreSQL 없이 `SqliteObjectStorage`로 동일한 파일·DB 계약을 사용한다.

## 2. 식별자 · Revision · 권한 계약

- **`ObjectId` / `ArtifactId`**: lowercase canonical UUIDv7. path와 독립적인 논리 식별자이며 오프라인 생성이 가능하다.
- **`BlobId`**: `sha256:<64자리 lowercase hex>`. 실제 바이트 내용을 식별하며 덮어쓰지 않는다.
- **`revision`**: 1부터 시작하는 단조 증가 양의 정수(`BIGINT`, `>= 1`). `POST /api/objects/ink`로 revision 1을 멱등 게시하고, `PUT /api/objects/{object_id}/ink`로 `base_manifest_hash` compare-and-swap 기반 `current_revision + 1` 갱신을 수행한다(오래된 hash는 `409 object_conflict`). 기기 간 양방향 sync는 후속 구현이다.
- **권한 경계 (`owner_account`, `scope_root`)**:
  - 게시(`POST /api/objects/ink`)는 `editor` 역할의 웹 세션과 trusted `Origin`이 필요하다.
  - `scope_root`는 게시한 계정의 `root`(Vault 전체면 `""`)로 기록한다.
  - 조회(`GET /api/objects`, `GET /api/objects/{object_id}`, `GET /api/objects/{object_id}/blobs/{blob_id}`)는 인증된 계정의 `root`가 해당 Object의 `scope_root`를 포함할 때만 허용하며 범위 밖은 존재 여부와 무관하게 `403 web_access_denied`를 반환한다. blob ID만으로 권한을 부여하지 않는다.

## 3. 카탈로그 DB 스키마

PostgreSQL과 SQLite 어댑터는 동일한 논리 스키마와 제약(`revision >= 1`, `original_size_bytes > 0`, FK `ON DELETE CASCADE`)을 유지한다.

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

## 4. 멱등 재전송과 부분 실패 처리

- `POST /api/objects/ink`는 `Idempotency-Key` 헤더(1~128자 출력 가능 ASCII) 또는 요청 JSON의 `idempotency_key`를 받는다.
- `(owner_account, idempotency_key)`와 정규화된 요청의 `request_sha256`을 기록한다.
  - 동일 `request_sha256` 재전송 → 새 revision을 만들지 않고 기존 결과 + `replayed: true` (`200 OK`) 반환.
  - 다른 `request_sha256` → `409 idempotency_conflict`.
- **쓰기 순서는 항상 원본 파일 선행 → DB 트랜잭션 커밋**이다(존재하지 않는 blob을 참조하는 manifest 금지):
  1. 원본 도메인 strict 검증 (`InkDocument::parse_strict` 등).
  2. `BlobStore::store`로 content-addressed immutable blob 저장(동일 바이트 자동 deduplicate).
  3. `ObjectStore::create`로 manifest(`objects/<object_id>/object.json`)를 staging + `fsync` + atomic rename으로 게시.
  4. 단일 DB 트랜잭션에서 `knowledge_objects`, `object_revisions`, `object_idempotency_keys` 커밋.
- **부분 실패 복구**:
  - 2단계 실패 시 staging을 정리하고 종료(orphan blob은 보존 기간 및 reachability scan 후에만 GC).
  - 3단계 성공 후 4단계 DB 커밋이 실패한 경우, 같은 `object_id` + `Idempotency-Key` 재전송 시 `CatalogObjectStorage::publish_ink`가 이미 게시된 manifest의 blob·제목을 검증해 DB 커밋을 수렴시킨다.
  - `POST /api/objects/reconcile`은 DB 행과 `ObjectStore`/`BlobStore`의 `manifest_hash`·`original_blob_id` 무결성을 전수 대조해 불일치를 보고한다.

## 5. Manifest와 권위 데이터 경계

- `object.json`은 `schema_version`, `object_id`, `object_type`(`voice_note` | `ink_note`), `revision`, `title`, `tags`, `captured_at`, `received_at`, `updated_at`, `origin`, `artifacts[]`, namespaced `extensions`를 가진다.
- 지원하지 않는 major schema version은 거부하고, 동일 major의 namespaced extension은 round-trip에서 보존한다.
- 자동 생성된 preview, OCR, transcript, summary, diagram graph, 미채택 AI 제안은 derived cache이며 manifest에 넣지 않는다. 사용자가 채택·수정한 결과만 새 `ArtifactId`, durable blob과 immutable provenance record로 승격한다.
- `ArtifactRole`: `OriginalAudio`, `OriginalInk`, `AcceptedTranscript`, `AcceptedSummary`, `AcceptedArchitectureReview`, `AcceptedAdrDraft`, `AcceptedTaskDraft`.

## Ink Knowledge Object 계약

### Android 기술 경계

- Galaxy 앱(`apps/galaxy/`)은 Kotlin·Jetpack Compose·Jetpack `Ink API 1.0.0`(stable)을 사용한다.
- Jetpack 내부 직렬화 포맷은 캐시·호환성 테스트에만 사용하고 장기 원본은 KnowledgeOS가 소유하는 아래 JSON 계약으로 저장한다.

### 원본 Ink v1 JSON 스키마

- **Media type**: `application/vnd.knowledgeos.ink+json;version=1` (권장 확장자 `.kosink.json`)
- **좌표 단위**: signed integer micrometre(`um`), float 금지 (NaN/Infinity와 플랫폼별 오차 차단)
- **시간 단위**: capture 시작 기준 unsigned monotonic microsecond(`elapsed_us`), stroke 내부 오름차순 강제
- **식별자**: `document_id`, `layer_id`, `stroke_id`는 문서 내 유일한 lowercase UUIDv7
- **제한**: 16 MiB 선행 바이트 상한, canvas dimension·layer/stroke/sample 수 상한, `pressure_milli` `0..=1000`, 각도 정규 범위 검증.
- Kotlin(`apps/galaxy/ink-contract`)과 Rust(`backend/tests/ink_document_contract.rs`)의 cross-runtime fixture가 동일한 원본 의미를 보장한다.

### Spatial Evidence와 Capture Timeline

- `EvidenceLocation`의 공간 근거는 `ArtifactRegion { artifact_id, coordinate_space: DocumentMicrometre, x_um, y_um, width_um, height_um, stroke_ids }`를 사용한다. `stroke_ids`가 있으면 의미 선택의 권위값이고 사각형은 표시·crop 경계다.
- original revision이 바뀌면 이전 `ArtifactId`의 evidence를 자동 재지정하지 않고 stale로 표시한다.
- 동시 녹음 audio가 있으면 Ink와 같은 monotonic capture origin(`t0`)을 사용하며 pause/resume과 `uncertainty_us`를 기록한다. AI 답변에서는 `ArtifactRegion`과 시간 구간 `ArtifactRange`를 각각 인용하고 provenance로 연결한다.
- remote AI에는 whole canvas가 아니라 정책을 통과한 bounded region render와 sanitized projection만 전달한다.

## Voice Knowledge Object 계약

- **원본 보존**: 녹음 audio는 무변환 immutable blob으로 보존하며 `OriginalAudio`로 연결한다. 정규화가 필요한 변환본은 `state/derived/`에 둔다.
- **Transcript JSON 계약**: 검색과 시간 구간 재생의 기준은 `segments[]` (`segment_id`, `0 <= start_ms < end_ms` 오름차순, `text`, 선택적 `confidence`/`speaker`)를 가진 구조화 JSON이며 `transcript.md`는 human-readable projection이다.
- **Processing 경계**: `TranscriptionPort`(`submit`/`poll`/`fetch`)와 `SummaryPort`를 Rust core와 분리해 local worker와 deterministic fake adapter를 교체 가능하게 둔다. 원본 audio 스트리밍은 HTTP `Range`를 지원한다.
- **클라이언트 캡처**: 브라우저 캡처는 OPFS(payload) + IndexedDB(outbox metadata, `Idempotency-Key`) + offset 기반 resumable upload를 사용한다.

## 공통 백업 · 복구 지점

- **백업 범위**:
  1. 카탈로그 DB 백업 (중앙 PostgreSQL `pg_dump --format=custom` / 로컬 SQLite 일관된 스냅샷)
  2. `${KNOWLEDGEOS_OBJECT_ROOT}/blobs` 및 `${KNOWLEDGEOS_OBJECT_ROOT}/objects` 스냅샷
  3. Markdown Vault (`${KNOWLEDGEOS_KNOWLEDGE_ROOT}`)
- **복구 절차**:
  1. 쓰기 중지 후 별도 DB와 별도 파일 경로에 DB dump와 `blobs/`·`objects/`를 복원한다.
  2. 복원 경로로 Axum을 기동하고 `POST /api/objects/reconcile`로 모든 Object의 `object_id`, `revision`, `manifest_hash`, `original_blob_id`가 100% 일치함을 검증한다.
  3. 허용된 계정의 조회 API로 동일 노트 ID, revision, 원본 blob을 확인한다.

공통 snapshot·operation·변경 로그·삭제·권한·복구 세부 기준은 [데이터 모델과 동기화 계약](../architecture/data-and-sync.md)에서 관리한다.
