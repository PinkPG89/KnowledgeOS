# Graph Report - .  (2026-12-24)

## Corpus Check
- 246 files · ~203,168 words
- Verdict: corpus is large enough that graph structure adds value.

## Summary
- 3469 nodes · 5808 edges · 139 communities detected
- Extraction: 59% EXTRACTED · 41% INFERRED · 0% AMBIGUOUS · INFERRED: 2366 edges (avg confidence: 0.5)
- Token cost: 0 input · 0 output

## God Nodes (most connected - your core abstractions)
1. `ApiError` - 60 edges
2. `Workspace.tsx` - 28 edges
3. `Api` - 25 edges
4. `PgAuthStore` - 25 edges
5. `InMemoryHostedAuthStore` - 23 edges
6. `InkCanvasController` - 22 edges
7. `LocalVaultRepository` - 22 edges
8. `map_pg_err()` - 20 edges
9. `main.tsx` - 19 edges
10. `IndexedDbOfflineSyncStore` - 19 edges

## Surprising Connections (you probably didn't know these)
- `main()` --calls--> `parse_launch_option()`  [INFERRED]
  backend/src/main.rs → apps/desktop/src/main.rs

## Communities

### Community 0 - "Community 0"
Cohesion: 0.02
Nodes (91): AdminApiError, fetchInvitePreview(), HttpAdminClient, HttpApiTokenClient, parseError(), submitRegistration(), AdminPanel.tsx, approveUser() (+83 more)

### Community 1 - "Community 1"
Cohesion: 0.04
Nodes (60): activate_pointer_in_transaction(), App, AuthenticatedDevice, CachedVaultFileStat, ChangesPage, database_error(), Disambiguation, ensure_parent_directories_safe() (+52 more)

### Community 2 - "Community 2"
Cohesion: 0.03
Nodes (38): KeyMetadataStore, load_incomplete_operations(), load_operations(), load_recent_terminal_operations(), required_incomplete_operation(), accepts_nested_unicode_and_spaces(), accepts_underscore_system_directories(), attachment_path_accepts_images_and_pdf_and_rejects_other_extensions() (+30 more)

### Community 3 - "Community 3"
Cohesion: 0.03
Nodes (55): Account, AccountConfig, hosted_passwords_and_mcp_tokens_are_separate(), InvalidWebAccounts, PasswordAccount, validate_account(), WebAccounts, aead_codec() (+47 more)

### Community 4 - "Community 4"
Cohesion: 0.04
Nodes (54): Api, AttachmentData, Backlink, classify_http_error(), CreateDirectoryRequest, CreateDirectoryResponse, CreateFile, Credentials (+46 more)

### Community 5 - "Community 5"
Cohesion: 0.03
Nodes (52): LocalEntityRow, bucket_key(), FailureState, LoginRateLimiter, prune_entries(), rate_limits_repeated_failures_per_account_without_blocking_others(), ApplyChangesResponse, AuthenticatedSyncDevice (+44 more)

### Community 6 - "Community 6"
Cohesion: 0.03
Nodes (26): ByteSpan, ByteSpanDto, Confidence, default_policy_engine_blocks_credentials_and_requires_external_approval(), DefaultPolicyEngine, DetectionMethod, finding_round_trips_and_preserves_location(), FindingKind (+18 more)

### Community 7 - "Community 7"
Cohesion: 0.04
Nodes (23): offlineSync.spec.tsx, OfflineSyncPanel.tsx, buildOfflineNamespace(), buildSnippet(), extractMarkdownTitle(), getBrowserOfflineSyncStore(), IndexedDbOfflineSyncStore, InMemoryOfflineSyncStore (+15 more)

### Community 8 - "Community 8"
Cohesion: 0.05
Nodes (31): MarkdownDocument, DocumentPane.tsx, getBrowserDraftRepository(), IndexedDbDraftRepository, isRecord(), isSha256Hash(), parseStoredDraft(), accepts_empty_and_exact_limit_files_but_rejects_larger_files() (+23 more)

### Community 9 - "Community 9"
Cohesion: 0.04
Nodes (29): insert_published_object_tx(), object_summary_from_commit(), PgObjectCatalog, PgObjectStorage, row_to_summary(), update_object_tx(), parse_summary_row(), reject_symlink_database() (+21 more)

### Community 10 - "Community 10"
Cohesion: 0.05
Nodes (37): isCanonicalRelativePath(), isMarkdownPath(), FileTreePanel.tsx, build_entry(), DirectoryListing, entry_rank(), list_tree(), lists_nested_directory_through_vault_policy() (+29 more)

### Community 11 - "Community 11"
Cohesion: 0.05
Nodes (30): accepted_ai_artifact_requires_derivation(), Artifact, ArtifactDto, ArtifactRole, ArtifactSourceKind, BlobDescriptor, duplicate_artifact_ids_and_tags_are_rejected(), empty_audio_invalid_text_and_time_regression_are_rejected() (+22 more)

