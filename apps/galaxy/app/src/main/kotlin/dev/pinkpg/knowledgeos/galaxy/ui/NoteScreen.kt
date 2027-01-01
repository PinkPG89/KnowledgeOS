package dev.pinkpg.knowledgeos.galaxy.ui

import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import dev.pinkpg.knowledgeos.galaxy.BuildConfig
import dev.pinkpg.knowledgeos.galaxy.capture.ActiveEditorTool
import dev.pinkpg.knowledgeos.galaxy.capture.InkAuthoringHost
import dev.pinkpg.knowledgeos.galaxy.capture.InkCanvasController
import dev.pinkpg.knowledgeos.galaxy.capture.PalmRejectionFilter
import dev.pinkpg.knowledgeos.galaxy.migration.SamsungNotesImporter
import dev.pinkpg.knowledgeos.galaxy.pdf.PdfAnnotationStore
import dev.pinkpg.knowledgeos.galaxy.pdf.SharePdfExporter
import dev.pinkpg.knowledgeos.galaxy.storage.LocalInkRepository
import dev.pinkpg.knowledgeos.galaxy.storage.LocalNoteState
import dev.pinkpg.knowledgeos.galaxy.storage.LocalVaultRepository
import dev.pinkpg.knowledgeos.galaxy.sync.KnowledgeOsSyncClient
import dev.pinkpg.knowledgeos.galaxy.sync.PortableVaultSyncEngine
import dev.pinkpg.knowledgeos.galaxy.sync.SyncEndpointConfig
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
fun NoteScreen(
    controller: InkCanvasController,
    palmFilter: PalmRejectionFilter,
    repository: LocalInkRepository,
    vaultRepository: LocalVaultRepository,
    pdfStore: PdfAnnotationStore,
    samsungImporter: SamsungNotesImporter,
    initialState: LocalNoteState?,
    onNoteSaved: (LocalNoteState) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val syncClient = remember {
        KnowledgeOsSyncClient(allowCleartextHttp = BuildConfig.ALLOW_CLEARTEXT_HTTP)
    }
    val vaultSyncEngine = remember(vaultRepository) {
        PortableVaultSyncEngine(
            repository = vaultRepository,
            allowCleartextHttp = BuildConfig.ALLOW_CLEARTEXT_HTTP,
        )
    }

    var showLibrary by remember { mutableStateOf(false) }
    var vaultNotes by remember { mutableStateOf(vaultRepository.listNotes()) }
    var vaultConflicts by remember { mutableStateOf(vaultRepository.listConflicts()) }
    var vaultOutboxCount by remember { mutableIntStateOf(vaultRepository.listOutbox().size) }
    var syncModeTwoWay by remember { mutableStateOf(false) }

    fun refreshVaultLibrary() {
        vaultNotes = vaultRepository.listNotes()
        vaultConflicts = vaultRepository.listConflicts()
        vaultOutboxCount = vaultRepository.listOutbox().size
    }

    var noteTitle by remember { mutableStateOf(initialState?.title ?: "Galaxy 필기 노트") }
    var activeTool by remember { mutableStateOf(controller.activeTool) }
    var stylusOnly by remember { mutableStateOf(palmFilter.stylusOnlyMode) }
    var localState by remember { mutableStateOf(initialState) }
    var canvasRevision by remember { mutableIntStateOf(0) }
    var hostRef by remember { mutableStateOf<InkAuthoringHost?>(null) }

    var showSyncDialog by remember { mutableStateOf(false) }
    var serverUrl by remember { mutableStateOf(BuildConfig.DEFAULT_SERVER_URL) }
    var accountId by remember { mutableStateOf("owner") }
    var loginToken by remember { mutableStateOf("") }
    var isSyncing by remember { mutableStateOf(false) }
    var syncError by remember { mutableStateOf<String?>(null) }
    var syncBanner by remember { mutableStateOf<String?>(null) }

    val pdfExportLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.CreateDocument("application/pdf"),
    ) { uri: Uri? ->
        if (uri == null) {
            syncBanner = "PDF 내보내기를 취소했습니다."
            return@rememberLauncherForActivityResult
        }
        val docSnapshot = controller.toDocument()
        val totalPages = docSnapshot.layers.size.coerceAtLeast(1)
        val linkedSha = controller.linkedPdfSha256()
        scope.launch {
            val writeResult = runCatching {
                withContext(Dispatchers.IO) {
                    val originalPdf = linkedSha?.let { sha ->
                        pdfStore.readVerifiedOriginalPdf(sha)
                    }
                    val stream = context.contentResolver.openOutputStream(uri)
                        ?: error("선택한 위치에 PDF 파일을 열 수 없습니다.")
                    stream.use { out ->
                        SharePdfExporter.writeToStream(docSnapshot, out, originalPdf)
                    }
                }
            }
            writeResult.onSuccess { writtenBytes ->
                syncBanner = "PDF 파일 저장 완료 ($writtenBytes bytes · ${totalPages}쪽)"
            }.onFailure { err ->
                syncBanner = "PDF 저장 실패: ${err.message ?: "쓰기 오류"}"
            }
        }
    }

    val importFileLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument(),
    ) { uri: Uri? ->
        if (uri == null) {
            syncBanner = "파일 가져오기를 취소했습니다."
            return@rememberLauncherForActivityResult
        }
        scope.launch {
            val importResult = runCatching {
                withContext(Dispatchers.IO) {
                    val (displayName, reportedSize) = resolveFileMeta(context.contentResolver, uri)
                    if (reportedSize != null && reportedSize > PdfAnnotationStore.MAX_PDF_BYTES) {
                        error("파일 크기가 최대 허용 한도(32 MiB)를 초과했습니다.")
                    }
                    val bytes = context.contentResolver.openInputStream(uri)?.use { stream ->
                        PdfAnnotationStore.readBoundedStream(stream, PdfAnnotationStore.MAX_PDF_BYTES)
                    } ?: error("선택한 파일을 읽을 수 없습니다.")
                    if (displayName.lowercase().endsWith(".pdf")) {
                        samsungImporter.importPdf(displayName, bytes)
                    } else if (displayName.lowercase().endsWith(".sdocx")) {
                        samsungImporter.importSdocx(displayName, bytes)
                    } else {
                        error("지원하지 않는 형식입니다 (.pdf 또는 .sdocx만 지원): $displayName")
                    }
                }
            }
            importResult.onSuccess { report ->
                refreshVaultLibrary()
                val extra = if (report.unsupportedEntries.isNotEmpty()) {
                    " · 미지원 ${report.unsupportedEntries.size}건(원본 보존)"
                } else {
                    ""
                }
                syncBanner = "${report.sourceFormat.uppercase()} 가져오기 완료: ${report.createdPath}$extra"
            }.onFailure { err ->
                syncBanner = "가져오기 실패: ${err.message ?: "읽기 오류"}"
            }
        }
    }

    fun persistOfflineNow(title: String = noteTitle) {
        val doc = controller.toDocument()
        val resolvedTitle = title.ifBlank { "Galaxy 필기 노트" }
        val saved = repository.saveOffline(title = resolvedTitle, document = doc)
        vaultRepository.saveInkNoteOffline(
            path = "galaxy/${doc.id}.ink",
            title = resolvedTitle,
            document = doc,
            entityId = doc.id,
        )
        refreshVaultLibrary()
        localState = saved
        onNoteSaved(saved)
    }

    val strokeCount = remember(canvasRevision, localState) { controller.currentStrokes.size }
    val pageCount = remember(canvasRevision, localState) { controller.pageCount }
    val activePageIndex = remember(canvasRevision, localState) { controller.activePageIndex }
    val selectedCount = remember(canvasRevision, localState) { controller.selectedStrokeIds.size }
    val canUndo = remember(canvasRevision) { controller.canUndo }
    val canRedo = remember(canvasRevision) { controller.canRedo }
    val linkedPdfSha = remember(canvasRevision, localState) { controller.linkedPdfSha256() }

    LaunchedEffect(linkedPdfSha) {
        if (linkedPdfSha != null && pdfStore.resolvePreservedPdfFile(linkedPdfSha) == null) {
            syncBanner = "연결된 원본 PDF 파일을 찾을 수 없습니다 ($linkedPdfSha)"
        }
    }

    fun selectEditorTool(tool: ActiveEditorTool) {
        if (tool != ActiveEditorTool.Lasso && controller.hasSelection) {
            controller.clearSelection()
            canvasRevision++
            hostRef?.refreshCommittedCanvas()
        }
        activeTool = tool
        controller.activeTool = tool
    }

    Surface(
        modifier = Modifier.fillMaxSize(),
        color = Color(0xFFF1F5F9),
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            // 상단 바: 제목 + 도구 + 상태 배지(로컬 저장 / 서버 동기화 분리 표시)
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = Color.White,
                border = BorderStroke(1.dp, Color(0xFFE2E8F0)),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedTextField(
                        value = noteTitle,
                        onValueChange = { updated ->
                            noteTitle = updated
                            persistOfflineNow(updated)
                        },
                        label = { SingleLineLabel("노트 제목") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )

                    FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        StatusBadge(
                            label = if (localState != null) "로컬 저장됨 · 획 ${strokeCount}개" else "로컬 대기",
                            bg = Color(0xFFECFDF5),
                            fg = Color(0xFF065F46),
                        )

                        val syncLabel = when {
                            isSyncing -> "동기화 중…"
                            localState?.isSyncedLatest == true -> "서버 동기화됨 rev ${localState?.syncedRevision}"
                            localState?.syncedObjectId != null -> "로컬 변경 있음 (미동기화)"
                            else -> "오프라인 전용 (미동기화)"
                        }
                        StatusBadge(
                            label = syncLabel,
                            bg = if (localState?.isSyncedLatest == true) Color(0xFFEFF6FF) else Color(0xFFFFFBEB),
                            fg = if (localState?.isSyncedLatest == true) Color(0xFF1D4ED8) else Color(0xFF92400E),
                        )
                    }

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        FilterChip(
                            selected = !showLibrary,
                            onClick = { showLibrary = false },
                            label = { SingleLineLabel("필기 캔버스") },
                        )
                        FilterChip(
                            selected = showLibrary,
                            onClick = {
                                refreshVaultLibrary()
                                showLibrary = true
                            },
                            label = { SingleLineLabel("노트 목록 (${vaultNotes.size})") },
                        )
                        if (!showLibrary) {
                            FilterChip(
                                selected = activeTool == ActiveEditorTool.Pen,
                                onClick = { selectEditorTool(ActiveEditorTool.Pen) },
                                label = { SingleLineLabel("펜") },
                            )
                            FilterChip(
                                selected = activeTool == ActiveEditorTool.Highlighter,
                                onClick = { selectEditorTool(ActiveEditorTool.Highlighter) },
                                label = { SingleLineLabel("형광펜") },
                            )
                            FilterChip(
                                selected = activeTool == ActiveEditorTool.Eraser,
                                onClick = { selectEditorTool(ActiveEditorTool.Eraser) },
                                label = { SingleLineLabel("지우개") },
                            )
                            FilterChip(
                                selected = activeTool == ActiveEditorTool.Lasso,
                                onClick = { selectEditorTool(ActiveEditorTool.Lasso) },
                                label = { SingleLineLabel(if (selectedCount > 0) "올가미 ($selectedCount)" else "올가미") },
                            )
                            FilterChip(
                                selected = stylusOnly,
                                onClick = {
                                    stylusOnly = !stylusOnly
                                    palmFilter.stylusOnlyMode = stylusOnly
                                },
                                label = { SingleLineLabel(if (stylusOnly) "S펜 전용: 켜짐" else "S펜 전용: 꺼짐") },
                            )
                        }
                    }

                    if (!showLibrary) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState()),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            OutlinedButton(
                                enabled = activePageIndex > 0,
                                onClick = {
                                    if (controller.selectPage(activePageIndex - 1)) {
                                        canvasRevision++
                                        hostRef?.refreshCommittedCanvas()
                                    }
                                },
                            ) {
                                SingleLineLabel("◀")
                            }
                            Text(
                                text = "${activePageIndex + 1}/$pageCount",
                                style = MaterialTheme.typography.labelLarge,
                                maxLines = 1,
                                softWrap = false,
                            )
                            OutlinedButton(
                                enabled = activePageIndex + 1 < pageCount,
                                onClick = {
                                    if (controller.selectPage(activePageIndex + 1)) {
                                        canvasRevision++
                                        hostRef?.refreshCommittedCanvas()
                                    }
                                },
                            ) {
                                SingleLineLabel("▶")
                            }
                            OutlinedButton(
                                onClick = {
                                    controller.addPage()
                                    canvasRevision++
                                    hostRef?.refreshCommittedCanvas()
                                    persistOfflineNow()
                                },
                            ) {
                                SingleLineLabel("페이지 +")
                            }
                            if (selectedCount > 0) {
                                OutlinedButton(
                                    onClick = {
                                        if (controller.deleteSelectedStrokes() > 0) {
                                            canvasRevision++
                                            hostRef?.refreshCommittedCanvas()
                                            persistOfflineNow()
                                        }
                                    },
                                ) {
                                    SingleLineLabel("선택 삭제")
                                }
                            }
                            OutlinedButton(
                                onClick = {
                                    val suggested = "${noteTitle.ifBlank { "knowledgeos-note" }}.pdf"
                                    pdfExportLauncher.launch(suggested)
                                },
                            ) {
                                SingleLineLabel("PDF 내보내기")
                            }
                            OutlinedButton(
                                enabled = canUndo,
                                onClick = {
                                    if (controller.undo()) {
                                        canvasRevision++
                                        hostRef?.refreshCommittedCanvas()
                                        persistOfflineNow()
                                    }
                                },
                            ) {
                                SingleLineLabel("실행 취소")
                            }
                            OutlinedButton(
                                enabled = canRedo,
                                onClick = {
                                    if (controller.redo()) {
                                        canvasRevision++
                                        hostRef?.refreshCommittedCanvas()
                                        persistOfflineNow()
                                    }
                                },
                            ) {
                                SingleLineLabel("재실행")
                            }
                            OutlinedButton(
                                onClick = {
                                    controller.resetNewNote()
                                    noteTitle = "Galaxy 필기 노트"
                                    canvasRevision++
                                    hostRef?.refreshCommittedCanvas()
                                    persistOfflineNow("Galaxy 필기 노트")
                                    syncBanner = "새 노트를 시작하고 로컬에 저장했습니다."
                                },
                            ) {
                                SingleLineLabel("새 노트")
                            }
                            Button(
                                enabled = !isSyncing,
                                onClick = {
                                    syncError = null
                                    syncModeTwoWay = false
                                    showSyncDialog = true
                                },
                            ) {
                                SingleLineLabel("서버 동기화")
                            }
                        }
                    }

                    syncBanner?.let { msg ->
                        Text(
                            text = msg,
                            style = MaterialTheme.typography.bodySmall,
                            color = Color(0xFF1D4ED8),
                        )
                    }
                }
            }

            if (showLibrary) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                ) {
                    VaultLibraryPanel(
                        vaultRepository = vaultRepository,
                        notes = vaultNotes,
                        conflicts = vaultConflicts,
                        outboxCount = vaultOutboxCount,
                        onRefresh = { refreshVaultLibrary() },
                        onOpenInkNote = { entityId ->
                            val loaded = vaultRepository.loadNote(entityId)
                            val doc = loaded?.inkDocument
                            if (doc != null) {
                                controller.loadDocument(doc)
                                noteTitle = loaded.summary.title
                                canvasRevision++
                                hostRef?.refreshCommittedCanvas()
                                showLibrary = false
                            }
                        },
                        onRequestTwoWaySync = {
                            syncError = null
                            syncModeTwoWay = true
                            showSyncDialog = true
                        },
                        onRequestImportFile = {
                            importFileLauncher.launch(
                                arrayOf("application/pdf", "application/zip", "application/octet-stream"),
                            )
                        },
                        onResolveConflict = { entityId, keepLocal ->
                            vaultRepository.resolveConflict(entityId, keepLocal)
                            refreshVaultLibrary()
                            syncBanner = if (keepLocal) {
                                "로컬 버전을 유지했습니다. 양방향 동기화로 재전송하세요."
                            } else {
                                "서버 최신 버전을 적용했습니다."
                            }
                        },
                    )
                }
            } else {
                // 필기 캔버스 (A3 가로 비율 420:297 유지)
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .aspectRatio(
                                ratio = controller.canvas.widthUm.toFloat() / controller.canvas.heightUm.toFloat(),
                                matchHeightConstraintsFirst = false,
                            )
                            .background(Color.White, RoundedCornerShape(8.dp))
                            .border(1.dp, Color(0xFFCBD5E1), RoundedCornerShape(8.dp)),
                    ) {
                        AndroidView(
                            modifier = Modifier.fillMaxSize(),
                            factory = { ctx ->
                                InkAuthoringHost(
                                    context = ctx,
                                    controller = controller,
                                    palmFilter = palmFilter,
                                    onStrokesChanged = {
                                        canvasRevision++
                                        persistOfflineNow()
                                    },
                                    onSelectionChanged = {
                                        canvasRevision++
                                    },
                                    onPdfRenderError = { message ->
                                        syncBanner = message
                                    },
                                ).also { host ->
                                    hostRef = host
                                    val pdfFile = controller.linkedPdfSha256()
                                        ?.let { sha -> pdfStore.resolvePreservedPdfFile(sha) }
                                    host.setBackgroundPdf(pdfFile, controller.activePageIndex)
                                }
                            },
                            update = { host ->
                                hostRef = host
                                val pdfFile = controller.linkedPdfSha256()
                                    ?.let { sha -> pdfStore.resolvePreservedPdfFile(sha) }
                                host.setBackgroundPdf(pdfFile, controller.activePageIndex)
                                host.refreshCommittedCanvas()
                            },
                        )
                    }
                }
            }
        }
    }

    if (showSyncDialog) {
        AlertDialog(
            onDismissRequest = { if (!isSyncing) showSyncDialog = false },
            title = { Text("KnowledgeOS 서버 동기화") },
            text = {
                Column(
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "현재 로컬 Ink v1 원본을 /api/objects/ink로 멱등 게시합니다.",
                        style = MaterialTheme.typography.bodySmall,
                    )
                    OutlinedTextField(
                        value = serverUrl,
                        onValueChange = { serverUrl = it },
                        label = { Text("서버 주소") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = accountId,
                        onValueChange = { accountId = it },
                        label = { Text("계정 ID") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = loginToken,
                        onValueChange = { loginToken = it },
                        label = { Text("비밀번호 또는 로그인 키") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    syncError?.let { err ->
                        Spacer(modifier = Modifier.height(4.dp))
                        Text(
                            text = err,
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            },
            confirmButton = {
                Button(
                    enabled = !isSyncing && serverUrl.isNotBlank() && accountId.isNotBlank() && loginToken.isNotBlank(),
                    onClick = {
                        isSyncing = true
                        syncError = null
                        val saved = repository.saveOffline(
                            title = noteTitle.ifBlank { "Galaxy 필기 노트" },
                            document = controller.toDocument(),
                        )
                        localState = saved
                        onNoteSaved(saved)

                        scope.launch {
                            if (syncModeTwoWay) {
                                val twoWay = runCatching {
                                    withContext(Dispatchers.IO) {
                                        vaultSyncEngine.connectAndSync(
                                            SyncEndpointConfig(
                                                baseUrl = serverUrl,
                                                accountId = accountId,
                                                loginToken = loginToken,
                                            ),
                                        )
                                    }
                                }
                                isSyncing = false
                                twoWay.onSuccess { outcome ->
                                    refreshVaultLibrary()
                                    syncBanner = "양방향 동기화 완료 (수신 ${outcome.pulled} · 전송 ${outcome.pushed} · 충돌 ${outcome.conflicts} · cursor #${outcome.lastSeq})"
                                    showSyncDialog = false
                                }.onFailure { err ->
                                    syncError = err.message ?: "양방향 동기화에 실패했습니다."
                                }
                                return@launch
                            }
                            val result = runCatching {
                                withContext(Dispatchers.IO) {
                                    syncClient.publishInkIdempotent(
                                        config = SyncEndpointConfig(
                                            baseUrl = serverUrl,
                                            accountId = accountId,
                                            loginToken = loginToken,
                                        ),
                                        title = saved.title,
                                        tags = listOf("galaxy", "ink"),
                                        idempotencyKey = saved.idempotencyKey,
                                        document = saved.document,
                                        objectId = saved.syncedObjectId,
                                    )
                                }
                            }
                            isSyncing = false
                            result.onSuccess { receipt ->
                                val synced = repository.markSynced(
                                    objectId = receipt.objectId,
                                    revision = receipt.revision,
                                    manifestHash = receipt.manifestHash,
                                    syncedSha256 = saved.sha256,
                                )
                                if (synced != null) {
                                    localState = synced
                                    onNoteSaved(synced)
                                }
                                syncBanner = if (receipt.replayed) {
                                    "동일 키 재전송 확인 (중복 생성 없음 · ${receipt.objectId} rev ${receipt.revision})"
                                } else {
                                    "서버 동기화 완료 (${receipt.objectId} rev ${receipt.revision})"
                                }
                                showSyncDialog = false
                            }.onFailure { err ->
                                syncError = err.message ?: "동기화에 실패했습니다."
                            }
                        }
                    },
                ) {
                    SingleLineLabel(if (isSyncing) "전송 중…" else "게시")
                }
            },
            dismissButton = {
                TextButton(
                    enabled = !isSyncing,
                    onClick = { showSyncDialog = false },
                ) {
                    SingleLineLabel("닫기")
                }
            },
        )
    }
}

@Composable
private fun StatusBadge(
    label: String,
    bg: Color,
    fg: Color,
) {
    Box(
        modifier = Modifier
            .background(bg, RoundedCornerShape(999.dp))
            .padding(horizontal = 10.dp, vertical = 6.dp),
    ) {
        Text(
            text = label,
            color = fg,
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

private fun resolveFileMeta(
    resolver: android.content.ContentResolver,
    uri: Uri,
): Pair<String, Long?> {
    var name: String? = null
    var size: Long? = null
    resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { cursor ->
        if (cursor.moveToFirst()) {
            val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (nameIdx >= 0) {
                name = cursor.getString(nameIdx)?.takeIf { it.isNotBlank() }
            }
            val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
            if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                size = cursor.getLong(sizeIdx).takeIf { it >= 0L }
            }
        }
    }
    val fallback = uri.lastPathSegment?.substringAfterLast('/') ?: "imported-note.pdf"
    return (name ?: fallback) to size
}
