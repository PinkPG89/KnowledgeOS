# KnowledgeOS 아키텍처

- 상태: 구현 기준선 및 Local-first 확장 (2026-12-23 아키텍처 진단 반영)
- 갱신: 2026-12-23
- 관련 결정: [ADR-011](decisions.md#adr-011-단일-axum-백엔드와-postgresql을-사용한다), [ADR-012](decisions.md#adr-012-local-first-및-공통-데스크톱-구조)

## 결론

KnowledgeOS는 Markdown 파일과 Knowledge Object의 원본을 보존하며 사람이 기기에서 먼저 기록하고 서버와 동기화하는 개인용 지식창고다. macOS·Windows·Linux 데스크톱은 Rust·egui 앱과 로컬에서 실행하는 KnowledgeOS Rust/Axum 코어를 공유한다. 중앙 서버도 같은 Rust 코어를 사용한다. Galaxy는 Kotlin·Compose·Jetpack Ink의 기기 저장을 유지하며 공통 동기화 계약을 사용한다.

인터넷 또는 중앙 서버와 연결되지 않아도 기기에 저장된 Vault에서 노트 생성·열람·편집·검색·첨부 열람이 가능해야 한다. 독립형 Vault는 서버 계정 없이 사용할 수 있고, 서버 연동 Vault는 연결 복구 후 변경을 동기화한다. 중앙 서버는 서버 연동 Vault의 권한, 확정 revision 및 변경 순서를 관리한다.

이 문서의 Local-first 및 Windows 확장은 설계 단계다. 실제 기능과 검증 상태는 [TODO](../../TODO.md)와 [개발 가이드](../guides/development.md)에서 확인한다.

## 시스템 구성

```mermaid
flowchart TB
    subgraph Desktop["macOS · Windows · Linux"]
        UI["공통 Rust · egui 앱"] --> Local["로컬 KnowledgeOS Rust/Axum"]
        Local --> LV["로컬 Markdown · Object · 첨부"]
        Local --> SQL["SQLite · 검색 · 동기화 상태"]
    end
    subgraph Mobile["Galaxy"]
        Ink["Kotlin · Jetpack Ink"] --> MobileStore["로컬 Ink · 노트 · 동기화 상태"]
    end
    subgraph Browser["React PWA"]
        Web["웹 작업공간"] --> WebStore["IndexedDB · 승인된 오프라인 자료"]
    end
    Local <-->|"인증된 HTTPS 동기화"| Central
    Ink <-->|"인증된 HTTPS 동기화"| Central
    Web <-->|"온라인 API · 후속 오프라인 동기화"| Central
    AI["원격 AI · MCP"] --> Central
    subgraph Server["Self-hosted 중앙 서버"]
        Central["KnowledgeOS Rust/Axum"]
        Central --> SV["Markdown · Object · 첨부 원본"]
        Central --> PG["PostgreSQL · 권한 · revision · 변경 기록"]
        Central --> Index["재생성 가능한 검색 인덱스"]
    end
```

Rust backend는 하나의 코드베이스에서 동일한 domain·application 정책을 구현한다. 로컬과 중앙의 실행 프로세스 및 데이터베이스 연결은 각 실행 위치에 맞게 구성한다. 로컬에서 중앙 서버의 PostgreSQL이나 인증 서비스에 연결할 수 없는 동안에도 저장과 탐색이 동작해야 한다.

## 현재 구현 기준선

| 영역 | 구현 상태 | Local-first 확장 |
| --- | --- | --- |
| Rust/Axum | Markdown CRUD·Tree·Search·링크·첨부·Vault 정리, SQLite FTS5 및 웹 계정 권한 | 같은 API·파일 규칙을 로컬 Vault와 서버 연동 Vault에서 사용 |
| 데스크톱 (macOS·Windows·Linux) | `apps/desktop`의 공통 Rust·egui UI(`app/`), `platform.rs`(OS별 데이터 경로·첨부 뷰어·파일명 안전화·한글 폴백 글꼴·단축키), 로컬 초안·첨부 캐시, 루프백 HTTP Axum 연결 | 앱이 로컬 코어를 내장 기동하고 실제 로컬 Vault를 여는 독립형 실행 확장 |
| Galaxy | 한 장 Ink 필기, 원자 저장·복원, 사용자 실행형 멱등 게시, debug/release cleartext 분리 및 APK 빌드 | 여러 노트와 오프라인 변경 기록, 양방향 동기화 및 재시도 |
| React | 순수 React/TypeScript PWA(Vue 제거 완료), 파일·Object·AI API, 계정별 IndexedDB 초안 | 사용자가 오프라인 보관한 자료의 로컬 열람·편집·검색 및 동기화 |
| Object | `KnowledgeObjectStorage` trait 아래 `CatalogObjectStorage`로 `PgObjectStorage`와 `SqliteObjectStorage` 구현, Ink 최초 게시·조회·재전송·reconcile | 로컬 데스크톱 연결 및 기존 Object의 revision 기반 갱신 |
| Secure Vault·AI | Native key(`CredentialBackend` 주입 및 비지원 OS fail-closed)·governed retrieval 기반과 계정 범위 AI 초안 API | Portable Vault 동기화부터 검증. Secure 복제·원격 MCP는 별도 권한 계약에 따라 확장 |

근거: [개발 가이드](../guides/development.md), [Object 저장 계약](../specs/object-storage.md), [API 명세](../specs/api.md).

## 실행 모드

| 모드 | 저장/검색 위치 | 네트워크 계약 |
| --- | --- | --- |
| 데스크톱 독립형 | 사용자가 선택한 로컬 Vault, 로컬 Object 파일, SQLite | 최초 설정부터 중앙 서버와 인터넷 없이 동작. 중앙 계정은 선택 사항 |
| 데스크톱 서버 연동형 | 등록한 로컬 Vault 사본, 로컬 SQLite 및 동기화 작업 기록 | 첫 자료 내려받기와 변경 교환 시 중앙 HTTPS 사용. 이후 미연결 상태에서 내려받은 자료로 작업 |
| Galaxy | 앱 내부 영속 저장소 | 필기는 연결 없이 저장. 연결이 복구되면 변경 교환 |
| 웹 | 온라인에서는 중앙 서버. 오프라인은 사용자 선택 자료를 IndexedDB에 저장하는 후속 범위 | 최초 접근과 동기화에 중앙 서버 필요. 저장 공간·보존 권한은 브라우저에서 확인 |

서버 연동형의 오프라인 범위는 계정에 허용된 자료 중 기기에 실제 내려받은 범위다. 데스크톱은 선택한 동기화 폴더 및 필요 첨부의 완전한 내려받기를 기본으로 한다. Galaxy와 웹은 선택한 자료부터 지원한다. 다른 자료는 연결 후 받아야 열 수 있다는 상태를 명확히 표시한다.

## 데스크톱 공통 구조

공통 데스크톱 앱(`apps/desktop`)은 eframe/egui 기반으로 macOS, Windows, Linux의 native 실행을 지원한다. [eframe 공식 문서](https://github.com/emilk/egui/blob/main/crates/eframe/README.md)

- 앱이 동일 backend 실행 파일을 자식 프로세스로 시작하고 readiness, 단일 Vault writer, 종료·재시작 및 버전 호환을 관리한다. 설치 패키지에 코어를 포함해 별도 수동 서버 설치 없이 로컬 기능을 쓸 수 있게 한다.
- 로컬 Axum은 loopback에만 바인딩하고 시작 시 OS가 할당한 포트를 사용할 수 있게 한다. OS 사용자에게 한정한 IPC 또는 보호된 부모-자식 핸드오프로 임시 로컬 인증을 전달하고 모든 파일 API에서 기존 경로·권한 검사와 저장 충돌 정책을 적용한다. 실제 bound port와 trusted Origin을 일치시키고 인증이 없는 로컬 HTTP 요청이나 다른 OS 사용자의 인증 교환을 거부한다.
- 모든 데스크톱 기능은 동일 API와 application 로직을 사용한다. 로컬 Object 동작에는 PostgreSQL 설치를 요구하지 않으며 `KnowledgeObjectStorage` + `SqliteObjectStorage` 경계를 사용한다.
- UI는 저장 성공을 로컬 원본의 영속 commit을 기준으로 표시한다. 중앙 서버가 변경을 확인한 상태는 별도로 표시한다. 전송·권한·디스크 충돌 시 저장한 작업을 복구한다.

| OS | 플랫폼별 처리 |
| --- | --- |
| macOS arm64 | 기존 `.app`, `~/Library/Application Support/KnowledgeOS`, Keychain 및 로컬 IPC, 시스템 뷰어 |
| Windows x86_64 | `.exe`/설치 패키지, `%LOCALAPPDATA%\KnowledgeOS`, Credential Manager 및 사용자 검증 named pipe, 시스템 뷰어 |
| Linux x86_64 | 사용자 설치 패키지, XDG data/state 경로, Secret Service 또는 OS 사용자 범위 보호 저장소, Unix socket 및 시스템 뷰어 |

OS별 설치·업데이트·한글 IME·글꼴·단축키·클립보드·고해상도 화면·파일 접근을 실기기에서 검증한다. Windows와 macOS의 파일명 제약, case-insensitive 파일 시스템, Unicode normalization, ACL·reparse point 검증은 [Vault·경로·백업 정책](../specs/vault-and-backup-policy.md#windowsmacos-동기화-경로-확장-설계)을 따른다.

## 저장소와 디렉터리 구조

KnowledgeOS는 앱 코드, Portable Markdown 원본, 서버 상태를 분리한다.

```text
KnowledgeOS/
├── apps/
│   ├── desktop/     # 공통 Rust/egui 데스크톱 (macOS · Windows · Linux, src/app/ · platform.rs)
│   └── galaxy/      # Kotlin/Compose/Jetpack Ink Android 앱 및 ink-contract
├── backend/         # Rust/Axum 코어, 도메인 정책, 저장소 어댑터
├── compose.yaml     # 로컬 backend 개발 컨테이너
├── docker/          # 이미지 빌드, Android builder, smoke test
├── docs/            # product / architecture / specs / guides
├── frontend/        # React/TypeScript PWA
├── knowledge/       # 기본 개발용 Markdown Vault 위치
└── scripts/         # 패키징·마이그레이션 등 운영 스크립트
```

운영 환경에서는 `knowledge/`를 별도 volume으로 마운트해 앱 배포와 사용자 데이터 백업 주기를 분리한다.

### Backend 모듈

| 경로 | 책임 |
| --- | --- |
| [`backend/src/main.rs`](../../backend/src/main.rs) · [`state.rs`](../../backend/src/state.rs) | 설정 로드, 활성 Vault, Markdown 저장소, 검색 인덱스, Object 저장소(`Arc<dyn KnowledgeObjectStorage>`)와 웹·Native 세션을 조립한다. |
| [`backend/src/api/`](../../backend/src/api/) | Axum 라우팅, 요청 추출, 쿠키·origin 확인, JSON과 HTTP 오류 변환을 담당한다. |
| [`backend/src/application/`](../../backend/src/application/) | Markdown 쓰기와 인덱스 갱신, 키 수명주기, 근거 조회, 웹 계정·권한·세션(`web_access/`) 흐름을 묶는다. |
| [`backend/src/domain/`](../../backend/src/domain/) | `CanonicalPath`/`MarkdownPath`, Markdown·Knowledge Object·Ink 모델, 키·근거 정책 등 저장소·HTTP 독립 규칙을 정의한다. |
| [`backend/src/infrastructure/`](../../backend/src/infrastructure/) | 파일시스템(`vault.rs`, `markdown.rs`, `markdown_writer.rs`, `vault_ops/`), SQLite 검색·키 메타데이터(`key_metadata_store/`), Object 저장(`blob_store.rs`, `object_store.rs`, `object_storage.rs`, `object_pg.rs`, `object_sqlite.rs`), OS keyring(`guarded_os_keyring_store.rs`), Native IPC를 구현한다. |
| [`backend/tests/`](../../backend/tests/) | Axum의 파일·트리·검색·웹 세션·링크·첨부·Vault 정리·Object 저장·AI 초안·Native 세션 계약을 검증한다. |

### Frontend 모듈과 PWA 확장

제품 진입점은 [`frontend/src/react/main.tsx`](../../frontend/src/react/main.tsx)이며 React/TypeScript 단일 스택으로 구성한다.

| 경로 | 책임 |
| --- | --- |
| [`frontend/src/react/main.tsx`](../../frontend/src/react/main.tsx) · [`route.ts`](../../frontend/src/react/route.ts) | Vite에서 React를 시작하고 `/files/…` 딥링크와 문서 경로를 연결한다. |
| [`frontend/src/react/workspace/`](../../frontend/src/react/workspace/) | `WebWorkspace`, 데스크톱·모바일 배치, 문서 이동, 미저장 이탈, `PwaNotice`, `ObjectsPanel`, `AiDraftPanel`을 담당한다. |
| [`frontend/src/react/session/`](../../frontend/src/react/session/) | `useWebSession`이 로그인·로그아웃, 탭 간 세션 상태 확인, 계정에 묶인 요청을 관리한다. |
| [`frontend/src/react/navigation/`](../../frontend/src/react/navigation/) | 파일 트리(`FileTreePanel`), 문서 생성과 검색(`SearchPanel`)을 제공한다. |
| [`frontend/src/react/document/`](../../frontend/src/react/document/) | `DocumentPane`, CodeMirror 편집(`useCodeMirrorEditor`), hash 기반 저장, 충돌과 계정별 초안 복구(`useDocumentWorkflow`)를 처리한다. |
| [`frontend/src/services/`](../../frontend/src/services/) · [`models/`](../../frontend/src/models/) · [`utils/`](../../frontend/src/utils/) | HTTP 응답 검증, IndexedDB 초안 저장소, Markdown 렌더러와 공통 데이터 형식을 제공한다. |

**오프라인 PWA 확장 (설계):** 현재 PWA의 service worker는 앱 shell과 빌드 asset을 보관하고 IndexedDB는 계정별 초안 복구에 사용한다. 후속 단계에서 사용자가 선택한 자료의 원본, identity/base, outbox, cursor 및 account/Vault namespace를 IndexedDB에 추가해 오프라인 열람·편집·검색을 구현한다. 공통 service worker cache에는 보호된 계정 API 응답을 담지 않으며, storage eviction과 로그아웃·계정 변경 시 격리를 검증한다.

### Vault 및 상태 디렉터리 레이아웃

`knowledge/`의 초기 권장 구조는 강제 스키마가 아닌 기본 프리셋이다.

```text
knowledge/                     # KNOWLEDGEOS_KNOWLEDGE_ROOT (원본)
├── _attachments/              # 전역 첨부 (_attachments/{yyyy}/{file} 또는 문서 폴더/_attachments/)
├── _templates/                # Markdown 템플릿
├── _trash/                    # 삭제된 파일의 날짜별 보관
├── ai/                        # AI 관련 사용자 지식 문서
├── daily/                     # YYYY-MM-DD.md 일일 노트
├── inbox/                     # 빠른 캡처 노트
├── projects/                  # 프로젝트별 장기 문서
└── references/                # 외부 자료 요약·연구

.knowledgeos/                  # KNOWLEDGEOS_STATE_ROOT (서버/로컬 상태)
├── index.sqlite               # 재생성 가능한 FTS5 검색 인덱스
├── vault-identity.json        # Vault 식별자와 토큰 locator (영속)
├── key-metadata.sqlite        # 키 수명주기·감사 로그 (영속)
├── vault-identity.lock
├── keyring-write.lock
└── object-store/              # 기본 KNOWLEDGEOS_OBJECT_ROOT (blobs/, objects/)
```

- 계정 설정은 `KNOWLEDGEOS_WEB_ACCOUNTS_FILE`로 Vault 외부 JSON을 지정한다.
- 첨부파일은 Markdown에서 상대 경로를 우선한다(`![architecture](./_attachments/architecture.png)`).
- 파일명은 자동화 문서에 `kebab-case.md`, 날짜 문서에 `YYYY-MM-DD.md`, 일반 문서에 한글 파일명을 허용한다.

## 저장과 동기화 경계

[데이터 모델과 동기화 계약](data-and-sync.md)이 식별자·revision·로컬 commit·동기화 프로토콜·충돌·복구의 기준이다.

| 데이터 | 로컬 (Desktop / Galaxy / PWA) | 중앙 서버 (현재 k3s 구현 기준선) |
| --- | --- | --- |
| 사용자 원본 | 일반 Markdown 파일, 첨부, Object manifest와 immutable blob | 같은 형식의 파일·Object 저장소 (`/data/knowledge` PVC) |
| 영속 동기화 상태 | Desktop: `sync-state.sqlite`, Galaxy: app-private 저장소(`AndroidKeyStore` AES-256-GCM 기기 토큰 보호), PWA: 계정·origin·Vault 격리 IndexedDB(장기 기기 토큰 미저장, `HttpOnly` 세션 + `X-KnowledgeOS-Device-Id`) | `/data/state` PVC의 `sync-state.sqlite` (`WAL`, `busy_timeout`, 보존 상한 정리 및 `resnapshot_required` 연동). 다중 노드용 중앙 PostgreSQL 동기화 어댑터는 운영 확장 범위 |
| Object 카탈로그 | `SqliteObjectStorage` (`object-catalog.sqlite`) | `KNOWLEDGEOS_POSTGRES_URL` 설정 시 `PgObjectStorage`(TLS `SslMode::Require` 필수), 미설정 시 `SqliteObjectStorage` 폴백 |
| 검색 | SQLite FTS5 및 원본의 파생 projection. 웹은 내려받은 자료의 로컬 검색 | 재구성 가능한 SQLite FTS5 (`index.sqlite`, 증분 갱신 + best-effort) |
| 보안·계정 상태 | Vault identity, 로컬 접근·키 메타데이터(`key-metadata.sqlite`), OS 보호 자격증명 | 호스팅 모드: PostgreSQL(`SslMode::Require` + TTL 동적 재조회) Argon2id 계정, 독립·리허설 모드: JSON/Secret SHA-256 키. 로컬 제어 API(`/api/sync/v1/local/*`)는 루프백 전용 `KNOWLEDGEOS_ENABLE_LOCAL_SYNC_API=1`에서만 활성화 |

로컬 및 서버에서 영속 DB와 파일에 걸친 작업은 복구 가능한 journal과 idempotent commit으로 조율한다. 검색 데이터는 원본에서 다시 만든다. Git은 별도 version history와 backup으로 사용한다. [Vault·경로·백업 정책](../specs/vault-and-backup-policy.md)

## 권한 및 AI

- Portable Vault의 local trusted Agent와 외부 편집기는 OS 권한 안에서 Markdown을 직접 사용할 수 있다. 파일 변경을 동기화 journal로 수집하고 기존 쓰기와 같은 hash 검사를 적용한다.
- 서버의 원격 AI, 웹, 동기화 클라이언트 모두 authenticated account·Vault·scope 검증을 거친다. 변경, blob, 검색, snapshot, 과거 revision 조회에도 같은 권한을 적용한다.
- 오프라인 사본은 승인된 Portable 자료만 내려받는다. 서버가 권한을 철회해도 미연결 기기의 파일을 강제로 회수할 수 없으므로 재연결 시 권한을 다시 확인하고 반영한다.
- Secure Vault의 local key lifecycle, 암호화 원본 및 governed retrieval은 [Secure RAG](../specs/secure-rag.md)와 [키 수명주기](../specs/key-lifecycle.md)를 따르며 Secure 다중 기기 복제는 키 공유/회수·복구 계약 검증 후 도입한다.
- AI 근거 검색은 사용할 수 있는 원본 범위에서 동작한다. 외부 AI와 연결이 필요한 생성·전송 기능은 연결 상태에 따라 실행하며, 일반 노트 작업은 계속할 수 있어야 한다.

## 아키텍처 대안 비교

| 대안 | 장점 | 비용 |
| --- | --- | --- |
| 중앙 서버 + 로컬 초안 | 기존 API·웹 세션의 개발량이 적다. | 서버 장애 시 트리·검색·원본 저장에 제약이 있고 앱 재시작 후 작업을 이어가기 어렵다. |
| 공통 Rust/Axum 코어를 로컬에도 포함 (권장) | 현재 API와 저장 규칙을 유지하며 오프라인 작동·웹 호환·OS별 패키징을 단계적으로 검증한다. | 로컬 프로세스 수명주기와 SQLite 상태, 파일-DB의 복구 및 동기화 계약이 필요하다. |
| 데스크톱 UI에 Rust 코어 라이브러리를 직접 결합 | IPC·HTTP 호출 비용을 줄이고 단일 실행 파일 구현을 검토할 수 있다. | 현재 앱의 API 호출 구조와 서비스 초기화를 함께 바꿔야 한다. 공통 정책 정리 후 실제 병목이 있을 때 재검토한다. |
| Git 또는 폴더 동기화 도구 중심 | 파일 복제 도구를 활용할 수 있다. | Object revision, 기기별 pending 변경, 권한, 삭제 및 링크 묶음의 일관성을 제품이 직접 조율하기 어렵다. |

중앙 서버가 같은 Vault의 확정 변경 순서를 관리하는 방식과 base revision 기반 충돌 해결을 우선 적용한다. 실시간 공동 편집 및 CRDT 도입 여부는 무손실 오프라인 교환 계약 검증 이후 평가한다.
