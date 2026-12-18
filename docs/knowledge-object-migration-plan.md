# Knowledge Object 점진 전환 계획

- 상태: Object 전환 상세 계획 및 기존 의사결정 기록
- 현재 개발 단계: [Local-first 로드맵](roadmap.md) · [동기화 계약](data-model.md)
- 작성일: 2026-07-28
- 전략: 같은 저장소 안의 격리된 수직 프로토타입에서 점진적 코어 교체

## 결론

기존 기능을 유지한 상태에서 object 기능을 추가하고, 검증된 공통 부분만 코어로
승격한다. 기존 Markdown 문서는 자동 변환하지 않는다. 사용자가 명시적으로 전환하거나
multimodal artifact가 추가되는 시점에만 object bundle을 만든다.

```text
Phase 0  복구 지점과 결정 문서
Phase 1  object domain/storage seam
Phase 2  Voice Object 수직 기능
Phase 2A Ink Object와 architecture review 수직 기능
Phase 3  제품·복구 gate
Phase 4  unified read/search
Phase 5  object 중심 기본 UX
Phase 6  선택적 legacy materialization
Phase 7  검증된 폐기 대상 제거
```

각 phase는 독립적으로 배포·rollback할 수 있어야 하며, 다음 phase를 이유로 이전 phase의
복구 조건을 생략하지 않는다.

## 호환 모델

초기 통합 모델은 identity 종류를 숨기지 않는다.

```text
KnowledgeEntryRef
├── LegacyMarkdownRef { path }
└── KnowledgeObjectRef { object_id }
```

- legacy Markdown의 identity는 현재와 같이 path다.
- object identity는 immutable UUIDv7이다.
- legacy path에서 deterministic UUID를 만들어 영구 identity처럼 보이게 하지 않는다.
  rename 시 의미가 바뀌기 때문이다.
- unified search와 UI는 entry kind를 함께 반환하고 적절한 상세 화면으로 route한다.
- legacy Markdown을 materialize할 때 새 ObjectId를 한 번 생성하고 이후 path와 분리한다.

## Phase 0 — 복구 지점과 결정

### 작업

- remote annotated backup tag 생성
- full Git bundle과 미커밋 worktree source archive 생성
- 현재 domain/storage 충돌 분석
- Voice Object prototype 경계 작성
- ADR에 source of truth와 전환 전략 기록

### 완료 조건

- bundle에서 전체 Git history를 복구할 수 있다.
- 미커밋 사용자 파일이 source archive에 포함된다.
- 보호 파일이 어떤 전환 commit에도 포함되지 않는다.
- 구현 전제와 폐기 후보가 문서에 명시된다.

### rollback

코드 변경이 없으므로 새 문서 commit만 revert할 수 있다. 기존 worktree에는 영향을 주지
않는다.

## Phase 1 — Object domain과 storage seam

### 작업

- `ObjectId`, `ArtifactId`, `BlobId`, `BlobDescriptor`, `ObjectManifest`, `Artifact`,
  `Derivation` pure domain 타입
- strict JSON schema parsing과 version validation
- generic relative artifact path와 object locator policy
- streaming hash/size validator와 content-addressed blob resolver
- blob staging/publish와 object staging/publish의 순서 보장
- manifest base hash compare-and-swap
- startup staging cleanup과 source reconciliation contract

### 유지할 경계

- 기존 `MarkdownPath`, API와 DB schema를 변경하지 않는다.
- 기존 `SearchIndex`와 별도로 `object-index.sqlite`를 연다.
- 신규 object module은 기존 Markdown API를 import하지 않는다.
- 공통화는 실제 중복이 확인된 path/hash/atomic primitive만 수행한다.

### 완료 조건

- DB 없이 manifest가 참조하는 original blob을 찾아 hash/size를 검증할 수 있다.
- publish failure injection에서 partial object가 노출되지 않는다.
- duplicate ObjectId와 idempotent retry가 구분된다.
- 기존 backend 전체 test가 그대로 통과한다.

### rollback

- object API를 route에 연결하지 않은 상태에서는 신규 module을 제거할 수 있다.
- `knowledge/objects`에 생성된 test fixture만 명시적으로 분리한다.
- legacy data와 기존 SQLite는 변경하지 않는다.

## Phase 2 — Voice Object 수직 기능

### 작업

- resumable upload resource와 `/objects/voice` finalize/query API
- fake transcription/summary adapter
- transcript segment projection과 evidence search
- Range 기반 original audio delivery
- Android OPFS payload와 IndexedDB metadata 기반 pending upload queue
- desktop list/detail/timed playback
- 실제 local transcription adapter

### 완료 조건

[Voice Knowledge Object 최소 수직 프로토타입](voice-knowledge-object-prototype-plan.md)의
완료 조건을 모두 만족해야 한다.

### rollback

- object feature flag와 route를 비활성화한다.
- 원본 object bundle은 삭제하지 않는다.
- `object-index.sqlite`와 job state만 재생성하거나 제거한다.
- 이전 frontend asset으로 배포해도 legacy Markdown 기능은 계속 동작해야 한다.

