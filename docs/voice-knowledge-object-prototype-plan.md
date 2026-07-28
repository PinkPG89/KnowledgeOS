# Voice Knowledge Object 최소 수직 프로토타입

- 상태: Proposed
- 작성일: 2026-07-28
- 선행 문서: [Knowledge Object 전환 분석](knowledge-object-transition-analysis.md)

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
- 여러 장치 간 양방향 object sync
- media deduplication과 다대다 소유
- cloud transcription/summary provider
- remote ChatGPT, MCP와 공개 공유
- 대용량 resumable chunk upload
- 기존 Markdown의 일괄 bundle 변환

## Object identity

`ObjectId`와 `ArtifactId`는 lowercase canonical UUIDv7을 사용한다.

### 선택 이유

- path, title과 장치에 독립적이다.
- Android offline에서도 중앙 sequence 없이 생성할 수 있다.
- timestamp 정렬 특성이 있어 capture 순서 조회에 유리하다.
- UUID 표준 표현을 사용해 언어와 DB 간 호환성이 높다.

UUID timestamp는 표시용 작성 시각의 권위값이 아니다. 장치 clock skew가 있을 수 있으므로
manifest에 `captured_at`, backend의 `received_at`을 별도 기록하고 정렬 tie-breaker에
ObjectId를 사용한다.

## 물리 저장 구조

프로토타입 object는 현재 활성 knowledge root 아래에 둔다.

```text
knowledge/
├── objects/
│   └── 2026/
│       └── 07/
│           └── 01985000-0000-7000-8000-000000000001/
│               ├── object.json
│               ├── note.md
│               ├── originals/
│               │   └── audio/
│               │       └── 01985000-0001-7000-8000-000000000002.webm
│               └── derived/
│                   ├── transcript/
│                   │   ├── transcript.json
│                   │   └── transcript.md
│                   └── summary/
│                       └── summary.md
├── inbox/
└── projects/
```

- `objects/{yyyy}/{mm}/{object_id}`는 기본 locator이며 identity가 아니다.
- object directory는 filesystem, backup과 local agent에 공개한다.
- 일반 UI는 내부 파일 트리가 아니라 title과 object type을 보여준다.
- `originals/`는 사용자 원본이며 자동 처리기가 덮어쓰거나 삭제하지 않는다.
- `derived/`는 전부 삭제 후 다시 생성할 수 있다.
- 원본 codec은 보존한다. transcription에 정규화가 필요하면 변환본을 `derived/`에 만든다.

프로토타입에서는 하나의 asset이 하나의 object에만 소유된다. 다른 object는 asset을
복제하거나 공유하지 않고 원래 object와 artifact ID를 참조한다. content-addressed blob
store와 다대다 관계는 중복 비용이 실제 문제로 확인된 뒤 검토한다.

## 권위 데이터 경계

| 데이터 | 분류 | 복구 방법 |
|---|---|---|
| `object.json`의 ID, type, artifact membership | 영속 원본 | backup/version history |
| `note.md` | 사용자 원본 | backup/version history |
| `originals/**` | 사용자 원본, immutable | backup/version history |
| title과 사용자 tag | manifest 원본 | backup/version history |
| transcript JSON/Markdown | 파생 데이터 | 원본 audio에서 재생성 |
| summary | 파생 데이터 | transcript/audio에서 재생성 |
| generator와 input provenance | manifest의 영속 감사 정보 | backup/version history |
| SQLite object/segment/search row | 재생성 가능한 projection | bundle scan/reconcile |
| job queue와 lease | 운영 상태 | manifest와 artifact 상태에서 재계획 |

`object.json` 전체를 cache로 보면 identity, artifact membership, 사용자 metadata와
provenance를 원본만으로 정확히 복원할 수 없다. 따라서 manifest는 portable source of
truth의 일부다. 다만 `indexed_at`, FTS rank, worker lease 같은 운영 상태는 넣지 않는다.

## Manifest contract

