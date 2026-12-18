# Knowledge Object 전환 분석

- 상태: 2026-07-28 전환 분석 기록
- 현재 제품 및 Local-first 설계 기준: [아키텍처](architecture.md) · [로드맵](roadmap.md)
- 작성일: 2026-07-28
- 범위: 현재 구현 분석, 충돌 전제 식별, 재사용 분류, 전환 방식 결정

## 결론

KnowledgeOS는 새 애플리케이션으로 다시 만들지 않는다. 현재 저장소와 실행 환경을 유지한
채, Knowledge Object 수직 기능을 격리된 모듈로 검증한 뒤 기존 Markdown 중심 코어를
점진적으로 교체한다.

선택지는 **C의 검증 안전성**과 **B의 장기 구조**를 결합한 `C → B` 방식이다.

```text
현재 Markdown 기능 유지
  → 같은 저장소에 Voice Object 수직 기능 격리
  → 파일·객체 공통 storage contract 추출
  → 검증 gate 통과
  → 기존 Markdown을 compatibility adapter로 편입
  → path 중심 코어를 object identity 중심 코어로 교체
```

별도 저장소나 두 번째 완성 앱은 만들지 않는다. 프로토타입은 나중에 버릴 임시 앱이 아니라
새 코어의 첫 번째 수직 기능이다. 단, 전사 엔진 mock, 임시 UI와 같이 검증만을 위한 코드는
경계를 명확히 하고 교체 가능하게 둔다.

## 전환 전 복구 지점

대규모 구조 변경 전에 다음 복구 지점을 만들었다.

- 기준 commit: `2465395` (`Refactor tree view orchestration`)
- 원격 annotated tag: `backup/pre-knowledge-object-pivot-20260728`
- 로컬 backup:
  `/data/Ai-Workspace/KnowledgeOS-backups/2026-07-28-pre-knowledge-object-pivot/`
- `repository.bundle`: Git 전체 이력, bundle 검증 완료
- `working-tree-source.tar.gz`: 미커밋 사용자 작업을 포함한 source snapshot
- bundle SHA-256:
  `57dbc66defcae493541744f8a80f6fb04e6754eb1164b6137abe2ac7b3e34304`
- source archive SHA-256:
  `e94d891d005ca849008ee30a295a93aea10fe526d53e4bd4965b2e842a4d7560`

Backup은 현재 worktree를 stash, reset 또는 clean하지 않고 생성했다.

## 현재 구조

### 영속 데이터

현재 원본은 단일 활성 Vault 아래의 `*.md` 파일이다.

```text
knowledge/**/*.md              # 유일한 원본
.knowledgeos/index.sqlite      # 재생성 가능한 검색 projection
브라우저 IndexedDB drafts       # 저장 전 Markdown 복구본
```

`VaultRoot`는 root를 startup에 canonicalize하고 descendant symlink를 거부한다.
`MarkdownReader`는 UTF-8, 파일 크기, regular file 여부와 읽기 중 변경을 검증한다.
`MarkdownWriter`는 배타 생성, hash 기반 optimistic concurrency와 같은 filesystem의
temporary file rename을 사용한다.

### 도메인 모델

현재 중심 타입은 다음과 같다.

- `MarkdownPath`: 소문자 `.md`로 끝나는 경로가 곧 문서 식별자다.
- `MarkdownDocument`: path, UTF-8 content, hash, size, modified time을 가진다.
- `MarkdownProjection`: Markdown에서 title, body, tags, links를 파생한다.
- `SearchResult`: Markdown path를 결과 identity로 반환한다.
- `TreeEntry`: 디렉터리와 Markdown 문서만 표현한다.

즉 논리적 identity, 물리적 path, 콘텐츠 형식이 하나의 `MarkdownPath`에 결합되어 있다.

### 인덱싱

C02 parser는 Markdown 원본을 tolerant projection으로 변환한다. C03 synchronizer는
startup 전체 reconciliation과 create/update 직후 incremental upsert를 수행한다.
SQLite schema는 `documents.path`를 primary key로 사용하며 FTS row도 path로 연결한다.

이 구조의 중요한 장점은 원본 쓰기와 projection 실패를 분리한 것이다. 검색 index가
실패해도 원본 쓰기는 유지되고, 다음 reconciliation에서 drift를 복구한다.