### Community 12 - "Community 12"
Cohesion: 0.03
Nodes (29): angle_color_and_extension_contracts_fail_closed(), layer_identity_is_unique_and_blank_canvas_remains_representable(), mutate_valid(), spatial_and_timeline_bounds_are_relative_to_the_document(), InkBrush, InkBrushDto, InkCanvas, InkCanvasDto (+21 more)

### Community 13 - "Community 13"
Cohesion: 0.05
Nodes (48): action_name(), ActiveKeyStatusResponse, execute_challenge(), ExecuteProvisioningChallengeRequest, ExecuteProvisioningChallengeResponse, exposes_only_observation_appropriate_reconciliation_actions(), InterruptedOperationResponse, is_challenge_id() (+40 more)

### Community 14 - "Community 14"
Cohesion: 0.07
Nodes (30): exact_confirmation_creates_matching_single_use_capability(), ExplicitKeyProvisioningApproval, KeyProvisioningAction, KeyProvisioningApprovalError, KeyProvisioningRequest, normalization_typo_and_wrong_action_fail_closed(), AuthenticatedLocalProvisioningRequest, authentication_digest() (+22 more)

### Community 15 - "Community 15"
Cohesion: 0.07
Nodes (37): api_token_digest(), ApiTokenRecord, AuditEventRecord, CreateApiTokenRequest, CreatedApiToken, CreatedInvite, CreateInviteRequest, format_rfc3339() (+29 more)

### Community 16 - "Community 16"
Cohesion: 0.08
Nodes (1): ApiError

### Community 17 - "Community 17"
Cohesion: 0.05
Nodes (18): classifies_ready_uninitialized_and_review_required_purposes(), cross_checks_interrupted_operations_without_reading_secure_storage(), InterruptedKeyOperation, InterruptedOperationObservation, KeyLifecycleReviewItem, KeyLifecycleReviewReason, KeyLifecycleStatus, KeyLifecycleStatusRepository (+10 more)

### Community 18 - "Community 18"
Cohesion: 0.09
Nodes (40): classify_existing_target(), concurrent_same_object_id_allows_exactly_one_publish(), concurrent_updates_with_one_base_hash_allow_one_success(), create_manifest_temporary(), create_verifies_blob_then_atomically_publishes_manifest(), duplicate_object_id_is_a_conflict_and_never_replaces_manifest(), enforce_base_hash(), enforce_manifest_size() (+32 more)

### Community 19 - "Community 19"
Cohesion: 0.06
Nodes (27): blob_ids_require_canonical_sha256_and_round_trip(), BlobId, IdentityError, media_type_is_parsed_and_canonicalized(), MediaType, uuid_ids_serialize_as_canonical_strings(), ActiveVaultIdentity, concurrent_stores_converge_on_one_identity() (+19 more)

### Community 20 - "Community 20"
Cohesion: 0.07
Nodes (28): abandon_records_present_or_missing_without_creating_metadata(), approval_is_bound_to_exact_vault_and_key(), approved_orphan_cleanup_is_audited_and_clears_required_status(), committed_provision(), committed_rotation_moves_previous_key_to_retiring_atomically(), CommittedOperationRepair, ExactSecureKeyDelete, ExactSecureKeyProbe (+20 more)

### Community 21 - "Community 21"
Cohesion: 0.08
Nodes (27): approval(), approval_action_mismatch_is_rejected_before_key_generation_or_storage(), FakeSecureStore, FakeSecureStoreError, FaultRepository, FaultRepositoryError, FixedGenerator, KeyLifecycleRepository (+19 more)

### Community 22 - "Community 22"
Cohesion: 0.07
Nodes (24): creates_and_reads_vault_scoped_key_without_debug_secret(), CredentialBackend, exact_delete_is_verified_and_missing_retry_is_idempotent(), exact_probe_returns_only_presence_and_missing_state(), existing_key_is_never_passed_to_overwriting_backend(), FakeCredentialBackend, GuardedOsKeyringStore, GuardedOsKeyringStoreError (+16 more)

### Community 23 - "Community 23"
Cohesion: 0.05
Nodes (19): context_requires_evidence_and_unique_ids(), ContextPack, ContextPackDto, evidence(), EvidenceKind, EvidenceLocation, EvidenceLocationDto, EvidenceRef (+11 more)

### Community 24 - "Community 24"
Cohesion: 0.08
Nodes (27): create_schema(), create_schema_in_transaction(), database_paths(), delete_in_transaction(), format_timestamp(), IndexDocument, indexed_documents(), IndexMutation (+19 more)

