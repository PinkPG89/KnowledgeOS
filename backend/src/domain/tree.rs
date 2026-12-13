use std::time::SystemTime;

use crate::domain::path::CanonicalPath;

/// 한 디렉터리의 직계 자식(Direct Children) 목록만 지연 로딩(Lazy Loading)한 결과 데이터 구조체입니다.
#[derive(Debug, Eq, PartialEq)]
pub struct DirectoryListing {
    /// 조회된 디렉터리의 상대 경로입니다. `None`인 경우 지식 저장소의 최상위 루트 디렉터리를 가리킵니다.
    pub path: Option<CanonicalPath>,
    /// 해당 디렉터리 바로 아래에 존재하는 자식 노드(폴더 및 마크다운 파일)들의 목록입니다.
    pub entries: Vec<TreeEntry>,
}

/// 프론트엔드 사이드바의 파일 트리 등에 표시될 단일 자식 노드(디렉터리 혹은 마크다운 파일) 정보 엔티티입니다.
#[derive(Debug, Eq, PartialEq)]
pub struct TreeEntry {
    /// 자식 노드의 종류 (폴더 디렉터리 또는 일반 마크다운 파일)
    pub kind: TreeEntryKind,
    /// 디스크 상의 실제 파일명 혹은 폴더명 (예: `readme.md`, `projects`)
    pub name: String,
    /// 지식 저장소 루트를 기준으로 한 해당 항목의 고유 가상 상대 경로 (예: `projects/readme.md`)
    pub path: CanonicalPath,
    /// 파일일 경우 바이트 용량 크기이며, 디렉터리(폴더)일 경우에는 `None`이 할당됩니다.
    pub size: Option<u64>,
    /// 운영체제 파일 시스템상에 기록된 최종 수정/저장 표준 시각입니다.
    pub modified_at: SystemTime,
}

/// 디렉터리 트리 자식 노드의 종류를 구별하는 열거형입니다.
///
/// ## 타입 안정성 및 정렬 최적화
/// 문자열 비교 대신 이넘(Enum) 타입을 사용하여 JSON 변환 시 타입 명확성을 제공하고,
/// 디렉터리 우선 노출 등의 정렬(sorting) 조건 처리를 쉽고 빠르며 안전하게 만듭니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TreeEntryKind {
    /// 하위 계층을 가질 수 있는 폴더(디렉터리)
    Directory,
    /// 지식 노트 본문을 담고 있는 일반 마크다운 파일
    File,
}
