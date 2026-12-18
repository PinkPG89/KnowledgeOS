# Voice Knowledge Object 최소 수직 프로토타입

- 상태: Proposed
- 작성일: 2026-07-28
- 선행 문서: [Knowledge Object 전환 분석](knowledge-object-transition-analysis.md)

기기 간 양방향 동기화의 후속 계약과 작업 우선순위는 [데이터 모델](data-model.md) 및 [로드맵](roadmap.md)을 따른다.

## 결론

첫 프로토타입은 다음 한 흐름만 끝까지 검증한다.

```text
Android PWA 녹음
  → 브라우저 로컬 원본 보존
  → idempotent upload
  → Voice Object atomic publish
  → local transcription
  → segment FTS projection
  → desktop 검색
  → transcript 구간과 원본 audio range를 evidence로 반환
```

이 기능은 기존 앱을 복사해서 만들지 않는다. 현재 backend와 frontend 안에
`knowledge_objects` 기능 경계를 추가하고, 기존 Markdown 기능과 route는 그대로 유지한다.

## 검증할 가설

1. 사용자는 Markdown 파일보다 “한 번의 음성 기록”을 하나의 지식 단위로 이해한다.
2. 원본 audio와 시간 구간 transcript를 함께 반환하면 검색 결과의 신뢰성이 높아진다.
3. object bundle은 DB 없이도 identity, 원본, provenance를 복구할 수 있다.
4. 현재 filesystem safety, Markdown editor와 FTS 기반을 과도한 중복 없이 재사용할 수 있다.
5. Android PWA에서 network interruption 뒤에도 녹음 원본을 잃지 않고 재전송할 수 있다.

## 프로토타입 범위

### 포함

- Android PWA의 단일 audio recording
- offline-first pending capture
- 하나의 Voice Object 생성
- 원본 audio 무변환 보존
- 선택적 `note.md`
- local transcription adapter
- 시간 구간 단위 transcript
- 파생 summary
- desktop object 목록, 상세, 검색
- 검색 결과에서 해당 audio 구간 재생
- 파생 작업 재시도와 startup reconciliation

### 제외

- video, image, PDF와 OCR
- 실시간 streaming transcription
- 화자 분리 정확도 보장
- artifact의 논리적 다대다 소유
- cloud transcription/summary provider
- remote ChatGPT, MCP와 공개 공유
- 장치 간 완전한 양방향 동기화
- 기존 Markdown의 일괄 bundle 변환

## Object identity

`ObjectId`와 `ArtifactId`는 lowercase canonical UUIDv7을 사용한다. 실제 byte content는
`sha256:<lowercase hex>` 형식의 `BlobId`로 식별한다.

### 선택 이유

- path, title과 장치에 독립적이다.
- Android offline에서도 중앙 sequence 없이 생성할 수 있다.
- timestamp 정렬 특성이 있어 capture 순서 조회에 유리하다.
- UUID 표준 표현을 사용해 언어와 DB 간 호환성이 높다.

UUID timestamp는 표시용 작성 시각의 권위값이 아니다. 장치 clock skew가 있을 수 있으므로
manifest에 `captured_at`, backend의 `received_at`을 별도 기록하고 정렬 tie-breaker에
ObjectId를 사용한다.

## 물리 저장 구조

프로토타입의 영속 원본은 현재 활성 knowledge root 아래의 작은 object bundle과 immutable
blob store로 분리한다. 파생 cache는 state root에 둔다.

```text
knowledge/
├── objects/
│   └── 01985000-0000-7000-8000-000000000001/
│       ├── object.json
│       ├── note.md
│       └── provenance/
│           └── 01985000-0002-7000-8000-000000000003.json
├── blobs/
│   └── sha256/
│       └── ab/
│           └── abcdef0123456789...
├── inbox/
└── projects/

state/
├── derived/
│   └── {processor-fingerprint}/
│       └── {input-blob-id}/
│           ├── transcript.json
│           ├── transcript.md
│           └── summary.md
├── object-index.sqlite
└── jobs.sqlite
```

