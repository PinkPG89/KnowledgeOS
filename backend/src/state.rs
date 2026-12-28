use std::{fmt, io, path::Path, sync::Arc};

use crate::{
    application::{
        indexed_markdown_writer::IndexedMarkdownWriter,
        web_access::{HostedAuthStore, LoginRateLimiter, WebAccess, WebAccounts, WebSessions},
    },
    config::AppConfig,
    domain::{
        path::CanonicalPath,
        search::{SearchQuery, SearchResult},
    },
    infrastructure::{
        attachment::AttachmentReader,
        guarded_os_keyring_store::{CredentialBackend, GuardedOsSecretStoreError},
        index_sync::SearchIndexSynchronizer,
        links::VaultLinkResolver,
        markdown::MarkdownReader,
        markdown_writer::MarkdownWriter,
        object_pg::PgObjectStorage,
        object_sqlite::SqliteObjectStorage,
        object_storage::KnowledgeObjectStorage,
        search_index::{SearchIndex, SearchIndexError},
        sync_store::SyncStore,
        tree::TreeReader,
        vault::{VaultError, VaultRoot},
        vault_ops::VaultOrganizer,
    },
    native_provisioning::{NativeProvisioningResources, NativeProvisioningResourcesError},
};

type VaultWriteProbeFn = dyn Fn(&Path) -> io::Result<()> + Send + Sync;

/// `/api/ready`에서 Vault 쓰기 가능 여부를 검증하는 교체 가능한 프로브입니다.
#[derive(Clone)]
pub struct VaultWriteProbe(Arc<VaultWriteProbeFn>);

impl VaultWriteProbe {
    #[must_use]
    pub fn new<F>(probe: F) -> Self
    where
        F: Fn(&Path) -> io::Result<()> + Send + Sync + 'static,
    {
        Self(Arc::new(probe))
    }

    /// 지정된 Vault 디렉터리에 대한 쓰기 프로브를 실행합니다.
    ///
    /// # Errors
    ///
    /// 프로브가 쓰기 장애(권한 거부, 용량 부족, I/O 오류 등)를 감지하면 [`io::Error`]를 반환합니다.
    pub fn check(&self, vault_root: &Path) -> io::Result<()> {
        (self.0)(vault_root)
    }
}

impl fmt::Debug for VaultWriteProbe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VaultWriteProbe(..)")
    }
}

/// HTTP·MCP·IPC 핸들러가 공유하는 검증 완료된 전역 애플리케이션 상태입니다.
#[derive(Clone, Debug)]
pub struct AppState {
    pub(crate) web_sessions: WebSessions,
    /// 호스팅 모드(`KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL`)에서 단건 DB 조회·영속 세션·초대·감사 저장소
    pub hosted_auth: Option<Arc<dyn HostedAuthStore>>,
    /// `(계정 ID, IP)`·계정 단독 Rate Limiter 및 코어 비례 Argon2id 동시성 제한기
    pub(crate) login_rate_limiter: LoginRateLimiter,
    /// 검증 완료된 읽기 전용 전역 설정
    pub config: AppConfig,
    /// 물리적 파일 시스템 경계와 symlink 격리를 강제하는 Vault 루트
    pub vault: VaultRoot,
    /// `/api/ready`에서 기본 파일시스템 쓰기 프로브를 대체할 테스트용 프로브 (선택)
    pub(crate) vault_write_probe: Option<VaultWriteProbe>,
    pub markdown_reader: MarkdownReader,
    /// 허용된 이미지·PDF 첨부파일의 원본 바이트 판독기
    pub attachment_reader: AttachmentReader,
    /// 문서 링크·첨부 후보 해석 및 백링크 계산기
    pub link_resolver: VaultLinkResolver,
    /// 폴더 생성, 이동·이름 변경(링크 갱신 포함) 및 휴지통 복원 서비스
    pub vault_organizer: VaultOrganizer,
    /// 기존 파일을 덮어쓰지 않는 Markdown 생성 서비스
    pub markdown_writer: IndexedMarkdownWriter,
    /// 파일 내용을 읽지 않고 직계 자식 metadata만 조회하는 lazy tree 서비스
    pub tree_reader: TreeReader,
    /// 장애 시 Markdown CRUD와 분리되는 재생성 가능한 검색 projection
    pub search_index: Option<SearchIndex>,
    /// 준비 실패가 Markdown 핵심 기능을 중단시키지 않는 native provisioning resource
    pub native_provisioning: Option<NativeProvisioningResources>,
    /// `PostgreSQL` 또는 `SQLite` 카탈로그와 `BlobStore`·`ObjectStore`를 연결하는 Knowledge Object 저장소 (선택)
    pub object_storage: Option<Arc<dyn KnowledgeObjectStorage>>,
    /// Local-first 양방향 동기화의 영속 상태(`sync-state.sqlite`) 저장소
    pub sync_store: Option<Arc<SyncStore>>,
}