### Community 25 - "Community 25"
Cohesion: 0.09
Nodes (29): corrupted_schema_is_replaced_and_concurrent_upserts_are_serialized(), database_paths(), delete_and_rebuild_are_projection_only_operations(), entry(), entry_from_row(), identity_conflict_never_reassigns_evidence(), initialize_database(), ObjectIndex (+21 more)

### Community 26 - "Community 26"
Cohesion: 0.11
Nodes (18): access_from_fields(), account_role(), CachedAccounts, connect(), fetch_password_accounts(), HostedAccountSource, insert_audit_tx(), LiveWebAccounts (+10 more)

### Community 27 - "Community 27"
Cohesion: 0.07
Nodes (38): CallToolResult, JsonRpcError, JsonRpcRequest, JsonRpcResponse, TextContent, ToolAnnotations, ToolDefinition, call_tool() (+30 more)

### Community 28 - "Community 28"
Cohesion: 0.08
Nodes (20): AuthenticatedLocalSession, configuration_and_capacity_are_bounded(), exchanges_once_and_authenticates_vault_bound_session(), expiration(), expired_handoff_and_revoked_session_fail_closed(), IssuedLocalSession, IssuedLocalSessionHandoff, local_session_handoff_pair() (+12 more)

### Community 29 - "Community 29"
Cohesion: 0.08
Nodes (12): approval(), CompletedNativeKeyOperation, executes_single_use_provision_and_rotation_on_bounded_worker(), FixedGenerator, MemorySecureStore, NativeKeyLifecycleRuntime, NativeKeyLifecycleRuntime<R, S, G>, NativeKeyLifecycleRuntimeError (+4 more)

### Community 30 - "Community 30"
Cohesion: 0.08
Nodes (13): active_pointer_rejects_unpublished_key_and_zero_generation(), ActiveKeyPointer, ActiveKeyPointerDto, invalid_state_transitions_and_timestamp_regression_are_rejected(), KeyLifecycleError, KeyMetadata, KeyMetadataDto, KeyPurpose (+5 more)

### Community 31 - "Community 31"
Cohesion: 0.11
Nodes (34): Backlink, DocumentHeading, DocumentMetadata, extract_headings(), extract_links(), extract_wiki_links(), ExtractedLink, file_name() (+26 more)

### Community 32 - "Community 32"
Cohesion: 0.14
Nodes (25): assemble_context(), candidate_rejects_unattached_finding_and_nul_mask(), confidential(), credential(), credential_remote_context_is_denied_and_scope_is_rechecked(), evidence(), GovernedRetrievalService, GovernedRetrievalService<S> (+17 more)

### Community 33 - "Community 33"
Cohesion: 0.13
Nodes (21): BlobStore, BlobStoreError, BlobWriteDisposition, concurrent_same_content_has_one_publish_and_valid_deduplication(), corrupted_existing_target_is_never_overwritten(), digest_reader(), duplicate_content_reuses_verified_immutable_blob(), ensure_directory() (+13 more)

### Community 34 - "Community 34"
Cohesion: 0.13
Nodes (31): accepts_empty_and_crlf_frontmatter(), append_unique(), deduplicates_links_and_ignores_code_block_references(), document(), extract_frontmatter_tags(), extract_inline_tags(), extract_source_metadata(), extract_wiki_links() (+23 more)

### Community 35 - "Community 35"
Cohesion: 0.12
Nodes (17): accept_loop_stops_on_shutdown_and_removes_its_socket(), peer_uid_is_authorized(), PendingSocketCleanup, prepare_private_ipc_directory(), reject_existing_endpoint(), rejects_existing_endpoint_and_unsafe_directory(), remove_socket_if_unchanged(), same_uid_receives_one_binary_handoff_and_socket_is_private() (+9 more)

### Community 36 - "Community 36"
Cohesion: 0.07
Nodes (9): LocalVaultRepository.kt, GalaxyOutboxEntry, GalaxySyncConflict, GalaxySyncMeta, LocalNoteSearchHit, LocalVaultRepository, VaultNoteKind, VaultNoteRecord (+1 more)

### Community 37 - "Community 37"
Cohesion: 0.11
Nodes (18): ApiTokenListResponse, AuthConfigResponse, AuthenticatedWebRequest, client_rate_limit_key(), cookie_name(), CreatedApiTokenResponse, CreateMyTokenBody, expected_account() (+10 more)

### Community 38 - "Community 38"
Cohesion: 0.15
Nodes (13): concurrent_requests_share_one_lazy_token_load(), FixedTokenSource, lazily_loads_once_and_completes_one_time_challenge_flow(), NativeProvisioningRuntime, NativeProvisioningRuntime<S, G>, NativeProvisioningRuntimeConfigurationError, NativeProvisioningRuntimeError, rejects_invalid_runtime_limits() (+5 more)