- `objects/{object_id}`는 기본 locator이며 identity가 아니다. 규모가 커지면 identity를
  바꾸지 않고 prefix sharding을 추가할 수 있다.
- object directory는 filesystem, backup과 local agent에 공개한다.
- 일반 UI는 내부 파일 트리가 아니라 title과 object type을 보여준다.
- `blobs/`는 원본 byte를 SHA-256으로 식별하며 overwrite하지 않는다.
- `state/derived/`는 전부 삭제 후 다시 생성할 수 있다.
- 원본 codec은 보존한다. transcription에 정규화가 필요하면 변환본을 derived cache에 만든다.

프로토타입에서는 하나의 Artifact가 하나의 Object에만 소유된다. 동일 byte를 가진 여러
Artifact는 같은 BlobId를 참조해 물리적으로만 중복을 제거한다. artifact의 논리적 다대다
관계는 실제 요구가 확인된 뒤 추가한다.

## 권위 데이터 경계

| 데이터 | 분류 | 복구 방법 |
|---|---|---|
| `object.json`의 ID, type, original/accepted artifact membership | 영속 원본 | backup/version history |
| `note.md` | 사용자 원본 | backup/version history |
| `blobs/**`의 original/accepted artifact | 사용자 원본, immutable | backup/version history |
| title과 사용자 tag | manifest 원본 | backup/version history |
| 자동 transcript JSON/Markdown | 파생 cache | 원본 audio에서 재생성 |
| 자동 summary | 파생 cache | transcript/audio에서 재생성 |
| 채택된 AI output과 provenance | 영속 원본 | backup/version history |
| SQLite object/segment/search row | 재생성 가능한 projection | bundle scan/reconcile |
| job queue와 lease | 운영 상태 | manifest와 artifact 상태에서 재계획 |

`object.json`은 identity, original과 사용자가 채택한 artifact membership, 사용자
metadata를 보존하는 source of truth다. 자동 생성 결과를 매번 manifest에 추가하지 않는다.
AI output을 사용자가 채택하거나 수정하면 durable blob과 immutable provenance record로
승격한다. `indexed_at`, FTS rank, worker lease 같은 운영 상태는 넣지 않는다.

## Manifest contract

초기 schema는 typed core field와 namespaced `extensions`만 허용한다.

```json
{
  "schema_version": 1,
  "object_id": "01985000-0000-7000-8000-000000000001",
  "object_type": "voice_note",
  "revision": 3,
  "title": "고객 회의 음성 메모",
  "tags": ["meeting", "customer-a"],
  "captured_at": "2026-07-28T12:00:00.000+09:00",
  "received_at": "2026-07-28T12:00:03.000+09:00",
  "updated_at": "2026-07-28T12:02:15.000+09:00",
  "origin": {
    "client": "knowledgeos-pwa",
    "device_id": "local-installation-id"
  },
  "artifacts": [
    {
      "artifact_id": "01985000-0001-7000-8000-000000000002",
      "role": "original_audio",
      "source_kind": "original",
      "blob": {
        "blob_id": "sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789",
        "media_type": "audio/webm",
        "size_bytes": 4821901
      },
      "created_at": "2026-07-28T12:00:03.000+09:00"
    }
  ]
}
```

### Manifest 규칙

- `object_id`는 생성 뒤 변경하지 않는다.
- `revision`은 표시와 진단에 사용하고 update concurrency는 `base_manifest_hash`로 검사한다.
- object-local 사용자 파일 path만 object directory 기준 canonical relative path를 사용한다.
- BlobId는 upload 중 streaming 계산하고 descriptor의 size와 media type을 함께 검증한다.
- 사용자 수정과 AI 생성은 `source_kind`로 구분한다.
- 자동 derived artifact는 manifest를 수정하지 않는다.
- AI output을 채택할 때 새 ArtifactId, durable blob과 immutable provenance record를 만든다.
- 지원하지 않는 major schema version은 거부한다. 동일 major의 namespaced extension은
  읽고 다시 쓸 때 보존한다.