impl AppState {
    /// 설정을 검증하고 단일 활성 Vault와 하위 저장소를 초기화해 `AppState`를 구성합니다.
    ///
    /// # Errors
    ///
    /// Vault 경로를 열거나 검증할 수 없으면 [`VaultError`]를 반환합니다.
    pub fn initialize(config: AppConfig) -> Result<Self, VaultError> {
        Self::initialize_internal(config, None)
    }

    /// 명시적 [`CredentialBackend`]를 주입해 애플리케이션 상태를 초기화합니다.
    ///
    /// 운영 서버는 OS 지원 정책을 적용하는 [`Self::initialize`]를 사용합니다. 이 생성자는
    /// 플랫폼 독립 통합 계약 테스트에서 대역 키 저장소를 주입할 때 사용합니다.
    ///
    /// # Errors
    ///
    /// Vault 경로를 열거나 검증할 수 없으면 [`VaultError`]를 반환합니다.
    pub fn initialize_with_credential_backend(
        config: AppConfig,
        credential_backend: Arc<dyn CredentialBackend>,
    ) -> Result<Self, VaultError> {
        Self::initialize_internal(config, Some(credential_backend))
    }

    /// 명시적 [`KnowledgeObjectStorage`] 구현(`SQLite` 로컬 어댑터, 테스트 대역 등)을 주입합니다.
    #[must_use]
    pub fn with_object_storage(mut self, storage: Arc<dyn KnowledgeObjectStorage>) -> Self {
        self.object_storage = Some(storage);
        self
    }

    /// 호스팅 모드용 영속 인증·계정·초대·감사 저장소([`HostedAuthStore`])를 주입합니다.
    #[must_use]
    pub fn with_hosted_auth(mut self, store: Arc<dyn HostedAuthStore>) -> Self {
        self.hosted_auth = Some(store);
        self
    }

    /// `/api/ready`의 Vault 쓰기 프로브를 대체 구현으로 주입합니다(격리 장애 모의 테스트용).
    #[must_use]
    pub fn with_vault_write_probe<F>(mut self, probe: F) -> Self
    where
        F: Fn(&Path) -> io::Result<()> + Send + Sync + 'static,
    {
        self.vault_write_probe = Some(VaultWriteProbe::new(probe));
        self
    }

    /// 현재 서버 구성이 Vault 쓰기를 필수적으로 요구하는지 반환합니다.
    ///
    /// 호스팅 인증 활성화, 정적 계정 미설정(로컬/기본 모드), 또는 정적 계정에 `editor` 역할이
    /// 포함된 경우 쓰기가 필수입니다. `hosted_auth` 없이 모든 정적 계정이 `reader` 전용일 때만
    /// 읽기 전용 Vault를 정상(ready)으로 허용합니다.
    #[must_use]
    pub fn vault_write_required(&self) -> bool {
        self.hosted_auth.is_some()
            || self.config.web_accounts.is_empty()
            || self.config.web_accounts.has_editor()
    }

    /// 독립/리허설 모드에서 정적 JSON 웹 계정 설정을 반환합니다.
    #[must_use]
    pub fn static_web_accounts(&self) -> &WebAccounts {
        &self.config.web_accounts
    }

    /// 계정 ID의 실시간 활성 권한을 조회합니다.
    ///
    /// 호스팅 모드에서는 캐시 없이 DB 단건 조회로 즉시 비활성화/권한 변경을 반영합니다.
    pub async fn resolve_active_access(&self, account_id: &str) -> Option<WebAccess> {
        if let Some(store) = self.hosted_auth.clone() {
            let id = account_id.to_owned();
            if let Ok(Ok(Some(access))) =
                tokio::task::spawn_blocking(move || store.resolve_active_access(&id)).await
            {
                return Some(access);
            }
            return None;
        }
        self.static_web_accounts().resolve_access(account_id)
    }