### Community 39 - "Community 39"
Cohesion: 0.11
Nodes (13): AppConfig, is_loopback_http_origin(), parse_max_attachment_bytes(), parse_max_markdown_bytes(), valid_optional_port(), validate_trusted_origin(), validate_trusted_origin_for_bind(), build_tls_connector() (+5 more)

### Community 40 - "Community 40"
Cohesion: 0.18
Nodes (18): accepts_empty_and_exact_limit_but_rejects_larger_content(), allows_only_one_concurrent_create_for_the_same_path(), concurrent_updates_with_one_base_hash_allow_only_one_success(), content_hash(), creates_utf8_markdown_and_returns_metadata(), enforce_base_hash(), map_create_error(), markdown_path() (+10 more)

### Community 41 - "Community 41"
Cohesion: 0.25
Nodes (25): attachment_binary_upload_replace_and_download_preserves_exact_bytes(), DesktopPeer, device_registration_scope_isolation_and_revocation(), fetch_blob_text(), get_changes_raw(), get_snapshot(), hosted_mode_disables_local_sync_routes_and_scoped_accounts_cannot_escape(), hydrate_desktop_from_snapshot() (+17 more)

### Community 42 - "Community 42"
Cohesion: 0.08
Nodes (5): InkCanvasController.kt, ActiveEditorTool, HistorySnapshot, InkCanvasController, InkPageState

### Community 43 - "Community 43"
Cohesion: 0.08
Nodes (13): PortableVaultSyncEngine.kt, Accepted, ChangesFetchResult, Conflict, GalaxySyncOutcome, OpSubmitResult, Page, PortableVaultSyncEngine (+5 more)

### Community 44 - "Community 44"
Cohesion: 0.13
Nodes (12): acquire_writer_lock(), ensure_private_dir(), generate_ephemeral_hex_key(), generates_distinct_64_char_lowercase_hex_keys(), LocalCore, LocalCoreError, parse_started_address(), prepare_vault_dir() (+4 more)

### Community 45 - "Community 45"
Cohesion: 0.14
Nodes (11): creates_once_in_dedicated_service_and_loads_without_regeneration(), debug_does_not_expose_token_material_or_backend(), EntropyError, FailingGenerator, FakeBackend, FixedGenerator, generation_failure_does_not_write(), LocalProvisioningTokenStore (+3 more)

### Community 46 - "Community 46"
Cohesion: 0.17
Nodes (15): does_not_return_non_matching_or_out_of_scope_rows(), evidence(), FakeCodec, FakeCodecError, ObjectIndexRetrievalSource, ObjectIndexRetrievalSource<C>, rejects_ciphertext_swap_and_codec_failures(), request() (+7 more)

### Community 47 - "Community 47"
Cohesion: 0.08
Nodes (12): AdminCreatedTokenResponse, AdminCreateTokenBody, AdminTokensResponse, AuditEventsResponse, AuditQuery, CreateInviteBody, CreateInviteResponse, InvitesResponse (+4 more)

### Community 48 - "Community 48"
Cohesion: 0.15
Nodes (18): app_data_dir(), default_attachment_dir(), default_draft_dir(), default_standalone_vault_dir(), env_dir(), format_shortcut(), install_korean_fallback_font(), is_windows_reserved_device_name() (+10 more)

### Community 49 - "Community 49"
Cohesion: 0.17
Nodes (12): fails_closed_for_missing_locked_and_wrong_length_keys(), FakeSecretReader, map_keyring_error(), maps_native_errors_without_exposing_platform_details(), NativeSecretReader, OsKeyringConfigError, OsKeyringProvider, OsKeyringProviderError (+4 more)

### Community 50 - "Community 50"
Cohesion: 0.13
Nodes (12): authenticate_bearer(), forbidden_origin_response(), handle_post(), unauthorized_response(), validate_optional_origin(), AuthenticatedLocalSession, decode_secret(), enforce_trusted_origin() (+4 more)

### Community 51 - "Community 51"
Cohesion: 0.11
Nodes (13): CreateDirectoryRequest, CreateDirectoryResponse, move_entry(), MoveRequest, MoveResponse, restore_trash(), RestoreTrashRequest, RestoreTrashResponse (+5 more)

### Community 52 - "Community 52"
Cohesion: 0.17
Nodes (18): apply_changes(), apply_snapshot(), ApplyChangesBody, ApplyChangesResponse, ApplySnapshotBody, ensure_local_sync_enabled(), ensure_path_in_scope(), local_status() (+10 more)

### Community 53 - "Community 53"
Cohesion: 0.16
Nodes (11): activation_and_rotation_publish_metadata_and_pointer_atomically(), clean_draft_recovers_after_restart_and_preserves_yaml_and_links(), concurrent_rotation_allows_only_one_pointer_cas(), conflict_preserves_disk_draft_and_blocks_blind_overwrite_after_restart(), insert_and_state_cas_preserve_domain_invariants(), journal_requires_adjacent_cas_and_retains_interrupted_operation(), metadata(), migrates_v1_metadata_to_v5_without_replacing_existing_rows() (+3 more)