## Phase 2A — Ink Object와 architecture review 수직 기능

Voice Object의 identity, blob publish, optional audio와 timed evidence를 재사용하되 Ink를
Voice manifest의 extension으로 억지로 넣지 않는다. `InkNote`, original stroke artifact와
spatial evidence를 명시적인 domain contract로 추가한다.

### 작업

- KnowledgeOS-owned versioned Ink document schema와 fixture
- Voice invariant를 유지하는 manifest enum generalization
- `ArtifactRegion` spatial evidence와 original revision binding
- Jetpack Ink stable API 기반 native Android capture
- app-private offline commit, resumable upload와 idempotent Ink Object finalize
- deterministic preview/region render와 local OCR/diagram projection
- optional audio capture timeline alignment
- evidence-bearing architecture review와 ADR/task proposal accept flow

상세 순서와 gate는
[Ink Knowledge Object 최소 수직 프로토타입](ink-knowledge-object-prototype-plan.md)을 따른다.

### 완료 조건

- native process kill과 offline 이후에도 동일 original ink를 복원·publish할 수 있다.
- spatial evidence가 정확한 original ArtifactId와 region으로 이동한다.
- derived projection을 삭제하고 source에서 rebuild할 수 있다.
- accepted ADR/task에서 input region, optional audio range, model과 policy decision을
  역추적할 수 있다.
- Voice Object와 legacy Markdown 회귀 test가 통과한다.

### rollback

- Android capture entry와 Ink route를 feature flag로 비활성화한다.
- 이미 publish한 original ink/audio object는 삭제하지 않는다.
- render/OCR/diagram cache와 projection만 재생성하거나 제거한다.
- `VoiceNote`와 기존 `EvidenceLocation` variant의 serialized contract는 유지한다.

## Phase 3 — 제품·복구 gate

코어 교체는 구현 완료가 아니라 다음 증거를 통과한 뒤 결정한다.

### 제품 gate

- Android에서 capture 성공률과 원본 유실률을 측정할 수 있다.
- desktop 검색 결과에서 transcript와 원본 구간을 함께 확인할 수 있다.
- 사용자가 object와 일반 Markdown의 차이를 이해할 수 있다.
- architecture sketch의 region evidence에서 AI 답변과 accepted ADR/task를 역추적할 수 있다.
- 일반 필기 기능이 아니라 근거 기반 검토 workflow에 반복 사용 가치가 있음을 확인한다.

### 데이터 gate

- object bundle backup/restore drill을 통과한다.
- SQLite와 derived directory를 삭제한 뒤 search projection을 재생성한다.
- 원본 hash, transcript provenance와 evidence가 일관된다.

### 운영 gate

- worker 없이도 capture, 조회와 원본 재생이 가능하다.
- processing retry와 queue backlog를 관찰할 수 있다.
- disk pressure, oversized upload와 interrupted upload가 원본 손상 없이 실패한다.

### 결정

- 모든 핵심 gate 통과: Phase 4로 진행
- 제품 가설은 통과했지만 storage 문제가 있음: Phase 1/2 구조 수정
- capture/evidence 가치가 확인되지 않음: object 기능을 experimental로 유지하고 코어 교체 중단

## Phase 4 — Unified read와 search

### 작업

- `KnowledgeEntryRef` 기반 query application service
- legacy Markdown 검색 결과와 object evidence 결과 병합
- cursor/rank 안정성 contract
- object note 편집에 기존 Markdown editor와 OCC 재사용
- tree와 object browser 사이의 navigation contract

### API 호환

- `/files`, `/tree`, 기존 `/search`는 유지한다.
- 신규 unified API는 기존 응답을 몰래 변경하지 않고 versioned route로 추가한다.
- frontend 기본 검색을 전환하기 전에 dual-read comparison을 수행한다.
- 같은 query의 legacy 결과 누락률과 object result 중복을 계측한다.

### 인덱스 전환

프로토타입의 `object-index.sqlite`는 기존 `index.sqlite`와 분리한다. unified query가
안정화된 뒤 다음 둘을 benchmark해 결정한다.

1. 두 DB를 유지하고 application에서 결과 병합
2. schema version을 올린 하나의 DB로 rebuild

DB는 모두 cache이므로 in-place data migration보다 source rebuild를 우선한다.

### rollback

unified route와 UI entry point만 이전 버전으로 되돌린다. 양쪽 source data와 기존 검색
DB는 유지된다.

## Phase 5 — Object 중심 기본 UX

### 작업

- 홈을 파일 트리에서 inbox/recent object 중심으로 전환
- object detail에 note, transcript, summary와 original media tab 제공
- raw/legacy Markdown tree는 보조 navigation으로 유지
- 검색 결과를 object evidence 중심으로 표시
- 사용자 작성과 AI 파생 artifact를 시각적으로 구분

### 완료 조건