    /// Streamable HTTP `/mcp`의 Bearer 자격증명을 검증합니다.
    ///
    /// 호스팅 모드에서는 `api_tokens` 테이블의 Scoped MCP 토큰(`kos_pat_...`)을 우선 검증하고,
    /// 별도 구성된 정적 `WebAccounts` 토큰이 있으면 하위 호환 경로로도 검증합니다.
    pub async fn authenticate_mcp_bearer(
        &self,
        account_id: Option<&str>,
        raw_token: &str,
    ) -> Option<WebAccess> {
        if let Some(store) = self.hosted_auth.clone() {
            let expected = account_id.map(str::to_owned);
            let token = raw_token.to_owned();
            if let Ok(Ok(Some(access))) = tokio::task::spawn_blocking(move || {
                store.authenticate_api_token(expected.as_deref(), &token)
            })
            .await
            {
                return Some(access);
            }
        }
        let id = account_id?;
        self.static_web_accounts().authenticate_token(id, raw_token)
    }

    /// REST·MCP·AI 초안이 공유하는 단일 검색 경로입니다.
    ///
    /// 검색 직전 지정 범위(`scope`)의 외부 디스크 변경을 racy-safe stat 기반으로 증분 반영해
    /// 외부 편집 직후에도 오래된 발췌가 남지 않도록 보장한 뒤, 범위 제한 BM25 검색을 수행합니다.
    ///
    /// # Errors
    ///
    /// 검색 인덱스가 없거나 조회가 실패하면 [`SearchIndexError`]를 반환합니다.
    pub fn search_scoped_fresh(
        &self,
        query: &SearchQuery,
        scope: Option<&CanonicalPath>,
    ) -> Result<Vec<SearchResult>, SearchIndexError> {
        let Some(index) = self.search_index.as_ref() else {
            return Err(SearchIndexError::LifecycleLockPoisoned);
        };
        let sync = SearchIndexSynchronizer::new(
            self.vault.clone(),
            self.config.max_markdown_bytes,
            index.clone(),
        );
        if let Err(error) = sync.reconcile_scope_if_drifted(scope) {
            tracing::warn!(%error, "incremental search scope refresh failed; falling back to indexed snapshot");
        }
        index.search_scoped(query, scope)
    }

    fn initialize_internal(
        config: AppConfig,
        credential_backend: Option<Arc<dyn CredentialBackend>>,
    ) -> Result<Self, VaultError> {
        // VaultRoot를 개방하여 물리 경로를 획득하고 내부 검증을 진행합니다.
        let vault = VaultRoot::open(&config.knowledge_root)?;
        let native_result = match credential_backend {
            Some(backend) => NativeProvisioningResources::prepare_with_credential_backend(
                &config.state_root,
                &vault,
                backend,
            ),
            None => NativeProvisioningResources::prepare(&config.state_root, &vault),
        };
        let native_provisioning = match native_result {
            Ok(resources) => {
                tracing::info!(
                    vault_id = %resources.vault_id(),
                    "native provisioning resources prepared without credential access"
                );
                Some(resources)
            }
            Err(NativeProvisioningResourcesError::Credential(
                GuardedOsSecretStoreError::UnsupportedPlatform,
            )) => {
                tracing::info!(
                    "native OS keyring is unsupported on this platform; protected native key operations remain disabled"
                );
                None
            }
            Err(error) => {
                tracing::error!(
                    %error,
                    "native provisioning unavailable; continuing without native key operations"
                );
                None
            }
        };
        let markdown_reader = MarkdownReader::new(vault.clone(), config.max_markdown_bytes);
        let attachment_reader = AttachmentReader::new(vault.clone(), config.max_attachment_bytes);
        let link_resolver = VaultLinkResolver::new(vault.clone(), config.max_markdown_bytes);
        let raw_markdown_writer = MarkdownWriter::new(vault.clone(), config.max_markdown_bytes);
        let tree_reader = TreeReader::new(vault.clone());
        let (search_index, index_sync) = initialize_search_index(&config, &vault);
        let vault_organizer =
            VaultOrganizer::new(vault.clone(), config.max_markdown_bytes, index_sync.clone());
        let markdown_writer = IndexedMarkdownWriter::new(raw_markdown_writer, index_sync);

        let object_storage = initialize_object_storage(&config);
        let sync_store = initialize_sync_store(&config, &vault);

        tracing::info!(
            configured_path = %vault.configured_path().display(),
            canonical_path = %vault.canonical_path().display(),
            "active Vault initialized"
        );

        Ok(Self {
            web_sessions: WebSessions::default(),
            hosted_auth: None,
            login_rate_limiter: LoginRateLimiter::default(),
            config,
            vault,
            vault_write_probe: None,
            markdown_reader,
            attachment_reader,
            link_resolver,
            vault_organizer,
            markdown_writer,
            tree_reader,
            search_index,
            native_provisioning,
            object_storage,
            sync_store,
        })
    }
}