## Transcript contract

검색과 시간 구간 재생의 기준은 Markdown이 아니라 구조화된 JSON이다.
`transcript.md`는 사람이 읽고 export하기 위한 projection이다.

```json
{
  "schema_version": 1,
  "object_id": "01985000-0000-7000-8000-000000000001",
  "source_artifact_id": "01985000-0001-7000-8000-000000000002",
  "language": "ko",
  "segments": [
    {
      "segment_id": "s000001",
      "start_ms": 1240,
      "end_ms": 5870,
      "text": "이번 배포 범위를 먼저 결정하겠습니다.",
      "confidence": 0.93
    }
  ]
}
```

- `0 <= start_ms < end_ms`를 강제한다.
- segment는 시간순이며 겹침을 허용하되 역순은 거부한다.
- confidence를 제공하지 않는 engine은 field를 생략한다.
- speaker label은 engine이 제공할 때만 선택적으로 보존한다.
- transcript schema/parser version이 바뀌면 기존 artifact를 그대로 두고 재생성한다.

## Atomic object publish

단일 파일 writer를 그대로 object transaction으로 확장하지 않는다. blob과 object
directory가 서로 다른 filesystem일 수 있으므로 하나의 rename transaction으로 묶지 않고,
immutable blob을 먼저 publish한다.

```text
1. blob root 안에 backend 전용 upload staging 생성
2. resumable chunk append + size/SHA-256 검증 + fsync
3. digest path로 blob atomic publish; 이미 있으면 검증 후 재사용
4. object destination parent 아래에 object staging 생성
5. 초기 note와 blob descriptor를 포함한 manifest 쓰기 + fsync
6. object staging을 destination으로 atomic rename + parent fsync
7. projection upsert와 processing job enqueue
```

각 staging은 해당 destination과 같은 filesystem에 있어야 한다. blob publish 뒤 object
publish 전에 장애가 나면 참조되지 않은 orphan blob만 남으며 startup reconciliation과
보존 기간 기반 GC가 처리한다. manifest를 먼저 publish해 존재하지 않는 blob을 참조하는
순서는 허용하지 않는다. 임시 이름은 backend가 생성하며 사용자 입력을 포함하지 않는다.
일반 tree와 object scan은 예약된 임시 이름을 노출하지 않는다.

destination이 이미 있으면 같은 `Idempotency-Key`, ObjectId와 audio hash인 경우 기존
object를 반환한다. 하나라도 다르면 conflict로 처리한다. 실패한 staging directory는
startup cleanup 대상이며 publish된 original은 processing 실패 때문에 rollback하지 않는다.

Object 수정은 전체 directory rename이 아니라 durable blob/provenance를 먼저 publish한 뒤
manifest를 `base_manifest_hash` compare-and-swap으로 atomic replace한다. 참조되지 않은
original blob은 즉시 삭제하지 않고 별도 GC 정책으로만 정리한다.

## Android capture state machine

```text
idle
  → recording
  → captured-local
  → upload-pending
  → uploading
  → server-committed
  → processing
  → ready
```

오류 상태는 `permission-denied`, `capture-failed`, `upload-paused`, `upload-failed`,
`processing-failed`로 구분한다.

- 녹음 byte는 OPFS에 쓰고 capture metadata, ObjectId, upload resource와 offset은
  IndexedDB에 transaction으로 저장한다.
- ObjectId, ArtifactId와 `Idempotency-Key`는 client에서 한 번 생성하고 재시도 때 유지한다.
- online event만 믿지 않고 사용자의 수동 재시도와 exponential backoff를 함께 제공한다.
- `navigator.storage.persist()` 결과와 quota estimate를 기록하고 공간 부족 시 녹음을
  시작하지 않는다.
- offset 기반 resumable upload를 사용하며 backend object commit 응답을 받은 뒤에만 OPFS
  payload와 outbox metadata를 삭제한다.