초기 schema는 확장 가능하지만 모호한 임의 field를 허용하지 않는다.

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
      "path": "originals/audio/01985000-0001-7000-8000-000000000002.webm",
      "media_type": "audio/webm",
      "size_bytes": 4821901,
      "content_hash": "sha256:...",
      "created_at": "2026-07-28T12:00:03.000+09:00"
    },
    {
      "artifact_id": "01985000-0002-7000-8000-000000000003",
      "role": "transcript",
      "source_kind": "derived",
      "path": "derived/transcript/transcript.json",
      "media_type": "application/json",
      "size_bytes": 18240,
      "content_hash": "sha256:...",
      "created_at": "2026-07-28T12:02:15.000+09:00",
      "derivation": {
        "input_artifact_ids": [
          "01985000-0001-7000-8000-000000000002"
        ],
        "generator": {
          "kind": "local_model",
          "name": "configured-transcriber",
          "version": "runtime-version"
        },
        "parameters_hash": "sha256:..."
      }
    }
  ]
}
```

### Manifest 규칙

- `object_id`는 생성 뒤 변경하지 않는다.
- `revision`은 manifest의 compare-and-swap update마다 증가한다.
- path는 object directory 기준 canonical relative path다.
- original artifact의 `content_hash`는 upload 중 streaming 계산한다.
- derived artifact는 모든 direct input ID와 generator 정보를 기록한다.
- model name/version을 알 수 없으면 빈 문자열로 대체하지 않고 생성 실패로 처리한다.
- 사용자 수정과 AI 생성은 `source_kind`로 구분한다.
- 기존 derived artifact를 재생성하면 덮어써 이력을 잃지 않고 새 ArtifactId를 만든다.
- active artifact 선택은 role별 latest pointer가 아니라 명시적인 manifest membership/state로
  결정한다. 상세 형태는 구현 전 schema test에서 고정한다.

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

단일 파일 writer를 그대로 object transaction으로 확장하지 않는다. 신규 object는 다음
단계로 publish한다.

```text
1. destination parent 아래에 backend 전용 staging directory 생성
2. streamed audio 쓰기 + size/hash 검증 + fsync
3. 초기 note와 manifest 쓰기 + fsync
4. destination parent 검증
5. staging directory를 object destination으로 atomic rename
6. parent directory fsync
7. projection upsert와 processing job enqueue
```

Staging은 반드시 destination과 같은 filesystem에 있어야 한다. 운영에서 state root와
knowledge root는 서로 다른 volume일 수 있으므로 state root에서 destination으로 rename하지
않는다. 임시 이름은 검증된 destination parent 아래에 backend가 생성하며 사용자 입력을
포함하지 않는다. 일반 tree와 object scan은 이 예약된 임시 이름을 노출하지 않는다.

destination이 이미 있으면 같은 `Idempotency-Key`, ObjectId와 audio hash인 경우 기존
object를 반환한다. 하나라도 다르면 conflict로 처리한다. 실패한 staging directory는
startup cleanup 대상이며 publish된 original은 processing 실패 때문에 rollback하지 않는다.

Object 수정은 전체 directory rename이 아니라 artifact를 staging한 뒤 manifest를
`revision` compare-and-swap으로 atomic replace한다. manifest가 참조하기 전의 derived
orphan은 cleanup할 수 있지만 original orphan은 자동 삭제하지 않는다.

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

- 녹음 종료 직후 Blob과 capture metadata를 IndexedDB에 먼저 transaction으로 저장한다.
- ObjectId, ArtifactId와 `Idempotency-Key`는 client에서 한 번 생성하고 재시도 때 유지한다.
- online event만 믿지 않고 사용자의 수동 재시도와 exponential backoff를 함께 제공한다.
- backend commit 응답을 받은 뒤에만 pending Blob을 삭제한다.
- prototype limit은 기본 30분 또는 50 MiB 중 먼저 도달한 값으로 둔다.
- 지원 MIME은 runtime의 `MediaRecorder.isTypeSupported`로 선택하고 실제 MIME과 확장자를
  함께 저장한다.
- microphone permission을 받기 전 object를 만들지 않는다.

IndexedDB는 완전한 장치 동기화 계층이 아니다. prototype에서는 capture 유실 방지와
재전송까지만 책임진다.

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
- worker 출력은 staging에서 schema validation 후에만 `derived/`로 publish한다.
- job lease, retry count와 last error는 SQLite 운영 table에 둔다.
- manifest와 artifact scan만으로 미완료 job을 다시 계획할 수 있어야 한다.
- retry는 같은 derived ArtifactId를 재사용하지 않는다.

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
├── content_hash
└── relative_path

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
    "source_hash": "sha256:..."
  }
}
```

