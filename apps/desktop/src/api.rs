use std::{net::SocketAddr, time::Duration};

use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, StatusCode,
    body::Bytes,
    client::conn::http1,
    header::{self, HeaderValue},
};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};
use url::Url;
use zeroize::Zeroizing;

const TIMEOUT: Duration = Duration::from_secs(5);
// 5 MiB of Markdown may expand up to sixfold when escaped in a JSON string.
const RESPONSE_LIMIT: usize = 32 * 1024 * 1024;
const ERROR_RESPONSE_LIMIT: usize = 64 * 1024;
const MAX_PATH_BYTES: usize = 1_024;
const MAX_SEGMENT_BYTES: usize = 255;
const SESSION_COOKIE: &str = "knowledgeos-web";
const ACCOUNT_HEADER: &str = "x-knowledgeos-account";
const SHA256_HEADER: &str = "x-content-sha256";

use crate::drafts::sha256_prefixed;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    Reader,
    Editor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Directory,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Entry {
    #[serde(rename = "type")]
    pub kind: Kind,
    pub path: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Directory {
    pub path: String,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Document {
    pub path: String,
    pub content: String,
    pub hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Match {
    pub path: String,
    pub title: String,
    pub snippet: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Heading {
    pub level: u8,
    pub text: String,
    pub anchor: String,
    pub line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkKind {
    Markdown,
    MarkdownImage,
    Wiki,
    WikiEmbed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkTargetKind {
    Note,
    Attachment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkStatus {
    Resolved,
    Ambiguous,
    Unresolved,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct ResolvedLink {
    pub kind: LinkKind,
    pub raw: String,
    pub target: String,
    #[serde(default)]
    pub anchor: Option<String>,
    pub label: String,
    pub target_kind: LinkTargetKind,
    pub status: LinkStatus,
    pub candidates: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Backlink {
    pub path: String,
    pub title: String,
    pub raw: String,
    #[serde(default)]
    pub anchor: Option<String>,
    pub ambiguous: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct DocumentMetadata {
    pub path: String,
    pub title: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub headings: Vec<Heading>,
    #[serde(default)]
    pub links: Vec<ResolvedLink>,
    #[serde(default)]
    pub backlinks: Vec<Backlink>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AttachmentData {
    pub path: String,
    pub content_type: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct UpdatedLink {
    pub path: String,
    pub rewrites: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct MoveResult {
    pub from: String,
    pub to: String,
    pub kind: String,
    #[serde(default)]
    pub updated_links: Vec<UpdatedLink>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct TrashResult {
    pub path: String,
    pub trashed_path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct TrashEntry {
    pub trashed_path: String,
    pub original_path: String,
    pub trashed_date: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct RestoreResult {
    pub trashed_path: String,
    pub restored_path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct GroundedCitation {
    pub source_kind: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub object_id: Option<String>,
    pub title: String,
    pub snippet: String,
    pub hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct GroundedDraft {
    pub query: String,
    pub title: String,
    #[serde(default)]
    pub citations: Vec<GroundedCitation>,
    pub draft_markdown: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct ObjectSummary {
    pub object_id: String,
    pub object_type: String,
    pub revision: u64,
    pub title: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub manifest_hash: String,
    pub original_blob_id: String,
    pub original_size_bytes: u64,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct InkCanvasView {
    pub width_um: f32,
    pub height_um: f32,
    #[serde(default)]
    pub background: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct InkBrushView {
    pub color: String,
    pub size_um: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct InkSampleView {
    pub x_um: f32,
    pub y_um: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct InkStrokeView {
    pub stroke_id: String,
    pub tool: String,
    pub brush: InkBrushView,
    #[serde(default)]
    pub samples: Vec<InkSampleView>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct InkLayerView {
    pub layer_id: String,
    pub visible: bool,
    #[serde(default)]
    pub strokes: Vec<InkStrokeView>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct InkDocumentView {
    pub canvas: InkCanvasView,
    #[serde(default)]
    pub layers: Vec<InkLayerView>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct ObjectDetail {
    pub object: ObjectSummary,
    #[serde(default)]
    pub ink_document: Option<InkDocumentView>,
}

#[derive(Serialize)]
struct GroundedDraftRequest<'a> {
    query: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
}

#[derive(Serialize)]
struct AcceptDraftRequest<'a> {
    path: &'a str,
    content: &'a str,
    citations: &'a [String],
}

#[derive(Deserialize)]
struct ObjectListResponse {
    objects: Vec<ObjectSummary>,
}

#[derive(Deserialize)]
struct CreateDirectoryResponse {
    path: String,
}

#[derive(Deserialize)]
struct TrashListResponse {
    entries: Vec<TrashEntry>,
}

#[derive(Serialize)]
struct CreateDirectoryRequest<'a> {
    path: &'a str,
}

#[derive(Serialize)]
struct MoveRequest<'a> {
    from: &'a str,
    to: &'a str,
}

#[derive(Serialize)]
struct RestoreTrashRequest<'a> {
    trashed_path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_path: Option<&'a str>,
}

#[derive(Deserialize)]
struct Matches {
    results: Vec<Match>,
}

#[derive(Deserialize)]
struct Session {
    id: String,
    role: Role,
    root: String,
}

#[derive(Serialize)]
struct Credentials<'a> {
    id: &'a str,
    token: &'a str,
}

#[derive(Serialize)]
struct CreateFile<'a> {
    path: &'a str,
    content: &'a str,
}

#[derive(Serialize)]
struct UpdateFile<'a> {
    content: &'a str,
    base_hash: &'a str,
}

#[derive(Deserialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Deserialize)]
struct ErrorBody {
    code: String,
    #[serde(default)]
    details: Option<ErrorDetails>,
}

#[derive(Deserialize)]
struct ErrorDetails {
    current_hash: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Address,
    Connection,
    Timeout,
    LoginRequired,
    Forbidden,
    Conflict { current_hash: Option<String> },
    AlreadyExists,
    InvalidPath,
    Http(StatusCode),
    Response,
    LocalCore(String),
}

pub(crate) struct Api {
    origin: Url,
    session: Session,
    cookie: HeaderValue,
}

impl Api {
    pub(crate) fn server_origin(&self) -> &Url {
        &self.origin
    }

    pub(crate) fn session_cookie(&self) -> &HeaderValue {
        &self.cookie
    }

    pub(crate) fn account_id(&self) -> &str {
        &self.session.id
    }

    pub async fn login(address: &str, id: &str, token: &str) -> Result<Self, Error> {
        let origin = server_origin(address)?;
        let url = endpoint(&origin, &["web", "session"]);
        let mut body = Zeroizing::new(Vec::new());
        serde_json::to_writer(&mut *body, &Credentials { id, token })
            .map_err(|_| Error::Response)?;
        let req = request(Method::POST, &url)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, url.origin().ascii_serialization())
            .body(Full::new(Bytes::from_owner(body)))
            .map_err(|_| Error::Response)?;
        let (headers, body) = exchange(&origin, req).await?;
        let session: Session = decode(&body)?;
        if session.id != id {
            return Err(Error::Response);
        }
        let expected_cookie = if origin.scheme() == "https" {
            "__Host-knowledgeos-web"
        } else {
            SESSION_COOKIE
        };
        let mut cookies = headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok()?.split(';').next())
            .filter(|pair| {
                pair.split_once('=')
                    .is_some_and(|(name, value)| name == expected_cookie && !value.is_empty())
            });
        let mut cookie = HeaderValue::from_str(cookies.next().ok_or(Error::Response)?)
            .map_err(|_| Error::Response)?;
        if cookies.next().is_some() {
            return Err(Error::Response);
        }
        cookie.set_sensitive(true);
        Ok(Self {
            origin,
            session,
            cookie,
        })
    }

    pub fn origin(&self) -> String {
        self.origin.origin().ascii_serialization()
    }

    pub fn account(&self) -> &str {
        &self.session.id
    }

    pub fn can_edit(&self) -> bool {
        self.session.role == Role::Editor
    }

    pub fn root(&self) -> &str {
        &self.session.root
    }

    pub async fn directory(&self, path: &str) -> Result<Directory, Error> {
        let mut url = endpoint(&self.origin, &["tree"]);
        url.query_pairs_mut().append_pair("path", path);
        let directory: Directory = self.get(url).await?;
        if directory.path != path {
            return Err(Error::Response);
        }
        Ok(directory)
    }

    pub async fn document(&self, path: &str) -> Result<Document, Error> {
        let url = document_endpoint(&self.origin, path)?;
        let document: Document = self.get(url).await?;
        if document.path != path || !is_valid_sha256_hash(&document.hash) {
            return Err(Error::Response);
        }
        Ok(document)
    }

    pub async fn create_document(&self, path: &str, content: &str) -> Result<Document, Error> {
        let url = endpoint(&self.origin, &["files"]);
        let document: Document = self
            .send_json(Method::POST, &url, &CreateFile { path, content })
            .await?;
        if document.path != path || !is_valid_sha256_hash(&document.hash) {
            return Err(Error::Response);
        }
        Ok(document)
    }

    pub async fn update_document(
        &self,
        path: &str,
        content: &str,
        base_hash: &str,
    ) -> Result<Document, Error> {
        if !is_valid_sha256_hash(base_hash) {
            return Err(Error::Response);
        }
        let url = document_endpoint(&self.origin, path)?;
        let document: Document = self
            .send_json(Method::PUT, &url, &UpdateFile { content, base_hash })
            .await?;
        if document.path != path || !is_valid_sha256_hash(&document.hash) {
            return Err(Error::Response);
        }
        Ok(document)
    }

    pub async fn search(&self, query: &str) -> Result<Vec<Match>, Error> {
        let mut url = endpoint(&self.origin, &["search"]);
        url.query_pairs_mut().append_pair("q", query);
        Ok(self.get::<Matches>(url).await?.results)
    }

    pub async fn metadata(&self, path: &str) -> Result<DocumentMetadata, Error> {
        let url = path_endpoint(&self.origin, "metadata", path)?;
        let metadata: DocumentMetadata = self.get(url).await?;
        if metadata.path != path {
            return Err(Error::Response);
        }
        Ok(metadata)
    }

    pub async fn attachment(&self, path: &str) -> Result<AttachmentData, Error> {
        let url = path_endpoint(&self.origin, "attachments", path)?;
        let req = self
            .authenticated(Method::GET, &url)
            .body(Full::default())
            .map_err(|_| Error::Response)?;
        let (headers, body) = exchange(&self.origin, req).await?;
        let content_type = headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        let bytes = body.to_vec();
        let computed_sha256 = sha256_prefixed(&bytes);
        if let Some(header_sha256) = headers
            .get(SHA256_HEADER)
            .and_then(|value| value.to_str().ok())
            && header_sha256 != computed_sha256
        {
            return Err(Error::Response);
        }
        Ok(AttachmentData {
            path: path.to_owned(),
            content_type,
            sha256: computed_sha256,
            bytes,
        })
    }

    pub async fn logout(&self) -> Result<(), Error> {
        let url = endpoint(&self.origin, &["web", "session"]);
        let req = self
            .authenticated(Method::DELETE, &url)
            .header(header::ORIGIN, url.origin().ascii_serialization())
            .body(Full::default())
            .map_err(|_| Error::Response)?;
        exchange(&self.origin, req).await?;
        Ok(())
    }

    pub async fn create_directory(&self, path: &str) -> Result<String, Error> {
        let url = endpoint(&self.origin, &["directories"]);
        let created: CreateDirectoryResponse = self
            .send_json(Method::POST, &url, &CreateDirectoryRequest { path })
            .await?;
        Ok(created.path)
    }

    pub async fn move_entry(&self, from: &str, to: &str) -> Result<MoveResult, Error> {
        let url = endpoint(&self.origin, &["move"]);
        self.send_json(Method::POST, &url, &MoveRequest { from, to })
            .await
    }

    pub async fn trash_document(&self, path: &str) -> Result<TrashResult, Error> {
        let url = document_endpoint(&self.origin, path)?;
        let req = self
            .authenticated(Method::DELETE, &url)
            .header(header::ORIGIN, url.origin().ascii_serialization())
            .body(Full::default())
            .map_err(|_| Error::Response)?;
        let (_, body) = exchange(&self.origin, req).await?;
        decode(&body)
    }

    pub async fn list_trash(&self) -> Result<Vec<TrashEntry>, Error> {
        let url = endpoint(&self.origin, &["trash"]);
        Ok(self.get::<TrashListResponse>(url).await?.entries)
    }

    pub async fn restore_trash(
        &self,
        trashed_path: &str,
        target_path: Option<&str>,
    ) -> Result<RestoreResult, Error> {
        let url = endpoint(&self.origin, &["trash", "restore"]);
        self.send_json(
            Method::POST,
            &url,
            &RestoreTrashRequest {
                trashed_path,
                target_path,
            },
        )
        .await
    }

    pub async fn generate_ai_draft(
        &self,
        query: &str,
        title: Option<&str>,
    ) -> Result<GroundedDraft, Error> {
        let url = endpoint(&self.origin, &["ai", "drafts"]);
        self.send_json(Method::POST, &url, &GroundedDraftRequest { query, title })
            .await
    }

    pub async fn accept_ai_draft(
        &self,
        path: &str,
        content: &str,
        citations: &[String],
    ) -> Result<Document, Error> {
        let url = endpoint(&self.origin, &["ai", "drafts", "accept"]);
        let document: Document = self
            .send_json(
                Method::POST,
                &url,
                &AcceptDraftRequest {
                    path,
                    content,
                    citations,
                },
            )
            .await?;
        if document.path != path || !is_valid_sha256_hash(&document.hash) {
            return Err(Error::Response);
        }
        Ok(document)
    }

    pub async fn list_objects(&self) -> Result<Vec<ObjectSummary>, Error> {
        let url = endpoint(&self.origin, &["objects"]);
        Ok(self.get::<ObjectListResponse>(url).await?.objects)
    }

    pub async fn get_object(&self, object_id: &str) -> Result<ObjectDetail, Error> {
        let url = path_endpoint(&self.origin, "objects", object_id)?;
        self.get(url).await
    }

    async fn get<T: DeserializeOwned>(&self, url: Url) -> Result<T, Error> {
        let req = self
            .authenticated(Method::GET, &url)
            .body(Full::default())
            .map_err(|_| Error::Response)?;
        let (_, body) = exchange(&self.origin, req).await?;
        decode(&body)
    }

    async fn send_json<B: Serialize, T: DeserializeOwned>(
        &self,
        method: Method,
        url: &Url,
        payload: &B,
    ) -> Result<T, Error> {
        let body = serde_json::to_vec(payload).map_err(|_| Error::Response)?;
        let req = self
            .authenticated(method, url)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, url.origin().ascii_serialization())
            .body(Full::new(Bytes::from(body)))
            .map_err(|_| Error::Response)?;
        let (_, response) = exchange(&self.origin, req).await?;
        decode(&response)
    }

    fn authenticated(&self, method: Method, url: &Url) -> hyper::http::request::Builder {
        request(method, url)
            .header(header::COOKIE, self.cookie.clone())
            .header(ACCOUNT_HEADER, &self.session.id)
    }
}

pub(crate) fn is_valid_sha256_hash(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

pub(crate) fn normalize_new_note_path(directory: &str, raw_name: &str) -> Result<String, Error> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('%')
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_control)
        || trimmed.starts_with('.')
    {
        return Err(Error::InvalidPath);
    }
    let file_name = if trimmed.ends_with(".md") {
        trimmed.to_owned()
    } else if let Some((_, ext)) = trimmed.rsplit_once('.')
        && ext.eq_ignore_ascii_case("md")
    {
        return Err(Error::InvalidPath);
    } else {
        format!("{trimmed}.md")
    };
    if file_name.len() > MAX_SEGMENT_BYTES {
        return Err(Error::InvalidPath);
    }
    let path = if directory.is_empty() {
        file_name
    } else {
        format!("{directory}/{file_name}")
    };
    if path.len() > MAX_PATH_BYTES {
        return Err(Error::InvalidPath);
    }
    Ok(path)
}

pub(crate) fn normalize_new_directory_path(
    directory: &str,
    raw_name: &str,
) -> Result<String, Error> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('%')
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_control)
        || trimmed.starts_with('.')
        || trimmed.len() > MAX_SEGMENT_BYTES
    {
        return Err(Error::InvalidPath);
    }
    let path = if directory.is_empty() {
        trimmed.to_owned()
    } else {
        format!("{directory}/{trimmed}")
    };
    if path.len() > MAX_PATH_BYTES {
        return Err(Error::InvalidPath);
    }
    Ok(path)
}

fn server_origin(address: &str) -> Result<Url, Error> {
    let address = address.trim();
    if let Ok(socket) = address.parse::<SocketAddr>() {
        if !socket.ip().is_loopback() || socket.port() == 0 {
            return Err(Error::Address);
        }
        return Url::parse(&format!("http://{socket}/")).map_err(|_| Error::Address);
    }
    let origin = Url::parse(address).map_err(|_| Error::Address)?;
    if origin.scheme() != "https"
        || origin.host().is_none()
        || !origin.username().is_empty()
        || origin.password().is_some()
        || origin.port() == Some(0)
        || origin.path() != "/"
        || origin.query().is_some()
        || origin.fragment().is_some()
    {
        return Err(Error::Address);
    }
    Ok(origin)
}

pub(crate) fn endpoint(origin: &Url, segments: &[&str]) -> Url {
    let mut url = origin.clone();
    url.set_path("/api/");
    url.path_segments_mut()
        .expect("HTTP URL")
        .pop_if_empty()
        .extend(segments);
    url
}

fn document_endpoint(address: &Url, path: &str) -> Result<Url, Error> {
    path_endpoint(address, "files", path)
}

fn path_endpoint(address: &Url, prefix: &str, path: &str) -> Result<Url, Error> {
    let segments = path.split('/');
    if segments
        .clone()
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(Error::Response);
    }
    let mut url = endpoint(address, &[prefix]);
    url.path_segments_mut().expect("HTTP URL").extend(segments);
    Ok(url)
}

pub(crate) fn request(method: Method, url: &Url) -> hyper::http::request::Builder {
    let path = &url[url::Position::BeforePath..];
    let host = &url[url::Position::BeforeHost..url::Position::AfterPort];
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, host)
        .header(header::CONNECTION, "close")
}

pub(crate) async fn exchange_raw(
    origin: &Url,
    request: Request<Full<Bytes>>,
) -> Result<(StatusCode, hyper::HeaderMap, Bytes), Error> {
    exchange_raw_with_timeout(origin, request, TIMEOUT).await
}

pub(crate) async fn exchange_raw_with_timeout(
    origin: &Url,
    request: Request<Full<Bytes>>,
    timeout: Duration,
) -> Result<(StatusCode, hyper::HeaderMap, Bytes), Error> {
    tokio::time::timeout(timeout, async {
        let host = origin.host().ok_or(Error::Address)?;
        let host = match host {
            url::Host::Domain(host) => host.to_owned(),
            url::Host::Ipv4(host) => host.to_string(),
            url::Host::Ipv6(host) => host.to_string(),
        };
        let port = origin.port_or_known_default().ok_or(Error::Address)?;
        let stream = TcpStream::connect((host.as_str(), port))
            .await
            .map_err(|_| Error::Connection)?;
        if origin.scheme() == "https" {
            let connector = native_tls::TlsConnector::new().map_err(|_| Error::Connection)?;
            let stream = tokio_native_tls::TlsConnector::from(connector)
                .connect(&host, stream)
                .await
                .map_err(|_| Error::Connection)?;
            exchange_stream(stream, request).await
        } else {
            exchange_stream(stream, request).await
        }
    })
    .await
    .map_err(|_| Error::Timeout)?
}

async fn exchange_stream(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    request: Request<Full<Bytes>>,
) -> Result<(StatusCode, hyper::HeaderMap, Bytes), Error> {
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| Error::Connection)?;
    // Dropping the set also cancels the connection when the request times out.
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(connection);
    let response = sender
        .send_request(request)
        .await
        .map_err(|_| Error::Connection)?;
    let status = response.status();
    let (parts, body) = response.into_parts();
    let limit = if status.is_success() {
        RESPONSE_LIMIT
    } else {
        ERROR_RESPONSE_LIMIT
    };
    let body = Limited::new(body, limit).collect().await;
    let bytes = match body {
        Ok(body) => body.to_bytes(),
        Err(_) if !status.is_success() => Bytes::new(),
        Err(_) => return Err(Error::Response),
    };
    Ok((status, parts.headers, bytes))
}

async fn exchange(
    origin: &Url,
    request: Request<Full<Bytes>>,
) -> Result<(hyper::HeaderMap, Bytes), Error> {
    let (status, headers, body) = exchange_raw(origin, request).await?;
    if status.is_success() {
        Ok((headers, body))
    } else {
        Err(classify_http_error(status, Some(&body)))
    }
}

fn classify_http_error(status: StatusCode, body: Option<&[u8]>) -> Error {
    match status {
        StatusCode::UNAUTHORIZED => Error::LoginRequired,
        StatusCode::FORBIDDEN => Error::Forbidden,
        StatusCode::CONFLICT => match body.and_then(|bytes| decode::<ErrorEnvelope>(bytes).ok()) {
            Some(envelope) if envelope.error.code == "write_conflict" => Error::Conflict {
                current_hash: envelope.error.details.and_then(|d| d.current_hash),
            },
            Some(envelope) if envelope.error.code == "file_already_exists" => Error::AlreadyExists,
            _ => Error::Http(status),
        },
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
            match body.and_then(|bytes| decode::<ErrorEnvelope>(bytes).ok()) {
                Some(envelope)
                    if matches!(
                        envelope.error.code.as_str(),
                        "invalid_path" | "not_a_markdown_file"
                    ) =>
                {
                    Error::InvalidPath
                }
                _ => Error::Http(status),
            }
        }
        _ => Error::Http(status),
    }
}

fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(|_| Error::Response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plaintext_transport_stays_on_a_literal_loopback_address() {
        assert!(server_origin("127.0.0.1:3000").is_ok());
        assert!(server_origin("[::1]:3000").is_ok());
        for address in [
            "0.0.0.0:3000",
            "192.168.1.2:3000",
            "localhost:3000",
            "127.0.0.1:0",
        ] {
            assert_eq!(server_origin(address), Err(Error::Address));
        }
        assert!(server_origin("https://notes.example.com").is_ok());
        for address in [
            "http://notes.example.com",
            "https://user:password@notes.example.com",
            "https://notes.example.com/prefix",
            "https://notes.example.com/?query",
        ] {
            assert_eq!(server_origin(address), Err(Error::Address));
        }
    }

    #[test]
    fn document_path_segments_remain_distinct_from_url_syntax() {
        let address = server_origin("127.0.0.1:3000").unwrap();
        let url = document_endpoint(&address, "프로젝트/회의 메모 a?b#c%.md").unwrap();
        assert_eq!(
            url.path(),
            "/api/files/%ED%94%84%EB%A1%9C%EC%A0%9D%ED%8A%B8/%ED%9A%8C%EC%9D%98%20%EB%A9%94%EB%AA%A8%20a%3Fb%23c%25.md"
        );
        assert!(url.query().is_none());
        assert!(url.fragment().is_none());
        assert_eq!(
            document_endpoint(&address, "../note.md"),
            Err(Error::Response)
        );
    }

    #[test]
    fn tree_entries_decode_the_backend_discriminator() {
        let directory: Directory = decode(
            br#"{
            "path":"team",
            "entries":[
                {"type":"directory","path":"team/notes","name":"notes"},
                {"type":"file","path":"team/README.md","name":"README.md","size":8}
            ]
        }"#,
        )
        .unwrap();
        assert_eq!(directory.path, "team");
        assert!(directory.entries[0].kind == Kind::Directory);
        assert!(directory.entries[1].kind == Kind::File);
    }

    #[test]
    fn conflict_and_duplicate_errors_decode_structured_backend_codes() {
        let hash = "a".repeat(64);
        let conflict = format!(
            r#"{{"error":{{"code":"write_conflict","message":"changed","details":{{"path":"a.md","current_hash":"sha256:{hash}"}}}}}}"#
        );
        assert_eq!(
            classify_http_error(StatusCode::CONFLICT, Some(conflict.as_bytes())),
            Error::Conflict {
                current_hash: Some(format!("sha256:{hash}")),
            }
        );
        let exists = br#"{"error":{"code":"file_already_exists","message":"exists"}}"#;
        assert_eq!(
            classify_http_error(StatusCode::CONFLICT, Some(exists)),
            Error::AlreadyExists
        );
        let invalid = br#"{"error":{"code":"not_a_markdown_file","message":"md"}}"#;
        assert_eq!(
            classify_http_error(StatusCode::UNPROCESSABLE_ENTITY, Some(invalid)),
            Error::InvalidPath
        );
    }

    #[test]
    fn new_note_path_supports_korean_and_spaces_and_rejects_unsafe_names() {
        assert_eq!(
            normalize_new_note_path("team/notes", "회의 메모").unwrap(),
            "team/notes/회의 메모.md"
        );
        assert_eq!(
            normalize_new_note_path("", "새 노트.md").unwrap(),
            "새 노트.md"
        );
        for invalid in [
            "",
            "   ",
            ".hidden",
            "../escape",
            "sub/note",
            "a\\b",
            "a%20b",
            "note.MD",
        ] {
            assert_eq!(
                normalize_new_note_path("team/notes", invalid),
                Err(Error::InvalidPath),
                "expected invalid for {invalid:?}"
            );
        }
    }

    #[test]
    fn exchange_raw_with_timeout_enforces_caller_deadline_on_stalled_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // Accept TCP connection without writing an HTTP response, simulating a stalled peer.
        let holder = std::thread::spawn(move || {
            let _accepted = listener.accept();
            std::thread::sleep(Duration::from_millis(500));
        });

        let origin = Url::parse(&format!("http://{addr}")).unwrap();
        let url = endpoint(&origin, &["health"]);
        let req = request(Method::GET, &url)
            .body(Full::new(Bytes::new()))
            .unwrap();

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let err = runtime
            .block_on(exchange_raw_with_timeout(
                &origin,
                req,
                Duration::from_millis(120),
            ))
            .expect_err("stalled server must hit per-request timeout");
        assert_eq!(err, Error::Timeout);
        let _ = holder.join();
    }
}