### Community 54 - "Community 54"
Cohesion: 0.1
Nodes (4): InkAuthoringHost.kt, ActiveStrokeSession, CommittedInkCanvasView, InkAuthoringHost

### Community 55 - "Community 55"
Cohesion: 0.17
Nodes (5): DocumentSession, DraftBackupState, SaveState, ViewMode, Workspace

### Community 56 - "Community 56"
Cohesion: 0.11
Nodes (4): KeyOperationAuditEvent, KeyOperationAuditOrigin, KeyOperationAuditPage, KeyOperationAuditRepository

### Community 57 - "Community 57"
Cohesion: 0.12
Nodes (9): get_object_blob(), ObjectDetailResponse, ObjectListResponse, ObjectSummaryResponse, PublishInkBody, PublishInkResponse, reconcile_objects(), ReconcileResponse (+1 more)

### Community 58 - "Community 58"
Cohesion: 0.11
Nodes (4): EntityMutation, load_all_entities_tx(), parse_entity_row(), ScannedVaultFile

### Community 59 - "Community 59"
Cohesion: 0.19
Nodes (15): apply_create(), apply_move(), apply_move_with_links(), apply_replace_attachment(), apply_replace_markdown(), apply_upsert_ink_object(), ApplyContext, dispatch_operation() (+7 more)

### Community 60 - "Community 60"
Cohesion: 0.14
Nodes (2): folders(), Workspace

### Community 61 - "Community 61"
Cohesion: 0.29
Nodes (12): authenticated_cookie_issues_vault_bound_provisioning_challenge(), authenticated_key_audit_is_no_store_and_validates_cursor_page(), authenticated_status_reports_metadata_only_uninitialized_readiness(), exchanges_same_origin_handoff_once_into_http_only_cookie(), Fixture, https_origin_adds_secure_cookie_attribute(), provisioning_challenge_rejects_missing_session_and_wrong_origin(), reconciliation_requires_session_origin_and_exact_confirmation() (+4 more)

### Community 62 - "Community 62"
Cohesion: 0.22
Nodes (7): Draft, draft_store_round_trips_and_isolates_accounts_and_origins(), DraftStore, ensure_private_dir(), sha256(), sha256_hex(), sha256_prefixed()

### Community 63 - "Community 63"
Cohesion: 0.23
Nodes (13): atomic_rewrite_file(), collect_moved_pairs(), compute_relative_path(), count_note_stems(), hex_value(), note_stem(), percent_decode_utf8(), resolve_relative_path() (+5 more)

### Community 64 - "Community 64"
Cohesion: 0.24
Nodes (9): index_document(), IndexSyncError, IndexSyncReport, is_searchable(), relative_child_display(), relative_display(), scan_directory(), ScanResult (+1 more)

### Community 65 - "Community 65"
Cohesion: 0.23
Nodes (10): AttachmentPayload, AttachmentReader, AttachmentReadError, enforce_size(), map_io_error(), metadata_changed(), ReadAttemptError, reads_exact_binary_bytes_and_sha256_for_png_and_pdf() (+2 more)

### Community 66 - "Community 66"
Cohesion: 0.14
Nodes (4): PdfAnnotationAndExport.kt, PdfAnnotationStore, PreservedPdfSource, SharePdfExporter

### Community 67 - "Community 67"
Cohesion: 0.22
Nodes (4): AppState, initialize_object_storage(), initialize_search_index(), initialize_sync_store()

### Community 68 - "Community 68"
Cohesion: 0.36
Nodes (13): get_configured_origin(), loopback_request(), main(), patch_origin(), pause_active_timers(), record_timers(), restart_backend(), restore_timers() (+5 more)

### Community 69 - "Community 69"
Cohesion: 0.14
Nodes (5): DeviceTokenCipher.kt, AesGcmDeviceTokenProtector, AndroidKeyStoreTokenProtector, DeviceTokenCipher, DeviceTokenProtector

### Community 70 - "Community 70"
Cohesion: 0.37
Nodes (5): create_and_update_write_the_latest_search_projection(), Fixture, markdown_path(), move_delete_and_index_failure_follow_the_projection_cache_policy(), reconciliation_repairs_external_create_update_delete_and_ignores_trash()

### Community 71 - "Community 71"
Cohesion: 0.32
Nodes (7): BackendServer, live_axum_end_to_end_reader_editor_create_save_conflict_and_restart_recovery(), live_axum_links_disambiguation_backlinks_and_attachments_preserve_bytes_and_scope(), live_axum_vault_organize_create_folder_move_with_link_update_and_trash_restore(), resolve_backend_bin(), standalone_desktop_two_way_sync_with_central_server_and_conflict_resolution(), standalone_local_core_lifecycle_create_search_restart_draft_recovery_and_single_writer()