- 새 음성 기록은 파일명을 직접 입력하지 않아도 생성된다.
- object 이동이나 title 변경 뒤에도 URL, draft와 evidence identity가 유지된다.
- legacy Markdown open/edit/create 기능의 회귀가 없다.

### rollback

기본 route만 legacy workspace로 되돌린다. object API와 data는 손상 없이 유지한다.

## Phase 6 — 선택적 Legacy Markdown materialization

### 원칙

기존 `*.md`는 계속 직접 읽고 쓸 수 있다. 일괄 강제 migration은 하지 않는다.

Materialization trigger 후보:

- 사용자가 “Knowledge Object로 전환”을 선택
- audio/image 같은 owned original artifact를 추가
- immutable identity 또는 provenance가 필요한 workflow 시작

### 변환 흐름

```text
legacy/path/note.md
  → 새 UUIDv7 할당
  → object staging
  → note.md byte-for-byte copy
  → manifest에 legacy origin path/hash 기록
  → object atomic publish
  → 결과 검증
  → 원본 처리 선택
```

기존 원본 처리는 사용자 정책에 따라 다음 중 하나로 결정한다.

- `copy`: legacy file 유지, object note와 별도 파일로 취급
- `move`: object publish 검증 뒤 legacy file을 trash로 이동
- `reference`: prototype에서는 지원하지 않음

초기 기본값은 `copy`다. 데이터 손실 위험이 가장 낮지만 이후 두 파일의 divergence를
사용자에게 명확히 표시해야 한다.

### rollback

copy mode는 object bundle만 격리하면 된다. move mode는 legacy trash와 manifest의 origin
record를 이용해 원래 path를 복구한다.

## Phase 7 — 폐기 대상 제거

다음 조건을 모두 만족한 코드만 제거한다.

- replacement가 production에서 최소 한 release cycle 동작했다.
- source restore와 rollback drill을 통과했다.
- reference search로 runtime caller가 없음을 확인했다.
- 문서와 test가 replacement contract를 가리킨다.
- 삭제 commit은 migration이나 기능 commit과 분리한다.

### 우선 폐기 후보

- 시스템 전체에서 path를 identity로 가정하는 helper
- object까지 `.md`로 제한하는 generic tree/search contract
- 통합 뒤 사용되지 않는 prototype UI adapter
- 실제 local worker가 대체한 deterministic runtime fake
- unified schema를 선택한 경우 이전 object-only query adapter

Deterministic fake 자체는 unit test fixture로 남길 수 있다. 운영 runtime wiring만 제거한다.

## 문서 migration

| 문서 | 갱신 시점 | 처리 |
|---|---|---|
| `architecture.md` | Phase 1 시작 | legacy/current와 target architecture를 구분 |
| `data-model.md` | manifest schema 확정 | portable object bundle 추가 |
| `api.md` | object API 구현 | `/objects` contract 추가 |
| `directory-structure.md` | object publish 구현 | `objects/` 원본/파생 경계 추가 |
| `docker.md` | local worker 연결 | worker resource/volume/health 추가 |
| `roadmap.md` | ADR 승인 직후 | object 전환 milestone 반영 |
| C02/C03 계획 | 변경하지 않음 | 완료 당시 기록으로 보존하고 재사용 범위만 새 문서에 기록 |

과거 완료 문서를 새 방향에 맞게 소급 수정하지 않는다. 현재 architecture 문서는
명시적으로 legacy baseline 또는 superseded 상태를 표시한다.

## Branch와 commit 원칙

- backup tag 이후 분석 문서, domain, storage, API, UI를 분리 commit한다.
- 사용자 작성 중인 파일은 stage하지 않는다.
- bulk `git add .`를 사용하지 않고 명시적 path만 stage한다.
- schema 변경과 source data migration을 같은 commit에 넣지 않는다.
- 삭제는 replacement 검증 뒤 별도 commit으로 수행한다.
- remote push 전에 protected file과 secret 포함 여부를 다시 확인한다.

## 관찰 지표

- capture 시작/완료/로컬 보존/서버 commit 수
- idempotent retry와 conflict 수
- upload/object staging cleanup과 orphan blob 수
- transcription queue depth, 처리 시간, retry/실패율
- startup reconciliation inserted/updated/deleted/skipped 수
- search result에서 evidence 재생 성공률
- legacy/object unified search 누락과 duplicate 수
- object source/blob/derived/state storage 사용량

개인정보가 포함될 수 있으므로 title, transcript text, filename과 raw query는 기본 log에
기록하지 않는다.

## 최종 rollback 기준

전환 도중에도 다음 데이터만 있으면 복구할 수 있어야 한다.

```text
legacy Markdown files
+ object.json
+ note.md
+ blobs/**
```

`state/derived/**`, `index.sqlite`, `object-index.sqlite`, job table과 frontend cache가
모두 없어도 원본 조회와 projection rebuild가 가능해야 한다. 이 조건을 깨는 기능은 다음
phase로 승격하지 않는다.