- prototype limit은 기본 30분 또는 50 MiB 중 먼저 도달한 값으로 둔다.
- 지원 MIME은 runtime의 `MediaRecorder.isTypeSupported`로 선택하고 실제 MIME과 확장자를
  함께 저장한다.
- microphone permission을 받기 전 object를 만들지 않는다.

OPFS와 IndexedDB는 사용자가 site data를 삭제하면 함께 제거될 수 있으며 완전한 장치
동기화 계층이 아니다. prototype에서는 server commit 전 capture 유실 방지와 재전송까지만
책임진다. Background Sync는 progressive enhancement이며 foreground/manual resume 경로를
항상 제공한다.

## Processing boundary

Rust core에 특정 AI runtime을 직접 결합하지 않는다.

```text
TranscriptionPort
├── submit(input artifact, options) -> JobId
├── poll(JobId) -> ProcessingState
└── fetch(JobId) -> Transcript

SummaryPort
└── generate(transcript artifact, options) -> Summary
```

- production prototype은 local worker adapter를 우선한다.
- unit/integration test는 deterministic fake adapter를 사용한다.
- worker 입력은 object 전체가 아니라 선택된 original artifact다.
- worker 출력은 staging에서 schema validation 후에만 `state/derived/` cache로 publish한다.
- job lease, retry count와 last error는 SQLite 운영 table에 둔다.
- manifest와 artifact scan만으로 미완료 job을 다시 계획할 수 있어야 한다.
- 자동 retry는 source manifest를 수정하지 않는다.
- 사용자가 결과를 채택하면 새 ArtifactId와 provenance record를 durable source로 승격한다.

Cloud provider는 이 prototype에 넣지 않는다. 후속 도입 시 artifact별 전송 승인,
provider/model, retention 정책과 transfer audit가 먼저 필요하다.

## Search와 evidence

기존 Markdown FTS를 즉시 제거하지 않고 신규 object projection table을 추가한다.

```text
objects
├── object_id PK
├── locator UNIQUE
├── object_type
├── title
├── manifest_hash
└── updated_at

artifacts
├── artifact_id PK
├── object_id FK
├── role
├── media_type
├── blob_id
└── size_bytes

transcript_segments
├── object_id
├── artifact_id
├── segment_id
├── start_ms
├── end_ms
└── text

search_object_segments (FTS5)
├── object_id UNINDEXED
├── artifact_id UNINDEXED
├── segment_id UNINDEXED
├── title
└── text
```

검색 결과는 단순 path가 아니라 다음 evidence를 반환한다.

```json
{
  "object_id": "01985000-0000-7000-8000-000000000001",
  "title": "고객 회의 음성 메모",
  "snippet": "이번 배포 범위를 먼저 결정하겠습니다.",
  "evidence": {
    "artifact_id": "01985000-0001-7000-8000-000000000002",
    "transcript_artifact_id": "01985000-0002-7000-8000-000000000003",
    "segment_id": "s000001",
    "start_ms": 1240,
    "end_ms": 5870,
    "source_blob_id": "sha256:..."
  }
}
```

원본 audio API는 ObjectId와 ArtifactId를 검증하고 HTTP Range를 지원한다. UI는 evidence의
시간 구간으로 seek하지만 사용자가 앞뒤 문맥을 재생할 수 있다.

## 최소 API 경계

| Method | Path | 목적 |
|---|---|---|
| `POST` | `/uploads` | resumable upload resource 생성 |
| `HEAD` | `/uploads/{upload_id}` | server가 보존한 현재 offset 조회 |
| `PATCH` | `/uploads/{upload_id}` | 검증된 offset부터 chunk append |
| `POST` | `/objects/voice` | 완료된 upload와 metadata로 idempotent object finalize |
| `GET` | `/objects` | cursor 기반 object 목록 |
| `GET` | `/objects/{object_id}` | manifest projection과 processing 상태 |
| `GET` | `/objects/{object_id}/artifacts/{artifact_id}` | 원본/파생 artifact streaming |
| `POST` | `/objects/{object_id}/processing/transcription` | 실패 작업 명시적 재시도 |
| `GET` | `/objects/search?q=...` | segment evidence 검색 |