### Community 72 - "Community 72"
Cohesion: 0.36
Nodes (11): assert_reconcile_clean(), assert_reopen_and_tamper_detection(), assert_scoped_read_and_isolation(), build_standalone_config(), get_authed(), post_ink(), put_ink(), read_json() (+3 more)

### Community 73 - "Community 73"
Cohesion: 0.15
Nodes (9): InkV1.kt, InkBrush, InkCanvas, InkDocumentV1, InkLayer, InkSample, InkStroke, InkTool (+1 more)

### Community 74 - "Community 74"
Cohesion: 0.17
Nodes (4): LocalInkRepository.kt, LocalInkRepository, LocalNoteState, StoredMeta

### Community 75 - "Community 75"
Cohesion: 0.2
Nodes (5): BacklinkResponse, HeadingResponse, LinkResponse, MetadataResponse, read_metadata()

### Community 76 - "Community 76"
Cohesion: 0.18
Nodes (2): VaultPersistenceCodec.kt, VaultPersistenceCodec

### Community 77 - "Community 77"
Cohesion: 0.44
Nodes (9): concurrent_updates_with_one_base_hash_allow_only_one_success(), content_hash(), maps_update_validation_and_target_errors(), rejects_descendant_symlinks_without_leaking_absolute_paths(), rejects_oversized_content_before_replacing_the_original(), router(), stale_hash_returns_conflict_and_preserves_the_original(), update_request() (+1 more)

### Community 78 - "Community 78"
Cohesion: 0.31
Nodes (8): create_file(), CreateFileRequest, FileResponse, is_valid_sha256_hash(), parse_json_body(), read_file(), update_file(), UpdateFileRequest

### Community 79 - "Community 79"
Cohesion: 0.18
Nodes (1): SyncStore

### Community 80 - "Community 80"
Cohesion: 0.25
Nodes (4): AttachmentCache, decode_png_rgba(), ensure_private_dir(), materializes_exact_bytes_and_decodes_valid_png()

### Community 81 - "Community 81"
Cohesion: 0.42
Nodes (7): Fixture, mcp_http_editor_full_read_write_occ_move_and_trash_flow(), mcp_http_enforces_auth_origin_and_method_boundaries(), mcp_http_handoff_shared_by_separate_agent_accounts(), mcp_http_reader_scope_and_write_denial(), mcp_stdio_io_and_binary_subprocess_keep_stdout_clean_jsonrpc(), read_json()

### Community 82 - "Community 82"
Cohesion: 0.2
Nodes (4): KnowledgeOsSyncClient.kt, KnowledgeOsSyncClient, PublishedInkReceipt, SyncEndpointConfig

### Community 83 - "Community 83"
Cohesion: 0.36
Nodes (9): BoundedLine, max_stdio_line_bytes(), process_raw_line(), read_bounded_line_async(), read_bounded_line_sync(), run_stdio(), run_stdio_io(), StdioFrame (+1 more)

### Community 84 - "Community 84"
Cohesion: 0.22
Nodes (6): AcceptDraftRequest, build_grounded_markdown(), CitationResponse, create_grounded_draft(), GroundedDraftRequest, GroundedDraftResponse

### Community 85 - "Community 85"
Cohesion: 0.44
Nodes (6): editor_can_save_and_create_within_scope_and_logout_revokes_session(), Fixture, missing_account_configuration_keeps_web_closed(), payload(), rejects_anonymous_requests_and_enforces_reader_scope_before_tree_search_and_writes(), rejects_wrong_credentials_foreign_origin_and_stale_tab_account()

### Community 86 - "Community 86"
Cohesion: 0.22
Nodes (3): DecodedRetrievalPayload, ProtectedKeyProvider, ProtectedPayloadCodec

### Community 87 - "Community 87"
Cohesion: 0.5
Nodes (5): full_hosted_lifecycle_invite_approval_zero_access_admin_rbac_and_instant_revocation(), HostedFixture, invite_only_mode_blocks_uninvited_registration_and_enforces_origin_and_rate_limit(), postgres_auth_store_v2_schema_migration_and_lifecycle_when_configured(), read_json()

### Community 88 - "Community 88"
Cohesion: 0.22
Nodes (1): SyncStore

### Community 89 - "Community 89"
Cohesion: 0.22
Nodes (3): SamsungNotesImporter.kt, SamsungImportReport, SamsungNotesImporter

### Community 90 - "Community 90"
Cohesion: 0.43
Nodes (6): applies_canonical_path_prefix_limit_and_stable_ordering(), reports_degraded_index_as_service_unavailable(), request(), searches_title_body_and_tags_with_plain_snippets_and_scores(), treats_fts_operators_quotes_and_punctuation_as_literal_input(), validates_query_prefix_and_limit_with_json_errors()

