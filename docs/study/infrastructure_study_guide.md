# KnowledgeOS Backend Infrastructure Study Guide

이 가이드는 `src/infrastructure` 경로에 설계된 파일 시스템 어댑터와 보안/동시성 방어 메커니즘을 상세히 공부하기 위해 작성되었습니다.

## 1. 인프라스트럭처(Infrastructure) 모듈 개요

클린 아키텍처(Clean Architecture) 및 육각형 아키텍처(Hexagonal Architecture) 관점에서 인프라 계층은 **가장 바깥쪽 원(영역)**에 위치합니다. 
이 프로젝트에서는 도메인 계층(`src/domain`)이 선언한 추상적이고 안전한 경로 개념(`CanonicalPath`, `MarkdownPath`)과 규칙들을 바탕으로, 운영체제(OS)의 파일 시스템 API를 직접 호출하여 실제 마크다운 파일을 영속화하고 디렉터리 목록을 읽는 **저수준 어댑터(Adapter)** 역할을 수행합니다.

### 모듈 구성도 및 역할
- [mod.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/mod.rs): 인프라 계층의 역할 설명 및 하위 모듈(`vault`, `tree`, `markdown`, `markdown_writer`)을 외부에 노출합니다.
- [vault.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/vault.rs): 마크다운 저장소(Vault)의 물리적 루트 검증 및 디스크 디바이스 격리 경계(Sandboxing)를 구축합니다.
- [tree.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/tree.rs): 저장소 내부의 자식 폴더/파일을 안전하게 지연 조회(Lazy Loading) 및 정렬하여 목록으로 반환합니다.
- [markdown.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown.rs): 파일 시스템으로부터 안정적인 마크다운 스냅샷 문서를 읽고 정합성을 검증합니다.
- [markdown_writer.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown_writer.rs): 마크다운 파일을 배타적으로 생성하거나, 원자적(Atomic)으로 수정 교체(낙관적 락 동시성 제어 포함)합니다.

---

## 2. 핵심 보안 & 동시성 아키텍처 패턴

이 인프라 계층은 단순 파일 I/O를 넘어 실무 및 프로덕션 환경에서 발생할 수 있는 보안 취약점과 동시성 문제들을 철저한 기법들로 예방하도록 설계되었습니다.

### 2.1 심볼릭 링크(Symlink) 무력화 보안 격리
서버 디렉터리 하위에 사용자가 악의적으로 외부 중요 시스템 파일(예: `/etc/passwd`)을 참조하는 심볼릭 링크를 생성해 두고 파일 조회를 시도하면 시스템 기밀이 유출될 수 있습니다.

