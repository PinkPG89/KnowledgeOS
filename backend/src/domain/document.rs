use std::time::SystemTime;

use super::path::MarkdownPath;

/// 파일 시스템에서 일관되게 읽은 단일 Markdown 문서 스냅샷과 무결성 메타데이터입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MarkdownDocument {
    pub path: MarkdownPath,
    pub content: String,
    pub hash: String,
    pub size: u64,
    pub modified_at: SystemTime,
}

/// 문자열이 `sha256:<64-lowercase-hex>` 형식의 유효한 문서 콘텐츠 해시인지 검증합니다.
#[must_use]
pub fn is_valid_sha256_hash(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}