원본 audio API는 ObjectId와 ArtifactId를 검증하고 HTTP Range를 지원한다. UI는 evidence의
시간 구간으로 seek하지만 사용자가 앞뒤 문맥을 재생할 수 있다.

## 최소 API 경계

| Method | Path | 목적 |
|---|---|---|
| `POST` | `/objects/voice` | metadata + audio로 idempotent object 생성 |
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
- IndexedDB draft pattern: pending media 전용 database/store로 확장한다.
- 기존 document editor: object detail의 note tab에 embedding한다.

## 구현 순서

1. Pure domain: ObjectId, ArtifactId, manifest와 transcript validation
2. Filesystem contract: staging, original streaming write, atomic publish, recovery scan
3. SQLite projection: object/artifact/segment schema와 reconciliation
4. Deterministic fake processing adapter와 end-to-end backend test
5. Object API와 Range streaming
6. Android PWA capture + IndexedDB pending queue
7. Desktop object list/detail/search + timed playback
8. 실제 local transcription adapter
9. summary adapter
10. failure injection, restart recovery와 운영 문서

실제 local model은 storage와 retrieval 흐름이 fake adapter로 먼저 통과한 뒤 연결한다.
모델 설치·GPU 문제 때문에 object core 검증이 막히는 것을 피하기 위해서다.

## 완료 조건

- network를 끊고 녹음한 뒤 다시 연결해 동일 object가 한 번만 생성된다.
- upload 중 backend가 종료되어도 부분 object가 목록과 검색에 노출되지 않는다.
- publish 이후 transcription이 실패해도 원본을 재생하고 재시도할 수 있다.
- `object.json`, original과 note만 복구한 상태에서 DB와 derived job을 재구성할 수 있다.
- transcript 검색 결과에서 정확한 구간을 재생할 수 있다.
- 원본 hash와 evidence source hash가 일치한다.
- 기존 Markdown CRUD, tree, editor와 search 회귀 테스트가 통과한다.
- SQLite DB를 삭제하고 rebuild해 같은 object/segment 검색 결과를 얻는다.

## 중단 조건

다음 중 하나가 발생하면 코어 교체로 진행하지 않고 설계를 수정한다.

- PWA capture가 지원 대상 Android browser에서 반복적으로 원본을 유실한다.
- object publish가 crash 이후 source/manifest 불일치를 안전하게 복구하지 못한다.
- object bundle을 DB 없이 scan해 identity와 provenance를 복원할 수 없다.
- segment evidence가 원본 audio 위치와 안정적으로 연결되지 않는다.
- 기존 기능과의 결합 때문에 독립적인 object test가 불가능하다.

## 운영 고려사항

- 원본 audio는 검색 DB보다 우선적으로 backup한다.
- free disk threshold 아래에서는 녹음 시작과 upload를 거부하고 명확한 오류를 보여준다.
- staging, processing queue depth, retry count, orphan artifact와 index drift를 metric/log로 남긴다.
- antivirus 또는 외부 scanner가 필요한 배포에서는 publish 전 quarantine adapter를 추가한다.
- range response, upload와 worker concurrency에 별도 limit을 둔다.
- local worker가 없는 환경에서도 capture, object 조회와 원본 재생은 동작해야 한다.
