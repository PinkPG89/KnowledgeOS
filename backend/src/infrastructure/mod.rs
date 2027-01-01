//! # Infrastructure (인프라스트럭처) 모듈
//!
//! 이 모듈은 도메인과 애플리케이션 계층이 요구하는 기능 중 운영체제(OS), 파일 시스템(I/O),
//! 또는 외부 프로세스와 물리적으로 소통해야 하는 저수준 어댑터(Adapter)들을 구현합니다.
//!
//! ## 인프라 계층의 역할 (Clean Architecture)
//! * **현실 세계와의 물리적 소통**: 도메인 계층(`domain`)이 선언한 순수한 논리적 규칙(예: `CanonicalPath`)을
//!   실제 물리적인 디스크 상의 디렉터리 경로와 매핑하고, 운영체제의 파일 읽기/쓰기 시스템 콜을 수행합니다.
//! * **외부 서비스 추상화**: 파일 시스템 제어, 데이터베이스 연결, 원격 API 통신 등 시스템 외부 자원에 대한
//!   구체적인 접근 로직을 한데 모아 관리합니다.
//!
//! ## 학습할 때 살펴볼 주요 어댑터 모듈
//! - [`vault`]: 물리적 파일 시스템의 루트 경로 검증 및 심볼릭 링크 탈출 공격 방어
//! - [`tree`]: 지식 저장소 내 디렉터리 자식 요소의 지연 조회(Lazy Loading) 및 정렬
//! - [`markdown`]: 메타데이터 기반 읽기 중 변경 감지 및 안전한 UTF-8 마크다운 판독
//! - [`markdown_writer`]: 원자적 파일 교체와 backend process 내부 hash 충돌 제어

/// Vault 경계와 심볼릭링크 정책 아래 허용된 첨부파일 원본 바이트를 읽는 판독기 모듈입니다.
pub mod attachment;

/// 원본 binary를 SHA-256 content-addressed immutable blob으로 저장하는 어댑터입니다.
pub mod blob_store;

/// 검증된 manifest를 staging directory에서 완성한 뒤 atomic publish하는 어댑터입니다.
pub mod object_store;

/// `PostgreSQL`·`SQLite`가 공유하는 Knowledge Object 저장소 인터페이스와 공통 계약 구현입니다.
pub mod object_storage;

/// 로컬 `SQLite` 카탈로그와 `BlobStore`·`ObjectStore`를 결합하는 어댑터입니다.
pub mod object_sqlite;

/// `PostgreSQL` 메타데이터·멱등성 테이블과 `BlobStore`·`ObjectStore`를 조율하는 어댑터입니다.
pub mod object_pg;
pub mod pg_tls;
pub mod web_account_pg;

/// 권한 범위 내 문서 링크·첨부 후보 해석과 백링크 계산 어댑터입니다.
pub mod links;

/// 디스크에서 안전하게 UTF-8 마크다운 파일 스냅샷을 읽어오는 판독기 모듈입니다.
pub mod markdown;

/// Markdown 원문을 검색용 파생 데이터로 변환하는 tolerant parser입니다.
pub mod markdown_projection;

/// Markdown 원본과 `SQLite` projection 사이의 incremental sync 및 reconciliation입니다.
pub mod index_sync;

/// 파일 시스템에 마크다운 문서를 배타적으로 생성하거나 원자적으로 수정 교체하는 작성기 모듈입니다.
pub mod markdown_writer;

/// Knowledge Object의 보호된 opaque evidence projection을 저장하는 별도 `SQLite` adapter입니다.
pub mod object_index;

/// 보호 인덱스와 application retrieval contract를 연결하는 adapter입니다.
pub mod object_index_retrieval_source;

/// Vault key의 non-secret lifecycle metadata와 active pointer를 저장하는 adapter입니다.
pub mod key_metadata_store;

/// active Vault의 stable identity와 local token locator를 durable하게 저장합니다.
pub mod vault_identity_store;

/// 보호 payload codec과 secure key provider가 공유하는 infrastructure 경계입니다.
pub mod protected_payload;

/// 플랫폼별 네이티브 비밀 저장소(Linux `0700`/`0600`·AEAD 키스토어, Windows Credential Manager)입니다.
mod native_secret_store;

/// Windows Credential Manager와 Linux 전용 private keystore에서 Vault key를 읽는 provider입니다.
pub mod os_keyring;

/// `KnowledgeOS` 프로세스 간 file lock으로 keyring write를 직렬화하는 create-only adapter입니다.
pub mod guarded_os_keyring_store;

/// 별도 OS credential namespace에서 local provisioning authentication token을 bootstrap합니다.
pub mod local_provisioning_token_store;

/// Unix 계열 native launcher에 one-time session handoff를 전달하는 private IPC adapter입니다.
#[cfg(unix)]
pub mod local_session_handoff_ipc;

/// OS CSPRNG에서 zeroizing 256-bit key material을 생성합니다.
pub mod os_random_key_generator;

/// provisioning challenge에 사용할 OS CSPRNG adapter입니다.
pub mod os_random_challenge_generator;

/// 보호 payload를 XChaCha20-Poly1305 authenticated envelope로 변환하는 codec입니다.
pub mod aead_payload_codec;

/// 재생성 가능한 `SQLite` FTS5 검색 projection의 schema 및 lifecycle 어댑터입니다.
pub mod search_index;

/// Local-first 양방향 동기화의 중앙·로컬 영속 상태(`sync-state.sqlite`) 저장소입니다.
pub mod sync_store;

/// Vault 내부 디렉터리의 직계 자식 노드만 조회하는 lazy tree 파일시스템 어댑터 모듈입니다.
pub mod tree;

/// 마크다운 저장소(Vault)의 물리적 루트 검증, 바운더리 체크, 심볼릭 링크 보안 격리를 수행하는 핵심 모듈입니다.
pub mod vault;

/// 폴더 생성, 이동·이름 변경(링크 자동 갱신 포함), `_trash/` 이동·복원을 담당합니다.
pub mod vault_ops;