### API와 UI

- API는 Markdown read/create/update와 Markdown-only lazy tree/search를 제공한다.
- Vue PWA는 responsive shell, lazy tree, CodeMirror 편집, preview, 검색과 IndexedDB
  draft 복구를 제공한다.
- route와 store의 active identity도 Markdown path다.
- 운영 Compose는 frontend와 backend를 분리하고 Vault와 state를 별도 mount한다.

## Knowledge Object와 충돌하는 기존 전제

| 기존 전제 | 충돌 | 전환 방향 |
|---|---|---|
| Markdown만 원본이다 | object manifest와 원본 media의 권위 상태를 표현할 수 없다 | portable object bundle을 원본 단위로 추가 |
| path가 문서 identity다 | rename과 move가 identity를 바꾸며 offline merge가 어렵다 | immutable `ObjectId`와 path locator 분리 |
| 모든 파일은 UTF-8, 최대 5 MiB다 | audio, image, video는 binary이며 크기와 streaming 요구가 다르다 | metadata와 blob I/O policy 분리 |
| tree는 directory와 `.md`만 노출한다 | object와 asset, derived artifact를 표현하지 못한다 | logical object browser와 raw file browser 분리 |
| FTS row는 한 Markdown path다 | transcript의 시간 구간과 여러 artifact를 검색할 수 없다 | object/asset/segment projection으로 확장 |
| writer는 단일 파일 transaction이다 | object 생성은 manifest, note, media를 함께 commit해야 한다 | staging directory 후 atomic publish |
| draft key는 Markdown path다 | object 이동 후 draft 연결이 끊긴다 | `object_id + role` 기반 key로 이동 |
| AI는 Vault 파일을 직접 읽고 쓴다 | media 전송 정책, 승인, provenance를 우회할 수 있다 | local direct access와 remote governed access 분리 |
| 모든 파생 데이터가 SQLite다 | transcript 같은 portable 파생 산출물의 재처리·검토가 어렵다 | derived file과 DB projection의 두 계층 사용 |

## 재사용 분류

### 그대로 유지

| 자산 | 이유 |
|---|---|
| Rust + Axum + Tokio + Serde + tracing | storage/API runtime 요구에 적합 |
| 단일 활성 root와 state root 분리 | 원본과 재생성 가능한 상태의 수명 분리에 유효 |
| Vue 3 + TypeScript + Pinia + PWA shell | Android capture와 desktop 관리 UI 기반으로 재사용 |
| CodeMirror Markdown editor/preview | `note.md`와 사용자 수정 가능한 파생 문서 편집에 필요 |
| network/layout/PWA 상태 관리 | 객체 모델과 독립적인 UI 기반 |
| strict test, Clippy, production Compose | 품질·운영 gate로 유지 |
| 원본 성공 후 projection best-effort 정책 | object pipeline에도 동일한 장애 격리가 필요 |

### 일반화해서 재사용

| 자산 | 필요한 변경 |
|---|---|
| `CanonicalPath`와 `VaultRoot` | Markdown 전용 이름을 제거하고 object/asset 경로 정책 추가 |
| `MarkdownReader`/`MarkdownWriter` | text artifact adapter로 유지하고 공통 atomic storage primitive 추출 |
| C02 parser | `note.md`, legacy Markdown, Markdown derived view projection에 사용 |
| C03 reconciliation | 알고리즘과 lifecycle을 재사용하되 path-only schema는 교체 |
| SQLite FTS5 | object, artifact, transcript segment schema와 provenance column 추가 |
| lazy tree | raw file tree가 아니라 object listing/query adapter로 확장 |
| search API/UI | 결과를 `EvidenceRef`로 확장하고 Markdown 결과 compatibility 유지 |
| IndexedDB draft repository | capture metadata/outbox에 재사용하고 binary payload는 OPFS로 분리 |
| hash/OCC 패턴 | object manifest revision과 artifact hash에 적용 |

### 폐기 또는 compatibility 경계로 축소

