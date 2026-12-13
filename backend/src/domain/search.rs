//! FTS5 검색 질의(SearchQuery) 및 검색 결과(SearchResult) 도메인 엔티티 정의 모듈입니다.

use super::path::{CanonicalPath, MarkdownPath};

/// FTS 문법으로 변환되기 전 검증 완료된 search use case 입력입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchQuery {
    /// 검색 키워드 텍스트
    pub text: String,
    /// 검색 대상 디렉토리 접두사 필터 (Option)
    pub path_prefix: Option<CanonicalPath>,
    /// 최대 검색 결과 수 제한
    pub limit: u32,
}

/// 재생성 가능한 search projection에서 반환하는 단일 검색 결과입니다.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchResult {
    /// 마크다운 문서 상대 경로
    pub path: MarkdownPath,
    /// 문서 제목
    pub title: String,
    /// 검색어 하이라이트 스니펫
    pub snippet: String,
    /// FTS5 연관성 점수 (Score)
    pub score: f64,
}
