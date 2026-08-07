//! HTTP와 infrastructure 사이에서 use case를 조립하는 application service입니다.

/// Markdown 원본 쓰기와 재생성 가능한 검색 projection 갱신을 조립합니다.
pub mod indexed_markdown_writer;

/// secure key 생성·검증과 metadata publish/rotation을 조립합니다.
pub mod key_lifecycle_service;

/// 검색 근거에 scope와 민감정보 policy를 적용해 context를 조립합니다.
pub mod retrieval_service;
