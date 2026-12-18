use super::path::MarkdownPath;

/// Markdown 문서 본문에서 추출한 제목과 앵커 정보입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentHeading {
    pub level: u8,
    pub text: String,
    pub anchor: String,
    pub line: usize,
}

/// 문서 내 링크가 작성된 Markdown 문법 종류입니다.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LinkKind {
    Markdown,
    MarkdownImage,
    Wiki,
    WikiEmbed,
}

/// 링크가 가리키는 대상의 종류입니다.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LinkTargetKind {
    Note,
    Attachment,
}

/// 계정 권한 범위 안에서 링크를 해석한 상태입니다.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LinkResolutionStatus {
    Resolved,
    Ambiguous,
    Unresolved,
}

/// 현재 문서에서 나가는 링크와 권한 범위 내 후보 경로 목록입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedLink {
    pub kind: LinkKind,
    pub raw: String,
    pub target: String,
    pub anchor: Option<String>,
    pub label: String,
    pub target_kind: LinkTargetKind,
    pub status: LinkResolutionStatus,
    pub candidates: Vec<String>,
}

/// 현재 문서를 참조하는 다른 허용 문서 정보입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Backlink {
    pub path: String,
    pub title: String,
    pub raw: String,
    pub anchor: Option<String>,
    pub ambiguous: bool,
}

/// 문서 열람 화면이 링크 이동, 동명 선택, 백링크와 첨부 열람에 사용하는 메타데이터입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentMetadata {
    pub path: MarkdownPath,
    pub title: String,
    pub tags: Vec<String>,
    pub headings: Vec<DocumentHeading>,
    pub links: Vec<ResolvedLink>,
    pub backlinks: Vec<Backlink>,
}
