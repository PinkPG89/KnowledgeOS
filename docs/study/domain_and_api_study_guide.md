# KnowledgeOS Backend Domain & API Layers Study Guide

이 가이드는 `src/domain` 및 `src/api` 모듈에 구현된 비즈니스 규칙과 웹 통신 인터페이스 어댑터 구조를 깊이 있게 공부하기 위해 작성되었습니다.

---

## 1. 파일별 역할 및 전체 시스템 구조

| 계층 | 파일명 | 역할 및 핵심 기능 |
| :--- | :--- | :--- |
| **Domain** | [domain/mod.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/domain/mod.rs) | 도메인의 관심사 격리 및 뉴타입 패턴 설명. 하위 모듈 노출. |
| **Domain** | [domain/path.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/domain/path.rs) | Lexical 경로 유효성 검증 ([CanonicalPath](file:///data/Ai-Workspace/KnowledgeOS/backend/src/domain/path.rs#L26) 및 `.md` 전용인 [MarkdownPath](file:///data/Ai-Workspace/KnowledgeOS/backend/src/domain/path.rs#L100)). |
| **Domain** | [domain/document.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/domain/document.rs) | 불변 스냅샷 문서인 [MarkdownDocument](file:///data/Ai-Workspace/KnowledgeOS/backend/src/domain/document.rs#L13) 엔티티 선언. |
| **Domain** | [domain/tree.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/domain/tree.rs) | 파일 트리를 그리기 위한 지연 트리 데이터 모델 ([DirectoryListing](file:///data/Ai-Workspace/KnowledgeOS/backend/src/domain/tree.rs#L7)). |
| **API** | [api/mod.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/api/mod.rs) | Axum 라우터의 머징(Merge)과 포워딩 및 경로 병합 기능 구현. |
| **API** | [api/health.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/api/health.rs) | 서비스 정상 가동 상태와 메타데이터 반환 API 핸들러. |
| **API** | [api/tree.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/api/tree.rs) | 디렉터리 트리 요청 및 정렬/직렬화 제어 API 핸들러. |
| **API** | [api/files.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/api/files.rs) | 마크다운 파일 읽기, 쓰기, 수정(OCC 해시 대조 포함) API 핸들러. |
| **API** | [api/error.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/api/error.rs) | 비즈니스/인프라 예외를 표준화된 JSON 포맷 에러 응답([ApiError](file:///data/Ai-Workspace/KnowledgeOS/backend/src/api/error.rs#L24))으로 변환. |

---

## 2. 도메인 계층 (`src/domain`) 핵심 개념

### 2.1 뉴타입 패턴 (Newtype Pattern)
Rust에서 단순한 기본 타입(예: `String`) 대신 특정 검증을 마쳤음을 타입 수준에서 선언하기 위해 다른 타입으로 래핑하는 기법입니다.
- **[CanonicalPath](file:///data/Ai-Workspace/KnowledgeOS/backend/src/domain/path.rs#L26)**: 경로 문자열이 NUL 문자 주입, 제어 문자, 상위 경로 이탈 지시어(`..`), 숨김 디렉터리 등 보안 규칙에 어긋나지 않는지 어휘 수준(Lexical Analysis)에서 완벽히 검사하여 통과한 상대 경로입니다.
- **[MarkdownPath](file:///data/Ai-Workspace/KnowledgeOS/backend/src/domain/path.rs#L100)**: `CanonicalPath` 중에서도 끝자리가 반드시 소문자 `.md` 확장자로 마감됨을 보장하는 구조체입니다.

이로 인해 백엔드 시스템 전체에서 `MarkdownPath` 타입을 매개변수로 받는 함수는, 내부적으로 재검증하지 않고도 "안전하고 유효하며 `.md` 파일인 절대 보증 경로"를 즉시 신뢰하고 활용할 수 있습니다.

### 2.2 어휘적 정규성 (Lexical Canonicality)
`domain` 모듈은 실제 물리 파일 시스템에 접근(I/O)하지 않고 오직 문자열 형태의 어휘 규칙만을 엄격히 확인합니다.
경로 유효성 체크를 위해 하드디스크를 직접 읽으면(I/O) 도메인 규칙이 인프라(OS) 기술 세부에 종속되므로, **격리 원칙(Clean Architecture)**을 준수하여 어휘 분석만 도메인에서 처리하고 디스크 탐색은 인프라(`vault.rs`)로 미룹니다.

---

## 3. 웹 API 계층 (`src/api`) 핵심 개념

### 3.1 와일드카드(Wildcard) 경로 매칭
[api/files.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/api/files.rs)에서는 `{*path}` 구문을 사용하여 경로를 라우팅합니다.
- `GET /api/files/projects/knowledgeos/architecture.md`
- 위 요청 시 `{*path}`는 중간에 슬래시가 섞인 `projects/knowledgeos/architecture.md` 전체를 단일 문자열 파라미터로 가로채어 핸들러의 `Path(raw_path)`로 매핑해 줍니다.
- 이 덕분에 다층 중첩 구조의 디렉터리 경로를 가변 뎁스로 자유롭게 읽어 들일 수 있습니다.

### 3.2 비동기 작업 스레드 격리 (`tokio::task::spawn_blocking`)
웹 서버인 Axum은 매우 빠르고 가벼운 비동기 작업 스레드로 가동됩니다.
- 디스크 파일 I/O 시스템 콜을 비동기 스레드 상에서 곧바로 호출하면, OS가 디스크를 읽어 올 때까지 해당 CPU 코어 비동기 스레드가 그대로 멈춰 서서(Block) 다른 수천 명의 네트워크 요청 처리가 모두 중단됩니다.
- 이를 방지하기 위해 `read`, `create`, `update` 등의 파일 I/O는 `tokio::task::spawn_blocking` 매커니즘을 경유하여 비동기 스레드 풀 외부의 별도 **동기 전용 물리 스레드 풀**로 던져져서 독립적으로 수행됩니다.

### 3.3 DoS 공격 방지 및 JSON 버퍼 크기 제한 (Payload Limit)
클라이언트가 마크다운 텍스트를 기입해서 POST/PUT 요청을 보낼 때, 악성 클라이언트가 수백 메가바이트의 초대형 JSON 본문을 실어 보내 서버의 RAM 공간을 터뜨리려 할 수 있습니다.
- [parse_json_body](file:///data/Ai-Workspace/KnowledgeOS/backend/src/api/files.rs#L81)에서는 수신용 버퍼 최대 용량(`body_limit`)을 설정된 마크다운 허용한계 크기(`max_markdown_bytes`)의 약 6배에 기본 버퍼를 더한 값으로 엄격히 상한 차단합니다.
- 용량이 넘칠 경우 `to_bytes()`에서 버퍼링을 즉각 중단하고 `PayloadTooLarge` 에러를 반환해 서버 메모리를 안전하게 방어합니다.

---

## 4. 에러 매핑 및 흐름 시퀀스 다이어그램

```mermaid
sequenceDiagram
    autonumber
    actor C as Client
    participant A as api/files.rs (update_file)
    participant D as domain/path.rs (MarkdownPath)
    participant W as infrastructure/markdown_writer.rs
    participant E as api/error.rs (ApiError)

    C->>A: PUT /api/files/note.md (JSON body, base_hash)
    A->>A: parse_json_body() (본문 크기 검증 및 JSON 파싱)
    A->>D: MarkdownPath::parse(raw_path)
    alt 경로 규칙 위반 (예: .. 포함)
        D-->>A: Err(PathError)
        A->>E: ApiError::from(PathError)
        E-->>C: 400 Bad Request (JSON 에러)
    end
    D-->>A: Ok(MarkdownPath)
    A->>A: is_valid_sha256_hash(base_hash) 검사
    A->>W: spawn_blocking(writer.update)
    alt 낙관적 락 충돌 (디스크 내용이 바뀜)
        W-->>A: Err(MarkdownUpdateError::HashConflict)
        A->>E: ApiError::from_update(HashConflict)
        E-->>C: 499 Conflict (JSON 에러)
    end
    W-->>A: Ok(MarkdownDocument)
    A-->>C: 200 OK (FileResponse JSON 반환)
```
