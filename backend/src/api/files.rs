use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::FormatItem, macros::format_description};

use crate::{
    domain::{document::MarkdownDocument, path::MarkdownPath},
    state::AppState,
};

use super::{error::ApiError, web_session::AuthenticatedWebRequest};

/// RFC3339 표준 규격에 밀리초 및 UTC 타임존('Z') 정보를 정밀 기입하도록 설계된 날짜 문자열 포맷팅 정보 상수입니다.
const RFC3339_MILLISECONDS: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z");

/// 파일 조작 및 조회 API의 라우터 매핑 설정을 빌드합니다.
pub fn router() -> Router<AppState> {
    // `{*path}`는 Axum의 와일드카드(Wildcard) 경로 매치 규칙입니다.
    // 슬래시('/') 기호가 여러 번 중첩되어 유입되는 하위 폴더 트리 구조(예: projects/knowledgeos/readme.md)의
    // 파일 경로 전체를 가로채어 하나의 문자열로 일관되게 수용할 수 있게 돕습니다.
    Router::new().route(
        "/{*path}",
        get(read_file)
            .put(update_file)
            .delete(super::vault_ops::trash_file),
    )
}

/// 마크다운 문서 신규 생성을 위한 HTTP 요청 본문 구조체입니다.
#[derive(Debug, Deserialize)]
struct CreateFileRequest {
    /// 새로 생성할 마크다운 파일의 가상 상대 경로 (예: `projects/new-note.md`)
    path: String,
    /// 파일에 저장될 텍스트 내용
    content: String,
}

/// 마크다운 문서 내용 수정을 위한 HTTP 요청 본문 구조체입니다.
#[derive(Debug, Deserialize)]
struct UpdateFileRequest {
    /// 수정하여 기록할 새로운 텍스트 내용
    content: String,
    /// 낙관적 동시성 제어(OCC)를 위해 클라이언트가 최종 확인했던 문서의 SHA-256 해시값 (예: "sha256:...")
    base_hash: String,
}

/// 마크다운 파일을 신규 생성하는 비동기 HTTP POST 핸들러입니다.
///
/// ## 비동기 입출력 스레드 격리 (`tokio::task::spawn_blocking`)
/// 파일 생성 작업 또한 동기식 파일 쓰기 및 디스크 동기화(`fsync`) 작업을 포함하는 블로킹 작업이므로,
/// Axum의 경량 비동기 스레드를 보호하기 위해 별도 스레드 풀로 작업을 격리해 실행합니다.
pub(super) async fn create_file(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Body,
) -> Result<(StatusCode, Json<FileResponse>), ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let maximum = state.config.max_markdown_bytes;
    // 1. 요청 크기 제한을 적용하여 JSON 요청 바디를 역직렬화합니다.
    let request: CreateFileRequest = parse_json_body(body, maximum).await?;
    // 2. 도메인 정책 규칙에 맞게 가상 상대 마크다운 경로를 파싱 및 검증합니다.
    let path = MarkdownPath::parse(&request.path)?;
    if !access.includes_file(&path) {
        return Err(ApiError::web_access_denied());
    }
    let writer = state.markdown_writer.clone();

    // 3. 파일 생성 작업을 블로킹 전용 스레드에서 배타적/안전하게 실행합니다.
    let document = tokio::task::spawn_blocking(move || writer.create(&path, request.content))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_write)?;

    // 4. 성공 시 HTTP 201 Created 코드와 함께 생성된 문서 정보 구조체를 JSON으로 반환합니다.
    Ok((StatusCode::CREATED, Json(FileResponse::try_from(document)?)))
}

/// 기존 마크다운 파일의 내용을 수정하는 비동기 HTTP PUT 핸들러입니다.
///
/// ## 낙관적 동시성 제어 (Optimistic Concurrency Control, OCC)
/// 클라이언트가 보낸 `base_hash`와 디스크 상의 최신 문서 해시를 비교하여,
/// 다른 편집자의 최근 작업 내용을 실수로 덮어쓰는 동시성 충돌을 사전에 방지합니다.
async fn update_file(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(raw_path): Path<String>,
    body: Body,
) -> Result<Json<FileResponse>, ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let maximum = state.config.max_markdown_bytes;
    // 1. 요청 크기 제한을 적용하여 JSON 요청 바디를 역직렬화합니다.
    let request: UpdateFileRequest = parse_json_body(body, maximum).await?;
    // 2. 가상 상대 마크다운 경로를 파싱 및 검증합니다.
    let path = MarkdownPath::parse(&raw_path)?;
    if !access.includes_file(&path) {
        return Err(ApiError::web_access_denied());
    }
    // 3. 제시된 base_hash가 유효한 SHA-256 형태인지 정규식 성격의 패턴 매칭으로 검사합니다.
    if !is_valid_sha256_hash(&request.base_hash) {
        return Err(ApiError::invalid_base_hash());
    }
    let writer = state.markdown_writer.clone();

    // 4. 원자적 파일 교체(임시 파일 쓰기 후 rename) 작업을 블로킹 전용 스레드에서 실행합니다.
    let document = tokio::task::spawn_blocking(move || {
        writer.update(&path, request.content, &request.base_hash)
    })
    .await
    .map_err(|error| ApiError::task_failure(&error))?
    .map_err(ApiError::from_update)?;

    // 5. 성공 시 수정된 최신 문서 정보 구조체를 JSON으로 반환합니다.
    Ok(Json(FileResponse::try_from(document)?))
}