API는 absolute path를 받지 않는다. upload filename은 저장 경로로 사용하지 않고
display metadata로만 취급한다.

## 기존 코드와 연결점

- `VaultRoot`: containment와 symlink 거부 규칙을 공통 storage root로 일반화한다.
- `MarkdownWriter`: `note.md`와 human-readable derived Markdown에 사용한다.
- C02: note와 transcript Markdown projection의 title/tag/link 추출에 사용한다.
- C03: startup reconciliation, hash no-op와 best-effort projection 정책을 재사용한다.
- `SearchIndex`: connection/lifecycle/error pattern은 유지하고 schema version을 올린다.
- PWA shell/network store: capture와 upload 상태 UI에 사용한다.
- IndexedDB draft pattern: pending capture metadata와 outbox store로 확장한다.
- OPFS: server commit 전 binary payload를 보관한다.
- 기존 document editor: object detail의 note tab에 embedding한다.

## 구현 순서

1. Pure domain: ObjectId, ArtifactId, BlobId, descriptor, manifest와 transcript validation
2. Blob storage contract: resumable staging, streaming hash/size, content-addressed publish
3. Object storage contract: manifest OCC, atomic publish와 source/blob reconciliation
4. SQLite projection: object/artifact/segment schema와 reconciliation
5. Deterministic fake processing adapter와 end-to-end backend test
6. Resumable upload, Object API와 Range streaming
7. Android PWA capture + OPFS/IndexedDB outbox
8. Desktop object list/detail/search + timed playback
9. 실제 local transcription adapter
10. summary adapter
11. failure injection, restart recovery와 운영 문서

실제 local model은 storage와 retrieval 흐름이 fake adapter로 먼저 통과한 뒤 연결한다.
모델 설치·GPU 문제 때문에 object core 검증이 막히는 것을 피하기 위해서다.

## 완료 조건

- network를 끊고 녹음한 뒤 다시 연결해 동일 object가 한 번만 생성된다.
- upload 중 backend가 종료되어도 부분 object가 목록과 검색에 노출되지 않는다.
- publish 이후 transcription이 실패해도 원본을 재생하고 재시도할 수 있다.
- `object.json`, note와 original blob만 복구한 상태에서 DB와 derived job을 재구성할 수 있다.
- transcript 검색 결과에서 정확한 구간을 재생할 수 있다.
- 원본 BlobId와 evidence source BlobId가 일치한다.
- 기존 Markdown CRUD, tree, editor와 search 회귀 테스트가 통과한다.
- SQLite DB를 삭제하고 rebuild해 같은 object/segment 검색 결과를 얻는다.

## 중단 조건

다음 중 하나가 발생하면 코어 교체로 진행하지 않고 설계를 수정한다.

- PWA capture가 지원 대상 Android browser에서 반복적으로 원본을 유실한다.
- object publish가 crash 이후 source/manifest 불일치를 안전하게 복구하지 못한다.
- object bundle과 blob store를 DB 없이 scan해 identity와 provenance를 복원할 수 없다.
- segment evidence가 원본 audio 위치와 안정적으로 연결되지 않는다.
- 기존 기능과의 결합 때문에 독립적인 object test가 불가능하다.

## 운영 고려사항

- object bundle과 original/accepted blob은 검색 DB보다 우선적으로 backup한다.
- free disk threshold 아래에서는 녹음 시작과 upload를 거부하고 명확한 오류를 보여준다.
- upload/object staging, processing queue depth, retry count, orphan blob과 index drift를
  metric/log로 남긴다.
- antivirus 또는 외부 scanner가 필요한 배포에서는 publish 전 quarantine adapter를 추가한다.
- range response, upload와 worker concurrency에 별도 limit을 둔다.
- local worker가 없는 환경에서도 capture, object 조회와 원본 재생은 동작해야 한다.
