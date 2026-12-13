# KnowledgeOS Backend Root Files Study Guide (`backend/src`)

이 가이드는 `src/lib.rs`, `src/main.rs`, `src/state.rs`, `src/config.rs`, `src/error.rs` 등 백엔드 루트 파일들의 구조와 설계 패턴을 깊이 있게 공부하기 위해 작성되었습니다.

---

## 1. 파일별 역할 및 전체 시스템 구조

`backend/src` 루트 디렉터리는 전체 백엔드 서비스의 **시동(Bootstrap), 부트스트랩 설정, 의존성 조립 및 엔트리포인트**를 담당합니다.

| 파일명 | 역할 및 핵심 기능 |
| :--- | :--- |
| [lib.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/lib.rs) | 라이브러리 크레이트 루트. HTTP 라우터와 공유 상태를 결합하는 [build_router](file:///data/Ai-Workspace/KnowledgeOS/backend/src/lib.rs#L36) 함수를 제공하여 테스트 편의성을 제공합니다. |
| [main.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/main.rs) | 바이너리 크레이트 진입점. Tokio 비동기 런타임 상에서 설정을 로드하고, 로깅을 초기화하며, TCP 소켓에 서버를 바인딩하고 Graceful Shutdown을 관리합니다. |
| [state.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/state.rs) | 전역 공유 애플리케이션 상태([AppState](file:///data/Ai-Workspace/KnowledgeOS/backend/src/state.rs#L20)). 모든 API 핸들러에서 안전하게 접근 가능한 읽기/쓰기 서비스 어댑터를 주입 보관합니다. |
| [config.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/config.rs) | 환경 변수(`KNOWLEDGEOS_*`) 파싱 및 타입 검증([AppConfig](file:///data/Ai-Workspace/KnowledgeOS/backend/src/config.rs#L16)). 앱 시작 시점의 즉시 실패(Fail-Fast) 검증을 지원합니다. |
| [error.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/error.rs) | 최상위 예외 처리 이넘([AppError](file:///data/Ai-Workspace/KnowledgeOS/backend/src/error.rs#L17)). `thiserror` 라이브러리로 저수준 입출력 및 파싱 에러를 투명하게 통합 관리합니다. |

---

## 2. 주요 설계 패턴 및 학습 포인트

### 2.1 바이너리 크레이트 (`main.rs`) vs 라이브러리 크레이트 (`lib.rs`) 분리
Rust 웹 애플리케이션 개발 시 가장 권장되는 아키텍처 패턴입니다.

> [!TIP]
> **왜 `main.rs`와 `lib.rs`를 분리할까요?**
> - `main.rs`에 모든 라우터 및 상태 조립 코드가 들어있으면, 통합 테스트 시 실제 TCP 3000번 포트를 열어 리스닝해야만 테스트를 할 수 있습니다.
> - `lib.rs`로 [build_router](file:///data/Ai-Workspace/KnowledgeOS/backend/src/lib.rs#L36)를 분리하면, 통합 테스트 코드에서 포트를 열지 않고도 메모리 상에서 인메모리 HTTP 가상 요청(`tower::ServiceExt::oneshot` 등)을 바로 보내 라우팅과 상태 로직을 0.001초 만에 검증할 수 있습니다.

### 2.2 Axum의 공유 상태(`AppState`) 주입 모델
Axum 비동기 웹 프레임워크는 멀티스레드 상에서 동작하므로, HTTP 핸들러가 싱글톤 데이터나 서비스 객체에 안전하게 접근해야 합니다.

- `AppState` 구조체는 `#[derive(Clone)]`으로 선언되어 각 스레드로 가볍게 복제 전달됩니다 ([state.rs:L20](file:///data/Ai-Workspace/KnowledgeOS/backend/src/state.rs#L20)).
- 내부에 복중된 `VaultRoot`, `MarkdownReader`, `MarkdownWriter`, `TreeReader` 등은 `Arc`나 불변 경로 포인터를 품고 있어, 스레드 간 동시 접근 시에도 메모리 안전성이 완전 보장됩니다.

### 2.3 환경 변수의 파싱 및 Fail-Fast 초기화
[AppConfig::from_env](file:///data/Ai-Workspace/KnowledgeOS/backend/src/config.rs#L46)는 환경 변수(`KNOWLEDGEOS_BIND_ADDRESS`, `KNOWLEDGEOS_KNOWLEDGE_ROOT`, `KNOWLEDGEOS_MAX_MARKDOWN_BYTES`)를 조회하여 문자열을 곧바로 `SocketAddr`, `PathBuf`, `u64` 타입으로 형변환합니다.

> [!IMPORTANT]
> 잘못된 IP 주소 포맷이나 0 이하의 마크다운 바이트 한도 설정이 유입된 경우, 서버가 요청을 다 받아서 처리하는 도중 터지는 것이 아니라 **서버 시동 시점(`main` 실행 직후)**에 에러를 뱉으며 종료(Fail-Fast)되므로 운용상의 안전성이 비약적으로 증가합니다.

### 2.4 Graceful Shutdown (우아한 서버 종료)
[main.rs:L76](file:///data/Ai-Workspace/KnowledgeOS/backend/src/main.rs#L76)의 `shutdown_signal()` 함수는 다음 두 가지 OS 신호를 비동기로 수신합니다:
1. `Ctrl + C` (`SIGINT`): 개발자가 터미널에서 작업 중단할 때
2. `SIGTERM`: Docker나 Kubernetes 컨테이너 오케스트레이터가 배포/재시작을 위해 서버 종료를 요청할 때

`tokio::select!` 매크로를 활용해 둘 중 하나가 먼저 도달하는 순간 `axum::serve`에 종료 시그널을 전달하고, 현재 진행 중인 HTTP 연결을 완전히 처리한 후 서버를 안전하게 다룹니다.

---

## 3. 코드 실행 및 초기화 시퀀스 다이어그램

```mermaid
sequenceDiagram
    autonumber
    participant OS as OS / Terminal
    participant Main as main.rs (main)
    participant Config as config.rs (AppConfig)
    participant Lib as lib.rs (build_router)
    participant State as state.rs (AppState)
    participant Vault as vault.rs (VaultRoot)
    participant Server as axum::serve

    OS->>Main: 프로세스 실행 (cargo run / 바이너리)
    Main->>Config: AppConfig::from_env()
    Config-->>Main: 설정 파싱 완료 (SocketAddr, PathBuf 등)
    Main->>Main: init_tracing() (JSON 로그 서브스크라이버 가동)
    Main->>Lib: build_router(config)
    Lib->>State: AppState::initialize(config)
    State->>Vault: VaultRoot::open(knowledge_root)
    Vault-->>State: 정규화 절대 경로 및 읽기 권한 검증 완료
    State-->>Lib: AppState 생성 (Reader, Writer, Tree 초기화)
    Lib-->>Main: Axum Router 인스턴스 준비 완료
    Main->>Server: TcpListener::bind() & axum::serve().with_graceful_shutdown()
    Note over Server: 서버 가동 (127.0.0.1:3000) - 요청 대기
```

---

## 4. 학습 포인트 및 심화 내용

1. **`tracing`과 구조화된 로깅**: `main.rs`의 `init_tracing` 함수는 `.json()` 설정을 통해 표준 출력(stdout)으로 JSON 포맷 로그를 남깁니다. 이는 운영 환경에서 Loki나 Datadog 같은 로그 수집 엔진과 바로 연동할 수 있는 12-Factor App 준수 방식입니다.
2. **`thiserror` 에러 전파 (`?` 연산자)**: `error.rs`에 정의된 `AppError`는 `#[from]` 어노테이션을 사용하여 `io::Error`, `AddrParseError`, `ParseIntError`, `VaultError` 등을 자동으로 `AppError` variant로 포장(Wrap)하여 코드가 매우 깔끔하게 전파되도록 돕습니다.