/// HTTP 요청 본문(Body)을 수신하고 용량 한도를 넘지 않는지 검증한 뒤 JSON으로 파싱합니다.
///
/// ## 요청 본문 버퍼링 제한 정책
/// - 본문의 원시 바이트 크기는 설정된 최대 마크다운 바이트 수의 약 6배에 64KB의 버퍼를 더한 값으로 상한선을 둡니다.
/// - 이를 통해 악의적으로 엄청난 크기의 페이로드를 실어 보내 메모리를 고갈시키려는 서비스 거부 공격(DoS)을 방지합니다.
async fn parse_json_body<T: DeserializeOwned>(body: Body, maximum: u64) -> Result<T, ApiError> {
    let body_limit = usize::try_from(maximum)
        .unwrap_or(usize::MAX)
        .saturating_mul(6)
        .saturating_add(64 * 1024);
    let bytes = to_bytes(body, body_limit)
        .await
        .map_err(|error| ApiError::request_too_large(&error, maximum))?;
    serde_json::from_slice(&bytes).map_err(|error| ApiError::invalid_request(&error))
}

/// 전달받은 문자열이 "sha256:" 접두사를 포함하고 그 뒤에 64자리의 16진수 문자(hex digest)가 따르는지 검증합니다.
fn is_valid_sha256_hash(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// 클라이언트가 보낸 마크다운 파일 경로를 읽어 JSON 포맷으로 돌려주는 비동기 HTTP GET 핸들러입니다.
async fn read_file(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    // Axum이 보관 중인 읽기 전용 상태 구조체를 추출(Extract)합니다.
    State(state): State<AppState>,
    // 와일드카드 경로 문자열을 획득합니다.
    Path(raw_path): Path<String>,
) -> Result<Json<FileResponse>, ApiError> {
    // 1. 도메인 유효성 검사 규칙을 사용해 안전하고 규칙에 부합하는 마크다운 파일 경로인지 파싱합니다.
    let path = MarkdownPath::parse(&raw_path)?;
    if !access.includes_file(&path) {
        return Err(ApiError::web_access_denied());
    }
    let reader = state.markdown_reader.clone();

    // 2. 디스크에서 마크다운 파일을 정적 스냅샷으로 판독합니다.
    //
    // ## 비동기 입출력 스레드 격리 (`tokio::task::spawn_blocking`)
    // 운영체제(OS)의 디스크 파일 조작은 일반적으로 동기식(blocking) 시스템 콜로 구동됩니다.
    // 만약 비동기 이벤트 루프 스레드 상에서 디스크 I/O를 직접 돌리면 해당 스레드가 멈추어(Block) 웹 서버 성능이 급전직하합니다.
    // 이를 피하고자, 블로킹 전용 독립 스레드 풀에서 동기식 I/O를 실행하도록 격리해 줌으로써 고성능 비동기 구동을 보호합니다.
    let document = tokio::task::spawn_blocking(move || reader.read(&path))
        .await
        // 스레드 조인 실패(JoinError) 대응 매핑
        .map_err(|error| ApiError::task_failure(&error))?
        // 판독기 내부 유효성/보안 필터 에러 매핑
        .map_err(ApiError::from_read)?;

    // 3. 읽어 들인 도메인 문서 엔티티를 프론트엔드가 요구하는 JSON 응답 데이터 규격으로 최종 전환하여 반환합니다.
    Ok(Json(FileResponse::try_from(document)?))
}

/// 성공적으로 파일을 판독했을 때 클라이언트 브라우저로 흘려보내는 JSON 응답 규격입니다.
#[derive(Debug, Serialize)]
pub(crate) struct FileResponse {
    /// 가공된 상대 경로 문자열
    path: String,
    /// 안전하게 로드 완료된 마크다운 텍스트 원문
    content: String,
    /// 문서 위변조 및 동시 변경 검증용 SHA256 체크섬 해시 코드
    hash: String,
    /// 문서 크기 (바이트 수)
    size: u64,
    /// ISO8601/RFC3339 밀리초 규격을 준수하는 수정 시간 텍스트
    modified_at: String,
}

/// 도메인 엔티티(`MarkdownDocument`)에서 웹 전송 규격(`ReadFileResponse`)으로
/// 안전하게 타입 형변환을 시도할 수 있도록 `TryFrom` 트레이트를 정의합니다.
impl TryFrom<MarkdownDocument> for FileResponse {
    type Error = ApiError;

    fn try_from(document: MarkdownDocument) -> Result<Self, Self::Error> {
        // 도메인의 원시 시간 정보(`SystemTime`)를 표준 UTC 시간대로 변환한 뒤 포맷 규칙에 맞춰 문자열화합니다.
        let modified_at = OffsetDateTime::from(document.modified_at)
            .format(RFC3339_MILLISECONDS)
            .map_err(|error| {
                tracing::error!(%error, "failed to format Markdown modified time");
                ApiError::internal()
            })?;

        Ok(Self {
            path: document.path.to_string(),
            content: document.content,
            hash: document.hash,
            size: document.size,
            modified_at,
        })
    }
}