### Community 91 - "Community 91"
Cohesion: 0.43
Nodes (6): assert_timestamp(), excludes_hidden_non_markdown_symlink_and_special_children(), lists_root_depth_one_with_directory_first_stable_order(), maps_invalid_missing_file_and_symlink_targets_to_contract_errors(), request(), treats_absent_and_empty_path_as_root_and_lists_encoded_nested_path()

### Community 92 - "Community 92"
Cohesion: 0.36
Nodes (3): parse_trash_components(), scan_trash_directory(), VaultOrganizer

### Community 93 - "Community 93"
Cohesion: 0.43
Nodes (1): Workspace

### Community 94 - "Community 94"
Cohesion: 0.43
Nodes (4): attachments_enforce_auth_scope_and_preserve_exact_bytes(), body_bytes(), Fixture, metadata_resolves_links_ambiguous_notes_and_scoped_backlinks()

### Community 95 - "Community 95"
Cohesion: 0.5
Nodes (7): accepts_empty_and_exact_limit_content(), create_request(), creates_nested_unicode_markdown_and_returns_a_document(), maps_create_validation_and_conflict_errors(), raw_request(), rejects_descendant_symlinks_without_leaking_absolute_paths(), rejects_large_content_malformed_json_and_oversized_body()

### Community 96 - "Community 96"
Cohesion: 0.46
Nodes (4): create_directory_and_move_rewrites_scoped_links_only(), Fixture, json_body(), trash_removes_from_search_and_restore_recovers_note()

### Community 97 - "Community 97"
Cohesion: 0.29
Nodes (3): KnowledgeOsSyncClientTest.kt, KnowledgeOsSyncClientTest, SimpleHttpRequest

### Community 98 - "Community 98"
Cohesion: 0.38
Nodes (3): apply_single_remote_event(), read_local_disk_text(), write_local_markdown()

### Community 99 - "Community 99"
Cohesion: 0.29
Nodes (5): PalmRejectionFilter.kt, InputDecision, PalmRejectionFilter, PointerSampleInfo, PointerToolKind

### Community 100 - "Community 100"
Cohesion: 0.29
Nodes (3): PortableVaultSyncEngineTest.kt, PortableVaultSyncEngineTest, SimpleHttpRequest

### Community 101 - "Community 101"
Cohesion: 0.47
Nodes (5): build_initialize_result(), CallToolParams, handle_message(), handle_tools_call(), InitializeParams

### Community 102 - "Community 102"
Cohesion: 0.33
Nodes (2): InkCoordinateMapper.kt, InkCoordinateMapper

### Community 103 - "Community 103"
Cohesion: 0.33
Nodes (2): VaultLocalSearch.kt, VaultLocalSearch

### Community 104 - "Community 104"
Cohesion: 0.33
Nodes (1): SyncStore

### Community 105 - "Community 105"
Cohesion: 0.53
Nodes (3): Fixture, grounded_draft_cites_scoped_sources_only_and_accepted_note_is_searchable(), json_body()

### Community 106 - "Community 106"
Cohesion: 0.53
Nodes (4): maps_read_failures_to_public_error_codes(), reads_nested_percent_encoded_unicode_markdown(), rejects_descendant_symlinks_without_leaking_absolute_paths(), request()

### Community 107 - "Community 107"
Cohesion: 0.33
Nodes (2): PdfExportAndSamsungImportTest.kt, PdfExportAndSamsungImportTest

### Community 108 - "Community 108"
Cohesion: 0.47
Nodes (1): IndexedMarkdownWriter

### Community 109 - "Community 109"
Cohesion: 0.53
Nodes (5): dummy_hash(), hash_password(), is_valid_new_password(), parse_password_hash(), verify_password()

### Community 110 - "Community 110"
Cohesion: 0.4
Nodes (0): 

### Community 111 - "Community 111"
Cohesion: 0.4
Nodes (2): LocalVaultRepositoryTest.kt, LocalVaultRepositoryTest

### Community 112 - "Community 112"
Cohesion: 0.5
Nodes (2): createMemoryStorage(), installStorage()

### Community 113 - "Community 113"
Cohesion: 0.4
Nodes (4): FrontmatterStatus, MarkdownProjection, ProjectionLink, ProjectionLinkKind

### Community 114 - "Community 114"
Cohesion: 0.5
Nodes (1): HealthResponse

### Community 115 - "Community 115"
Cohesion: 0.5
Nodes (2): InkCoordinateMapperTest.kt, InkCoordinateMapperTest

### Community 116 - "Community 116"
Cohesion: 0.5
Nodes (2): AttachmentPreview, AttachmentViewerAction

