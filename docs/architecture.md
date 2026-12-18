# KnowledgeOS 아키텍처

- 상태: 기존 구현 기준선과 Local-first 확장 설계
- 갱신: 2026-12-18
- 기준 소스: `6f2fe7a`
- 관련 결정: [ADR-011](decision-record.md#adr-011-단일-axum-백엔드와-postgresql을-사용한다), [ADR-012](decision-record.md#adr-012-local-first-및-공통-데스크톱-구조)

## 결론

KnowledgeOS는 Markdown 파일과 Knowledge Object의 원본을 보존하며 사람이 기기에서 먼저 기록하고 서버와 동기화하는 개인용 지식창고다. macOS·Windows·Linux 데스크톱은 Rust·egui 앱과 로컬에서 실행하는 KnowledgeOS Rust/Axum 코어를 공유한다. 중앙 서버도 같은 Rust 코어를 사용한다. Galaxy는 Kotlin·Compose·Jetpack Ink의 기기 저장을 유지하며 공통 동기화 계약을 사용한다.

인터넷 또는 중앙 서버와 연결되지 않아도 기기에 저장된 Vault에서 노트 생성·열람·편집·검색·첨부 열람이 가능해야 한다. 독립형 Vault는 서버 계정 없이 사용할 수 있고, 서버 연동 Vault는 연결 복구 후 변경을 동기화한다. 중앙 서버는 서버 연동 Vault의 권한, 확정 revision 및 변경 순서를 관리한다.

이 문서의 Local-first 및 Windows 확장은 설계 단계다. 실제 기능과 검증 상태는 [TODO](../TODO.md)와 [개발 인수인계](development-handoff.md)에서 확인한다.

## 구성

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

| 영역 | 소스에서 확인한 상태 | Local-first 확장 |
| --- | --- | --- |
| Rust/Axum | Markdown CRUD·Tree·Search·링크·첨부·Vault 정리, SQLite FTS5 및 웹 계정 권한 | 같은 API·파일 규칙을 로컬 Vault와 서버 연동 Vault에서 사용 |
| macOS | `apps/macos`의 egui UI, API 클라이언트, 로컬 초안·첨부 캐시. 리터럴 loopback의 HTTP Axum에 연결 | 앱이 로컬 코어를 관리하고 실제 로컬 Vault를 연다. 공통 데스크톱으로 확장 |
| Windows·Linux | egui 사용으로 이식 가능한 구성. Linux x86_64 자동화 테스트 이력 존재 | Windows x86_64 및 Linux x86_64 앱 빌드·패키징·실기기 검증 |
| Galaxy | 한 장 Ink 필기, 원자 저장·복원, 사용자 실행형 멱등 게시 및 APK 빌드 | 여러 노트와 오프라인 변경 기록, 양방향 동기화 및 재시도 |
| React | 웹 파일·Object API 사용, PWA 앱 shell, 계정별 IndexedDB 초안 | 사용자가 오프라인 보관한 자료의 로컬 열람·편집·검색 및 동기화 |
| Object | 파일 BlobStore·ObjectStore와 PgObjectStorage 연동, Ink 최초 게시·조회·재전송·reconcile | 로컬 SQLite 영속 상태 어댑터, 기존 Object의 revision 기반 갱신 |
| Secure Vault·AI | Native key·governed retrieval 기반과 계정 범위 AI 초안 API | Portable Vault 동기화부터 검증. Secure 복제·원격 MCP는 별도 권한 계약에 따라 확장 |

근거: [개발 안내](development.md), [Object API 저장 계약](object-storage-contract.md), [현재 API](api.md).

## 실행 모드

아래는 Local-first 확장이 제공할 실행 방식이다.

| 모드 | 저장/검색 위치 | 네트워크 계약 |
| --- | --- | --- |
| 데스크톱 독립형 | 사용자가 선택한 로컬 Vault, 로컬 Object 파일, SQLite | 최초 설정부터 중앙 서버와 인터넷 없이 동작. 중앙 계정은 선택 사항 |
| 데스크톱 서버 연동형 | 등록한 로컬 Vault 사본, 로컬 SQLite 및 동기화 작업 기록 | 첫 자료 내려받기와 변경 교환 시 중앙 HTTPS 사용. 이후 미연결 상태에서 내려받은 자료로 작업 |
| Galaxy | 앱 내부 영속 저장소 | 필기는 연결 없이 저장. 연결이 복구되면 변경 교환 |
| 웹 | 온라인에서는 중앙 서버. 오프라인은 사용자 선택 자료를 IndexedDB에 저장하는 후속 범위 | 최초 접근과 동기화에 중앙 서버 필요. 저장 공간·보존 권한은 브라우저에서 확인 |

서버 연동형의 오프라인 범위는 계정에 허용된 자료 중 기기에 실제 내려받은 범위다. 데스크톱은 선택한 동기화 폴더 및 필요 첨부의 완전한 내려받기를 기본으로 한다. Galaxy와 웹은 선택한 자료부터 지원한다. 다른 자료는 연결 후 받아야 열 수 있다는 상태를 명확히 표시한다.

## 데스크톱 공통 구조

현재 `apps/macos`의 egui UI와 API·문서 편집·초안 로직을 공통 데스크톱 앱으로 발전시킨다. eframe은 Windows, macOS, Linux의 native 실행을 지원한다. [eframe 공식 문서](https://github.com/emilk/egui/blob/main/crates/eframe/README.md)

목표 경로와 기존 경로는 [디렉터리 구조](directory-structure.md)를 따른다.

- 앱이 동일 backend 실행 파일을 자식 프로세스로 시작하고 readiness, 단일 Vault writer, 종료·재시작 및 버전 호환을 관리한다. 설치 패키지에 코어를 포함해 별도 수동 서버 설치 없이 로컬 기능을 쓸 수 있게 한다.
- 로컬 Axum은 loopback에만 바인딩하고 시작 시 OS가 할당한 포트를 사용할 수 있게 한다. OS 사용자에게 한정한 IPC 또는 보호된 부모-자식 핸드오프로 임시 로컬 인증을 전달하고 모든 파일 API에서 기존 경로·권한 검사와 저장 충돌 정책을 적용한다. 앱은 해당 프로세스에서 발급한 임시 인증으로 기존 API 세션을 사용하며 중앙 서버 인증이 만료되어도 로컬 권한은 OS 사용자 기준으로 유지한다. 실제 bound port와 trusted Origin을 일치시키고 인증이 없는 로컬 HTTP 요청이나 다른 OS 사용자의 인증 교환을 거부한다. Portable Vault의 신뢰 경계는 해당 OS 사용자이며 같은 사용자 권한의 외부 편집기는 원본 파일을 직접 다룰 수 있다. 로컬 자격과 원격 서버 자격증명, 로컬 Vault 상태를 각각 분리한다. 플랫폼별 저장소 및 IPC 보안은 아래 표의 방향으로 검증한다.
- 모든 데스크톱 기능은 동일 API와 application 로직을 사용한다. 로컬 Object 동작에는 PostgreSQL 설치를 요구하지 않는다. 현재 `PgObjectStorage`에 결합된 Object API는 필요한 저장 어댑터 경계를 추출한다.
- UI는 저장 성공을 로컬 원본의 영속 commit을 기준으로 표시한다. 중앙 서버가 변경을 확인한 상태는 별도로 표시한다. 전송·권한·디스크 충돌 시 저장한 작업을 복구한다.

| OS | 플랫폼별 처리 |
| --- | --- |
| macOS arm64 | 기존 `.app`, `~/Library/Application Support/KnowledgeOS`, Keychain 및 로컬 IPC, 시스템 뷰어 |
| Windows x86_64 | `.exe`/설치 패키지, `%LOCALAPPDATA%\KnowledgeOS`, Credential Manager 및 사용자 검증 named pipe, 시스템 뷰어 |
| Linux x86_64 | 사용자 설치 패키지, XDG data/state 경로, Secret Service 또는 OS 사용자 범위 보호 저장소, Unix socket 및 시스템 뷰어 |

OS별 설치·업데이트·한글 IME·글꼴·단축키·클립보드·고해상도 화면·파일 접근을 실기기에서 검증한다. Windows와 macOS의 파일명 제약, case-insensitive 파일 시스템, Unicode normalization, ACL·reparse point 검증은 [경로 정책](path-policy.md)의 동기화 규칙을 따른다. 첫 지원 범위는 위 표의 CPU 아키텍처다. 추가 아키텍처는 빌드 및 실기기 gate를 통과한 후 지원 목록에 넣는다.

## 저장과 동기화

[데이터 모델](data-model.md)이 식별자·revision·로컬 commit·동기화 프로토콜·충돌·복구의 기준이다. [Object 저장 계약](object-storage-contract.md)은 현재 서버의 BlobStore·ObjectStore·PostgreSQL 경계를 정의한다.

| 데이터 | 로컬 | 중앙 서버 |
| --- | --- | --- |
| 사용자 원본 | 일반 Markdown 파일, 첨부, Object manifest와 immutable blob | 같은 형식의 파일·Object 저장소 |
| 영속 동기화 상태 | SQLite의 identity·base revision/hash·outbox·cursor·충돌 보존 정보. Galaxy/웹은 플랫폼 영속 저장소 | PostgreSQL의 확정 revision·계정/기기 권한·operation receipt·변경 이력·tombstone |
| 검색 | SQLite FTS5 및 원본의 파생 projection. 웹은 내려받은 자료의 로컬 검색 | 재구성 가능한 Markdown·Object 검색 인덱스 |
| 보안 상태 | Vault identity, 로컬 접근·키 메타데이터, OS 보호 자격증명 | 계정 권한·인증·키 메타데이터 |

로컬 및 서버에서 영속 DB와 파일에 걸친 작업은 복구 가능한 journal과 idempotent commit으로 조율한다. 검색 데이터는 원본에서 다시 만든다. Git은 별도 version history와 backup으로 사용한다. [백업 정책](git-backup.md)

## 권한 및 AI

- Portable Vault의 local trusted Agent와 외부 편집기는 OS 권한 안에서 Markdown을 직접 사용할 수 있다. 파일 변경을 동기화 journal로 수집하고 기존 쓰기와 같은 hash 검사를 적용한다.
- 서버의 원격 AI, 웹, 동기화 클라이언트 모두 authenticated account·Vault·scope 검증을 거친다. 변경, blob, 검색, snapshot, 과거 revision 조회에도 같은 권한을 적용한다.
- 오프라인 사본은 승인된 Portable 자료만 내려받는다. 사용자가 기기에 기록을 보관하게 되므로 서버가 권한을 철회해도 미연결 기기의 파일을 강제로 회수할 수 없다. 재연결 시 권한을 다시 확인하고 권한 변경을 반영한다. 기기 분실·자격증명 보호·오프라인 보관 정책을 등록 시 명시한다.
- Secure Vault의 local key lifecycle, 암호화 원본 및 governed retrieval은 [Secure RAG 설계](secure-rag-architecture-decision.md)와 [키 수명주기](secure-key-lifecycle-plan.md)를 따르며 Secure 다중 기기 복제는 키 공유/회수·복구 계약 검증 후 도입한다.
- AI 근거 검색은 사용할 수 있는 원본 범위에서 동작한다. 외부 AI와 연결이 필요한 생성·전송 기능은 연결 상태에 따라 실행하며, 일반 노트 작업은 계속할 수 있어야 한다.

## 대안

| 대안 | 장점 | 비용 |
| --- | --- | --- |
| 중앙 서버 + 로컬 초안 | 기존 API·웹 세션의 개발량이 적다. | 서버 장애 시 트리·검색·원본 저장에 제약이 있고 앱 재시작 후 작업을 이어가기 어렵다. |
| 공통 Rust/Axum 코어를 로컬에도 포함 (권장) | 현재 API와 저장 규칙을 유지하며 오프라인 작동·웹 호환·OS별 패키징을 단계적으로 검증한다. | 로컬 프로세스 수명주기와 SQLite 상태, 파일-DB의 복구 및 동기화 계약이 필요하다. |
| 데스크톱 UI에 Rust 코어 라이브러리를 직접 결합 | IPC·HTTP 호출 비용을 줄이고 단일 실행 파일 구현을 검토할 수 있다. | 현재 앱의 API 호출 구조와 서비스 초기화를 함께 바꿔야 한다. 공통 정책을 정리한 후 실제 병목이 있을 때 재검토한다. |
| Git 또는 폴더 동기화 도구 중심 | 파일 복제 도구를 활용할 수 있다. | Object revision, 기기별 pending 변경, 권한, 삭제 및 링크 묶음의 일관성을 제품이 직접 조율하기 어렵다. |

중앙 서버가 같은 Vault의 확정 변경 순서를 관리하는 방식과 base revision 기반 충돌 해결을 우선 적용한다. 실시간 공동 편집 및 CRDT 도입 여부는 무손실 오프라인 교환 계약 검증 이후 평가한다.

## 발전 순서

[로드맵](roadmap.md)에 단계와 통과 조건을 둔다. 현재 작업 체크 상태는 [TODO](../TODO.md), 실제 구현과 실행 명령은 [개발 안내](development.md)에 기록한다.