fn initialize_sync_store(config: &AppConfig, vault: &VaultRoot) -> Option<Arc<SyncStore>> {
    let blobs_root = config.object_root.join("blobs");
    match SyncStore::open(&config.state_root, &blobs_root) {
        Ok(store) => {
            match store.recover_incomplete_local_journals(vault) {
                Ok(report)
                    if report.applied > 0 || report.rolled_back > 0 || report.quarantined > 0 =>
                {
                    tracing::warn!(
                        applied = report.applied,
                        rolled_back = report.rolled_back,
                        quarantined = report.quarantined,
                        "recovered interrupted local sync journals on startup"
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::error!(
                        %error,
                        "failed to recover incomplete local sync journals"
                    );
                }
            }
            tracing::info!(
                database_path = %store.database_path().display(),
                "sync store initialized"
            );
            Some(Arc::new(store))
        }
        Err(error) => {
            tracing::error!(
                %error,
                state_root = %config.state_root.display(),
                "sync store initialization failed; continuing without sync API"
            );
            None
        }
    }
}

fn initialize_search_index(
    config: &AppConfig,
    vault: &VaultRoot,
) -> (Option<SearchIndex>, Option<SearchIndexSynchronizer>) {
    match SearchIndex::open(&config.state_root) {
        Ok(index) => {
            tracing::info!(
                state_root = %index.state_root().display(),
                database_path = %index.database_path().display(),
                "search index initialized"
            );
            let synchronizer = SearchIndexSynchronizer::new(
                vault.clone(),
                config.max_markdown_bytes,
                index.clone(),
            );
            match synchronizer.reconcile() {
                Ok(report) => {
                    tracing::info!(
                        discovered = report.discovered,
                        skipped = report.skipped,
                        malformed_frontmatter = report.malformed_frontmatter,
                        inserted = report.changes.inserted,
                        updated = report.changes.updated,
                        unchanged = report.changes.unchanged,
                        deleted = report.changes.deleted,
                        "search index reconciled with active Vault"
                    );
                    (Some(index), Some(synchronizer))
                }
                Err(error) => {
                    tracing::error!(
                        %error,
                        "search index reconciliation failed; continuing without search projection"
                    );
                    (None, None)
                }
            }
        }
        Err(error) => {
            tracing::error!(
                %error,
                state_root = %config.state_root.display(),
                "search index unavailable; continuing without search projection"
            );
            (None, None)
        }
    }
}

fn initialize_object_storage(config: &AppConfig) -> Option<Arc<dyn KnowledgeObjectStorage>> {
    if let Some(url) = config.postgres_url.clone() {
        match PgObjectStorage::open(&config.object_root, url) {
            Ok(storage) => {
                tracing::info!(
                    blobs_root = %storage.blobs_root().display(),
                    objects_root = %storage.objects_root().display(),
                    "PostgreSQL object storage initialized"
                );
                Some(Arc::new(storage))
            }
            Err(error) => {
                tracing::error!(
                    %error,
                    "PostgreSQL object storage initialization failed; continuing without object API"
                );
                None
            }
        }
    } else {
        match SqliteObjectStorage::open(&config.object_root) {
            Ok(storage) => {
                tracing::info!(
                    blobs_root = %storage.blobs_root().display(),
                    objects_root = %storage.objects_root().display(),
                    "SQLite object storage initialized"
                );
                Some(Arc::new(storage))
            }
            Err(error) => {
                tracing::error!(
                    %error,
                    object_root = %config.object_root.display(),
                    "SQLite object storage initialization failed; continuing without object API"
                );
                None
            }
        }
    }
}
