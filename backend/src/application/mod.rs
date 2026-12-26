//! HTTP와 infrastructure 사이에서 use case를 조립하는 application service입니다.

/// Markdown 원본 쓰기와 재생성 가능한 검색 projection 갱신을 조립합니다.
pub mod indexed_markdown_writer;

/// secure key 생성·검증과 metadata publish/rotation을 조립합니다.
pub mod key_lifecycle_service;

/// Non-secret key metadata에서 active pointer와 review-required 상태를 계산합니다.
pub mod key_lifecycle_status;

/// Secure key 변경을 외부 효과 이전부터 추적하는 durable operation journal 계약입니다.
pub mod key_operation_journal;

/// Immutable terminal key-operation audit event 조회 계약입니다.
pub mod key_operation_audit;

/// Exact secure-key probe와 명시 승인 기반 interrupted operation reconciliation입니다.
pub mod key_operation_reconciliation;

/// 인증된 local caller에게 단발성 native key 작업 승인을 발급합니다.
pub mod key_provisioning_challenge;

/// native key 변경 전에 소비해야 하는 명시적 사용자 승인 contract입니다.
pub mod key_provisioning_approval;

/// 장기 token과 분리된 one-time native-to-browser session handoff를 관리합니다.
pub mod local_session_handoff;

/// Trusted native 경로에서 secret 반환 없이 local provisioning credential을 초기화합니다.
pub mod local_provisioning_bootstrap;

/// Local provisioning authentication token의 blocking read port입니다.
pub mod local_provisioning_token;

/// 검색 근거에 scope와 민감정보 policy를 적용해 context를 조립합니다.
pub mod retrieval_service;

/// AI/MCP 소비 경로(search·fetch·초안)에 일관된 민감정보 마스킹과 비신뢰 자료 신뢰 경계를 적용합니다.
pub mod memory_governance;

/// 웹 계정, Markdown 경로 권한과 브라우저 세션을 관리합니다.
pub mod web_access;