| 대상 | 처리 |
|---|---|
| `MarkdownPath`가 시스템 전체 identity라는 전제 | legacy Markdown adapter 내부로 제한 |
| `documents.path PRIMARY KEY` schema | 새 object projection schema 도입 후 rebuild |
| `.md`만 보이는 트리가 유일한 탐색 UI라는 전제 | raw/legacy 보기로 축소 |
| 모든 첨부파일을 `_attachments`에 두는 정책 | legacy Markdown에만 유지 |
| 원격 AI가 Vault 전체를 직접 읽는 운영 모델 | local trusted agent 외에는 폐기 |
| 두 앱을 장기간 병행하는 별도 프로토타입 | 만들지 않음 |

폐기 대상은 즉시 삭제하지 않는다. 새 경로가 기능·데이터 복구 gate를 통과한 후 참조를
제거하고 별도 commit으로 삭제한다.

## 선택지 비교

| 기준 | A 기존 구조 확장 | B 코어 즉시 교체 | C 별도 프로토타입 | 선택한 C → B |
|---|---:|---:|---:|---:|
| 기존 기능 보존 | 높음 | 낮음 | 매우 높음 | 높음 |
| 장기 모델 적합성 | 낮음 | 매우 높음 | 검증 전 불명 | 매우 높음 |
| 중복 코드 위험 | 낮음 | 중간 | 높음 | 낮음 |
| 초기 변경 위험 | 낮음 | 매우 높음 | 낮음 | 낮음 |
| 실제 migration 검증 | 낮음 | 늦음 | 낮음 | 높음 |
| 불필요 코드 폐기 가능성 | 낮음 | 높음 | 중간 | 높음 |

### A를 최종안으로 선택하지 않는 이유

Markdown 문서에 media metadata를 계속 부착하면 path identity와 단일 파일 transaction
전제가 코어에 남는다. 초기 개발은 빠르지만 transcription segment, provenance,
offline object identity를 추가할수록 예외 규칙이 누적된다.

### B를 즉시 수행하지 않는 이유

현재 editor, tree, search와 사용자 작성 중인 기능까지 동시에 흔들린다. 아직 음성 capture,
원본 저장, transcription retrieval 흐름이 제품 가치로 검증되지 않았으므로 교체 범위가
과도하다.

### 독립적인 C를 유지하지 않는 이유

두 번째 앱과 저장소를 만들면 UI, 인증, 배포, path policy와 테스트가 복제된다. 검증이
성공해도 다시 통합해야 하므로 일회용 비용이 커진다.

### 선택한 방식

같은 backend와 frontend 안에 기능 경계를 둔다.

```text
backend
├── legacy_markdown        # 현재 기능, compatibility adapter
├── object_core            # 신규 domain/application contract
├── object_storage         # bundle persistence adapter
└── processing             # transcription/summary port와 job orchestration

frontend
├── legacy_document        # 현재 editor/tree/search flow
└── knowledge_objects      # capture/object/detail/evidence feature
```

초기에는 기존 route와 API를 유지하고 신규 API는 `/objects` 아래에 둔다. 검증 후 route와
화면의 기본 진입점을 object 중심으로 전환한다.

## 유지할 제품 경계

- Markdown import/export와 직접 편집은 계속 지원한다.
- 새 multimodal object는 작은 object bundle과 immutable content-addressed blob store로
  구성한다.
- SQLite는 계속 삭제 후 재생성 가능해야 한다.
- 원본 media, 사용자 note와 identity/provenance manifest는 재생성 불가능한 원본이다.
- transcript, OCR, summary, embedding, keyframe과 검색 row는 파생 데이터다.
- local trusted agent는 filesystem을 사용할 수 있다.
- remote ChatGPT/API/Agent 접근은 추후 governed adapter와 명시적 전송 정책으로 제공한다.
- Android, Windows, Linux가 공식 지원 대상이다. iOS는 범위 밖이다.

## 지금 하지 않는 작업

- 기존 Markdown 문서의 일괄 object bundle 변환
- video, PDF, OCR와 object graph 구현
- artifact의 논리적 다대다 관계와 사용자-facing deduplication
- cloud AI provider 직접 통합
- 외부 공개 API와 MCP 권한 시스템
- 장치 간 완전한 양방향 동기화
- 기존 코드 삭제 또는 대규모 package 이동

## 다음 gate

다음 단계에서는 음성 하나에 대해서만 `capture → durable object publish → transcription
projection → search → timed evidence` 흐름을 설계한다. 이 설계가 manifest의 권위 범위,
ObjectId, 원본/파생 경계와 failure recovery를 검증할 수 있어야 코어 교체를 시작한다.