> [!IMPORTANT]
> **해결책 (`VaultRoot` 격리 정책)**
> 1. 서버 시작 시 설정된 루트 경로를 단 한 번 `fs::canonicalize` 하여 시스템 상의 실제 물리 절대 경로로 고정합니다 ([VaultRoot::open](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/vault.rs#L38)).
> 2. 이후 조회하는 모든 파일/폴더의 중간 계층과 단말 노드에 대해 `fs::symlink_metadata`를 이용해 심볼릭 링크가 존재하지 않음을 강하게 체크합니다 ([VaultRoot::walk_existing](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/vault.rs#L172)).
> 3. 최종 경로가 이 정규화된 루트 경로의 하위 바운더리 내에 확실하게 포함되는지 접두사 매칭 검사를 수행합니다 ([VaultRoot::ensure_contained](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/vault.rs#L210)).

### 2.2 TOCTOU (Time-of-Check to Time-of-Use) 방지
파일이 존재하는지 먼저 체크하고 그 후에 파일을 열어서 작성/읽는 구조를 사용하면, 체크 시점과 실제 사용 시점 사이의 짧은 간극에 파일이 삭제되거나 덮어씌워질 수 있는 위험(경쟁 상태)이 있습니다.

> [!TIP]
> **해결책 (원자적 시스템 콜)**
> - 신규 생성 시 `OpenOptions::create_new(true)` 옵션을 씁니다 ([MarkdownWriter::create_with](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown_writer.rs#L104)). 이 옵션은 파일의 부재 확인과 생성을 운영체제 커널 수준에서 단일 원자적 작업으로 수행하여 파일 덮어쓰기 위험을 차단합니다.

### 2.3 원자적 파일 교체 (Atomic Replace)
파일의 내용을 수정할 때 대상 파일을 직접 열어 `write` 하면 쓰는 중 서버 패닉이나 전원 중단이 발생할 경우 파일이 깨지게 됩니다. 또한, 쓰는 동안 다른 사용자가 읽기를 시도하면 비정상적이거나 짤린 데이터가 노출됩니다.

> [!NOTE]
> **해결책 (임시 파일 쓰기 후 원자적 이름 변경)**
> 1. 수정할 내용과 동일한 디렉터리 내에 난수화된 임시 파일(`.knowledgeos-*.tmp`)을 생성합니다 ([temporary_path](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown_writer.rs#L352)).
> 2. 임시 파일에 내용을 완전하게 작성하고 디스크 동기화(`fsync`)까지 마칩니다 ([persist_content](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown_writer.rs#L301)).
> 3. `fs::rename`을 통해 임시 파일명을 원본 대상 파일명으로 교체합니다 ([fs::rename](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown_writer.rs#L275)).
> 4. POSIX 표준 하에서 동일 파일 시스템 내의 `rename`은 완전히 **원자적**으로 실행되므로 독자는 항상 구버전 데이터 또는 신버전 데이터 둘 중 하나만 완전하게 관찰합니다.

### 2.4 낙관적 동시성 제어 (Optimistic Concurrency Control, OCC)
여러 사용자가 하나의 노트를 편집할 때, 덮어쓰기 충돌(Lost Update Problem)을 방지하기 위한 분산 락(Distributed Lock)보다 가벼운 기법입니다.

> [!TIP]
> **해결책 (해시 대조 기법)**
> - 수정을 요청할 때 클라이언트가 처음에 읽었던 문서의 해시값(`base_hash`)을 동반합니다.
> - 수정하기 직전 실제 디스크의 최신 내용에서 추출한 SHA-256 해시값과 클라이언트의 `base_hash`를 대조하여 다른 편집자가 이미 문서를 수정했는지를 가려냅니다 ([enforce_base_hash](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown_writer.rs#L331)).
> - 해시가 일치할 때만 교체를 수행하고, 다르면 `HashConflict` 에러를 반환해 다른 사람의 작업을 예고 없이 날려버리는 사고를 방어합니다.

---

## 3. 파일별 세부 코드 디자인 분석

### 3.1 [vault.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/vault.rs)
마크다운 저장소(Vault)의 보안과 격리 경계를 다루며, 물리 경로를 다루는 가장 중요한 토대입니다.

| 구조체 / 함수 | 설명 |
| :--- | :--- |
| [VaultRoot](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/vault.rs#L19) | 최초 설정 경로(`configured`)와 OS가 검증한 정규 절대 경로(`canonical`)를 보관하는 핵심 데이터 구조입니다. |
| [open](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/vault.rs#L38) | 디스크 상의 디렉터리를 실주소로 Canonicalize하고 읽기 가능 유무를 가조회하여 신뢰할 수 있는 `VaultRoot` 인스턴스를 기동합니다. |
| [resolve_existing](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/vault.rs#L89) | 기존 파일에 대해 루트 디렉터리부터 자식 세그먼트를 따라 한 계단씩 내려가며 중간 경로의 심볼릭 링크와 격리 구역 이탈 유무를 실시간 감시합니다. |
| [resolve_parent_for_create](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/vault.rs#L106) | 신규 파일을 생성하기 위해 상위 부모 폴더 체인이 안전하게 실존하고 있는지 검사한 뒤 최종 Target 파일 경로를 생성용으로 반환합니다. |

### 3.2 [tree.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/tree.rs)
지식 저장소의 디렉터리 목록 조회를 담당합니다.

```mermaid
graph TD
    A[TreeReader::list 호출] --> B{디렉터리 경로 존재?}
    B -- Yes --> C[Vault::resolve_existing 검증]
    B -- No --> D[Vault 루트 경로 사용]
    C & D --> E[디렉터리 메타데이터/심볼릭 링크 검증]
    E --> F[scan_directory 실행]
    F --> G[read_dir 루프 돌며 자식 메타데이터 조회]
    G --> H{중간 소멸 NotFound 발생?}
    H -- Yes --> I[해당 항목 skip하고 순회 계속]
    H -- No --> J[build_entry를 통해 TreeEntry 빌드]
    J --> K[정렬 규칙: 디렉터리 우선 + 사전순 정렬]
    K --> L[DirectoryListing 반환]
```

- **동시성 레이스 컨디션 우아한 복구**: `read_dir` 스트림을 도는 찰나에 다른 스레드나 프로세스에 의해 특정 파일이 삭제되면 에러를 리포트하고 정지하지 않고, 해당 항목만 건너뛰어 안정적으로 전체 조회를 이어나갑니다 ([scan_directory_with](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/tree.rs#L80-L100)).
- **정렬 우선순위**: `entry_rank`를 도입하여 `Directory` 항목이 항상 `File` 항목보다 디렉터리 목록 상단에 나오게 보장합니다.

### 3.3 [markdown.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown.rs)
마크다운을 디스크에서 메모리로 로드해 텍스트 스냅샷으로 가공합니다.

- **안전 제한 (Defense-in-depth)**: 메모리 폭주를 방어하기 위해 사전에 파일 메타데이터 크기 검사를 수행하고, 스트림을 읽을 때도 최대 버퍼 제한(`max_bytes + 1`)까지만 잘라서 데이터를 수신합니다 ([enforce_size](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown.rs#L142)).
- **정합성 1회 자동 재시도 가드**: 파일을 다 읽은 후 다시 한 번 메타데이터를 낚아채어, 처음 열 때의 시각/크기와 대조합니다 ([metadata_changed](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown.rs#L155)). 만약 읽는 도중 파일 수정이 포착된 경우 즉시 1회 자동 재시도 루프를 밟아 복구를 시도합니다.

### 3.4 [markdown_writer.rs](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown_writer.rs)
마크다운 파일의 생성과 수정을 안전하게 디스크에 관철시킵니다.

- **원자적 전역 쓰기 락**: 단일 프로세스 안에서 동시 생성 요청이 유입되었을 때 뮤텍스(`write_lock`)를 사용하여 스레드 실행 흐름을 직렬화(Serialize)하여 경합을 다듬습니다.
- **클린업 가드**: 쓰기 도중 디스크 가득 참(Disk Full) 등으로 물리 입출력 실패 발생 시, 임시 버퍼나 쓰다 만 불완전 찌꺼기 파일을 강제로 삭제 소거하여 하드웨어 자원과 보안을 함께 지켜냅니다 ([remove_incomplete_file](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown_writer.rs#L320), [remove_temporary_file](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/markdown_writer.rs#L362)).

---

## 4. Rust 언어 학습 포인트

이 인프라 코드를 공부할 때 중점적으로 눈여겨봐야 할 Rust 언어의 문법과 설계적 특징들입니다.

### ① `impl AsRef<Path>` 와 다형성
```rust
pub fn open(configured: impl AsRef<Path>) -> Result<Self, VaultError>
```
매개변수 타입을 물리적인 `&Path`나 `PathBuf` 등으로 고정하지 않고, `AsRef<Path>` 트레이트를 구현한 타입을 제네릭하게 받도록 선언했습니다. 이를 통해 호출자는 `&str`, `String`, `PathBuf` 중 아무거나 편한 방식으로 문자열을 던질 수 있어 코드의 사용성이 극대화됩니다.

### ② 의존성 주입(Dependency Injection)과 단위 테스트 기법
```rust
fn scan_directory_with(
    absolute: &Path,
    directory: Option<&CanonicalPath>,
    mut read_metadata: impl FnMut(&Path) -> io::Result<Metadata>,
) -> Result<Vec<TreeEntry>, TreeReadError>
```
`tree.rs`에서는 디렉터리를 스캔할 때 파일 메타데이터를 긁어오는 부분을 `read_metadata` 클로저 매개변수로 추상화하여 주입받고 있습니다. 이 디자인을 활용해 단위 테스트 시 파일이 순회 도중 갑자기 물리적으로 소멸되는 찰나(Race Condition)를 실제 디스크 오작동 유도 없이 목(Mock) 클로저 구현을 통해 100% 결정적으로 재현 및 테스트하고 있습니다 ([skips_a_child_that_disappears_during_scan](file:///data/Ai-Workspace/KnowledgeOS/backend/src/infrastructure/tree.rs#L221)).

### ③ 원자적 정수 연산 `AtomicU64` 와 `Ordering`
```rust
static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
```
임시 파일의 파일명 충돌을 방어하기 위해 시스템 스레드 세이프한 원자적 시퀀스를 사용합니다. `Ordering::Relaxed`는 연산의 원자성(Atomic)만 보장하고 주변 메모리의 실행 순서 정렬(Memory Barrier)을 강제하지 않는 가장 가벼운 원자적 메모리 순서 규칙으로, 순수 카운팅 목적에 최적의 성능을 냅니다.

### ④ `thiserror`를 활용한 정밀한 에러 모델링
구체적인 에러 상황별로 각기 다른 variant 구조를 제공하고, `#[error("...")]` 속성을 통해 가독성 높은 에러 메시지를 템플릿화합니다. 또한 `#[source]` 및 `#[from]` 어노테이션으로 저수준 OS I/O 에러의 인과 관계(Error Chain)를 투명하게 보존하여 에러 역추적성을 높입니다.
