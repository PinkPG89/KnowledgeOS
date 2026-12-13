use axum::{
    Json, Router,
    extract::{Query, State},
    routing::get,
};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::FormatItem, macros::format_description};

use crate::{
    application::web_access::DirectoryAccess,
    domain::{
        path::CanonicalPath,
        tree::{DirectoryListing, TreeEntry, TreeEntryKind},
    },
    state::AppState,
};

use super::{error::ApiError, web_session::AuthenticatedWebRequest};

/// RFC3339 표준 규격에 밀리초 및 UTC 타임존('Z') 정보를 정밀 기입하도록 설계된 날짜 문자열 포맷팅 정보 상수입니다.
const RFC3339_MILLISECONDS: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z");

/// 디렉터리 트리 조회 API의 라우터 매핑 설정을 빌드합니다.
pub fn router() -> Router<AppState> {
    Router::new().route("/tree", get(list_tree))
}

/// 디렉터리 트리 조회를 위한 HTTP 쿼리 스트링 매개변수 구조체입니다.
#[derive(Debug, Default, Deserialize)]
struct TreeQuery {
    /// 조회 대상 디렉터리의 가상 상대 경로 (예: `projects/knowledgeos`)
    /// 생략하거나 빈 문자열일 경우 저장소 루트 디렉터리를 가리킵니다.
    path: Option<String>,
}

/// 특정 디렉터리의 직계 자식 목록을 JSON 형태로 반환하는 비동기 HTTP GET 핸들러입니다.
///
/// ## 비동기 입출력 스레드 격리 (`tokio::task::spawn_blocking`)
/// 파일 시스템의 디렉터리 조회 작업은 블로킹(Blocking) I/O 작업이므로,
/// Axum의 경량 비동기 스레드를 지키기 위해 전용 블로킹 스레드 풀에서 동기식 I/O 연산을 비동기로 위임 실행합니다.
async fn list_tree(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Query(query): Query<TreeQuery>,
) -> Result<Json<TreeResponse>, ApiError> {
    // 1. 쿼리 스트링으로 넘어온 경로 문자열을 도메인 규칙에 맞게 CanonicalPath로 변환 및 유효성 검사합니다.
    let directory = query
        .path
        .filter(|path| !path.is_empty())
        .map(|path| CanonicalPath::parse(&path))
        .transpose()?;

    match access.directory_access(directory.as_ref()) {
        DirectoryAccess::List => {}
        DirectoryAccess::Denied => return Err(ApiError::web_access_denied()),
        DirectoryAccess::ShowChild(name) => {
            return Ok(Json(TreeResponse::scoped_ancestor(
                directory.as_ref(),
                name,
            )));
        }
    }

    let reader = state.tree_reader.clone();

    // 2. 동기식 파일 스캔 I/O 로직을 블로킹 전용 스레드에서 격리 수행합니다.
    let listing = tokio::task::spawn_blocking(move || reader.list(directory.as_ref()))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_tree)?;

    // 3. 도메인 트리 조회 결과를 프론트엔드가 기대하는 JSON 전송용 구조체로 변환하여 응답합니다.
    Ok(Json(TreeResponse::try_from(listing)?))
}

/// 디렉터리 목록 조회의 최종 API JSON 응답 본문 구조체입니다.
#[derive(Debug, Serialize)]
struct TreeResponse {
    /// 조회한 디렉터리의 가상 상대 경로
    path: String,
    /// 디렉터리 하위에 존재하는 직계 자식 노드들의 목록 (정렬 완료된 상태)
    entries: Vec<TreeEntryResponse>,
}

impl TreeResponse {
    fn scoped_ancestor(parent: Option<&CanonicalPath>, name: &str) -> Self {
        let path = parent.map_or_else(|| name.to_owned(), |parent| format!("{parent}/{name}"));
        Self {
            path: parent.map_or_else(String::new, ToString::to_string),
            entries: vec![TreeEntryResponse {
                kind: TreeEntryType::Directory,
                name: name.to_owned(),
                path,
                size: None,
                modified_at: "1970-01-01T00:00:00.000Z".to_owned(),
            }],
        }
    }
}

/// 도메인의 디렉터리 목록 엔티티(`DirectoryListing`)를 HTTP JSON 전송 규격인 `TreeResponse`로 변환합니다.
impl TryFrom<DirectoryListing> for TreeResponse {
    type Error = ApiError;

    fn try_from(listing: DirectoryListing) -> Result<Self, Self::Error> {
        let entries = listing
            .entries
            .into_iter()
            .map(TreeEntryResponse::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            path: listing
                .path
                .map_or_else(String::new, |path| path.to_string()),
            entries,
        })
    }
}

/// 프론트엔드 파일 트리에 표시할 하나의 개별 디렉터리 또는 파일의 JSON 전송 규격입니다.
#[derive(Debug, Serialize)]
struct TreeEntryResponse {
    /// 항목의 종류 (JSON 직렬화 시 "type" 필드명으로 변환되어 "directory" 또는 "file"로 출력됨)
    #[serde(rename = "type")]
    kind: TreeEntryType,
    /// 항목의 파일명 또는 디렉터리명
    name: String,
    /// 항목의 고유 가상 상대 경로
    path: String,
    /// 파일의 경우 바이트 크기 (디렉터리인 경우 JSON 응답에서 제외됨)
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    /// ISO8601/RFC3339 밀리초 규격을 준수하는 수정 시간 텍스트
    modified_at: String,
}

/// 도메인의 자식 노드 엔티티(`TreeEntry`)를 JSON 전송 규격인 `TreeEntryResponse`로 변환합니다.
impl TryFrom<TreeEntry> for TreeEntryResponse {
    type Error = ApiError;

    fn try_from(entry: TreeEntry) -> Result<Self, Self::Error> {
        // Rust의 시스템 시간(`SystemTime`)을 문자열 포맷팅 라이브러리를 사용해 RFC3339 표준 규격으로 가공합니다.
        let modified_at = OffsetDateTime::from(entry.modified_at)
            .format(RFC3339_MILLISECONDS)
            .map_err(|error| {
                tracing::error!(%error, "failed to format tree entry modified time");
                ApiError::internal()
            })?;

        Ok(Self {
            kind: entry.kind.into(),
            name: entry.name,
            path: entry.path.to_string(),
            size: entry.size,
            modified_at,
        })
    }
}

/// JSON 응답 포맷으로 직렬화될 때 소문자로 변환되도록 설정된 자식 노드의 종류 열거형입니다.
#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum TreeEntryType {
    /// 폴더(디렉터리)
    Directory,
    /// 일반 마크다운 파일
    File,
}

/// 도메인의 `TreeEntryKind`를 API의 `TreeEntryType`으로 매핑합니다.
impl From<TreeEntryKind> for TreeEntryType {
    fn from(kind: TreeEntryKind) -> Self {
        match kind {
            TreeEntryKind::Directory => Self::Directory,
            TreeEntryKind::File => Self::File,
        }
    }
}