### Community 117 - "Community 117"
Cohesion: 0.5
Nodes (2): MainActivity.kt, MainActivity

### Community 118 - "Community 118"
Cohesion: 0.5
Nodes (1): NoteScreen.kt

### Community 119 - "Community 119"
Cohesion: 0.83
Nodes (3): accounts(), editor_router(), login()

### Community 120 - "Community 120"
Cohesion: 0.5
Nodes (2): MultiPageAndLassoTest.kt, MultiPageAndLassoTest

### Community 121 - "Community 121"
Cohesion: 0.5
Nodes (2): PalmRejectionFilterTest.kt, PalmRejectionFilterTest

### Community 122 - "Community 122"
Cohesion: 0.83
Nodes (1): Workspace

### Community 123 - "Community 123"
Cohesion: 0.67
Nodes (2): LocalInkRepositoryTest.kt, LocalInkRepositoryTest

### Community 124 - "Community 124"
Cohesion: 0.67
Nodes (0): 

### Community 125 - "Community 125"
Cohesion: 1.0
Nodes (2): build_router(), build_router_from_state()

### Community 126 - "Community 126"
Cohesion: 1.0
Nodes (2): kubectl_json(), set_account()

### Community 127 - "Community 127"
Cohesion: 0.67
Nodes (1): InkV1Fixture.kt

### Community 128 - "Community 128"
Cohesion: 0.67
Nodes (2): InkCanvasControllerTest.kt, InkCanvasControllerTest

### Community 129 - "Community 129"
Cohesion: 1.0
Nodes (1): Workspace

### Community 130 - "Community 130"
Cohesion: 1.0
Nodes (0): 

### Community 131 - "Community 131"
Cohesion: 1.0
Nodes (1): KeyMetadataStore

### Community 132 - "Community 132"
Cohesion: 1.0
Nodes (1): Workspace

### Community 133 - "Community 133"
Cohesion: 1.0
Nodes (1): Workspace

### Community 134 - "Community 134"
Cohesion: 1.0
Nodes (1): KeyProvisioningAction

### Community 135 - "Community 135"
Cohesion: 1.0
Nodes (1): VaultLibraryPanel.kt

### Community 136 - "Community 136"
Cohesion: 1.0
Nodes (1): LocalProvisioningTokenSource

### Community 137 - "Community 137"
Cohesion: 1.0
Nodes (0): 

### Community 138 - "Community 138"
Cohesion: 1.0
Nodes (1): App

## Knowledge Gaps
- **471 isolated node(s):** `UsersResponse`, `UpdateUserBody`, `UpdateUserResponse`, `InvitesResponse`, `CreateInviteBody` (+466 more)
  These have ≤1 connection - possible missing edges or undocumented components.
- **Thin community `Community 130`** (2 nodes): `health_contract.rs`, `health_endpoint_matches_public_contract()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `Community 131`** (2 nodes): `KeyMetadataStore`, `.terminal_audit_page()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `Community 132`** (2 nodes): `Workspace`, `.document_pane()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `Community 133`** (2 nodes): `Workspace`, `.sync_panel()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `Community 134`** (2 nodes): `KeyProvisioningAction`, `.from()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `Community 135`** (2 nodes): `VaultLibraryPanel.kt`, `VaultLibraryPanel()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `Community 136`** (2 nodes): `local_provisioning_token.rs`, `LocalProvisioningTokenSource`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `Community 137`** (2 nodes): `vault_startup.rs`, `missing_active_vault_prevents_application_startup()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.
- **Thin community `Community 138`** (2 nodes): `App`, `.login()`
  Too small to be a meaningful cluster - may be noise or needs more connections extracted.

## Suggested Questions
_Questions this graph is uniquely positioned to answer:_

- **Why does `ApiError` connect `Community 16` to `Community 3`?**
  _High betweenness centrality (0.022) - this node is a cross-community bridge._
- **Why does `Workspace.tsx` connect `Community 0` to `Community 10`?**
  _High betweenness centrality (0.015) - this node is a cross-community bridge._
- **Why does `documentWorkflow.spec.tsx` connect `Community 0` to `Community 8`?**
  _High betweenness centrality (0.012) - this node is a cross-community bridge._
- **What connects `UsersResponse`, `UpdateUserBody`, `UpdateUserResponse` to the rest of the system?**
  _471 weakly-connected nodes found - possible documentation gaps or missing edges._
- **Should `Community 0` be split into smaller, more focused modules?**
  _Cohesion score 0.02 - nodes in this community are weakly interconnected._
- **Should `Community 1` be split into smaller, more focused modules?**
  _Cohesion score 0.04 - nodes in this community are weakly interconnected._
- **Should `Community 2` be split into smaller, more focused modules?**
  _Cohesion score 0.03 - nodes in this community are weakly interconnected._