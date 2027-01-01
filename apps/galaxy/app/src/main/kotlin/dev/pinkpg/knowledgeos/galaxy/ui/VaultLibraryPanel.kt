package dev.pinkpg.knowledgeos.galaxy.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.pinkpg.knowledgeos.galaxy.storage.GalaxySyncConflict
import dev.pinkpg.knowledgeos.galaxy.storage.LocalVaultRepository
import dev.pinkpg.knowledgeos.galaxy.storage.VaultNoteKind
import dev.pinkpg.knowledgeos.galaxy.storage.VaultNoteSummary

private const val COMPACT_LAYOUT_BREAKPOINT_DP = 720f
private const val COMPACT_EFFECTIVE_WIDTH_DP = 640f

/**
 * 좁은 세로 화면(예: 1080×2400 폰)이나 시스템 글꼴 확대(fontScale > 1.0)에서
 * 2단 분할로 인해 경로 입력란이 협소해지거나 저장 버튼이 글자 단위로 줄바꿈되는 것을
 * 방지하기 위해 단일 컬럼 전환 여부를 계산합니다.
 */
internal fun shouldUseCompactVaultLayout(availableWidthDp: Float, fontScale: Float): Boolean {
    val safeScale = fontScale.coerceAtLeast(1f)
    return availableWidthDp < COMPACT_LAYOUT_BREAKPOINT_DP ||
        (availableWidthDp / safeScale) < COMPACT_EFFECTIVE_WIDTH_DP
}

@Composable
fun VaultLibraryPanel(
    vaultRepository: LocalVaultRepository,
    notes: List<VaultNoteSummary>,
    conflicts: List<GalaxySyncConflict>,
    outboxCount: Int,
    onRefresh: () -> Unit,
    onOpenInkNote: (String) -> Unit,
    onRequestTwoWaySync: () -> Unit,
    onRequestImportFile: () -> Unit,
    onResolveConflict: (entityId: String, keepLocal: Boolean) -> Unit,
) {
    var searchQuery by remember { mutableStateOf("") }
    var newNotePath by remember { mutableStateOf("galaxy/새 메모.md") }
    var editingEntityId by remember { mutableStateOf<String?>(null) }
    var editingMarkdown by remember { mutableStateOf("") }

    val visibleNotes = remember(notes, searchQuery) {
        if (searchQuery.isBlank()) {
            notes
        } else {
            val hitIds = vaultRepository.searchNotes(searchQuery).map { it.entityId }.toSet()
            notes.filter { it.entityId in hitIds }
        }
    }

    val fontScale = LocalDensity.current.fontScale

    BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
        val compactLayout = shouldUseCompactVaultLayout(maxWidth.value, fontScale)

        val openNote: (VaultNoteSummary) -> Unit = { note ->
            if (note.kind == VaultNoteKind.INK) {
                onOpenInkNote(note.entityId)
            } else {
                val loaded = vaultRepository.loadNote(note.entityId)
                editingEntityId = note.entityId
                editingMarkdown = loaded?.markdownContent.orEmpty()
            }
        }

        val createMarkdownNote: () -> Unit = {
            val trimmed = newNotePath.trim()
            val created = vaultRepository.createMarkdownNote(
                path = trimmed,
                content = "# ${trimmed.substringAfterLast('/').removeSuffix(".md")}\n\n",
            )
            editingEntityId = created.summary.entityId
            editingMarkdown = created.markdownContent.orEmpty()
            onRefresh()
        }

        if (compactLayout) {
            val activeId = editingEntityId
            if (activeId == null) {
                VaultNoteListPane(
                    modifier = Modifier.fillMaxSize(),
                    notes = notes,
                    visibleNotes = visibleNotes,
                    conflicts = conflicts,
                    outboxCount = outboxCount,
                    searchQuery = searchQuery,
                    onSearchQueryChange = { searchQuery = it },
                    newNotePath = newNotePath,
                    onNewNotePathChange = { newNotePath = it },
                    editingEntityId = editingEntityId,
                    onCreateMarkdownNote = createMarkdownNote,
                    onOpenNote = openNote,
                    onRequestTwoWaySync = onRequestTwoWaySync,
                    onRequestImportFile = onRequestImportFile,
                    onResolveConflict = onResolveConflict,
                )
            } else {
                VaultMarkdownEditorPane(
                    modifier = Modifier.fillMaxSize(),
                    activeId = activeId,
                    activePath = notes.firstOrNull { it.entityId == activeId }?.path ?: activeId,
                    editingMarkdown = editingMarkdown,
                    onEditingMarkdownChange = { editingMarkdown = it },
                    showBackToList = true,
                    onBackToList = { editingEntityId = null },
                    onSaveOffline = {
                        vaultRepository.saveMarkdownEdit(activeId, editingMarkdown)
                        onRefresh()
                    },
                )
            }
        } else {
            Row(
                modifier = Modifier.fillMaxSize(),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                VaultNoteListPane(
                    modifier = Modifier
                        .weight(0.45f)
                        .fillMaxSize(),
                    notes = notes,
                    visibleNotes = visibleNotes,
                    conflicts = conflicts,
                    outboxCount = outboxCount,
                    searchQuery = searchQuery,
                    onSearchQueryChange = { searchQuery = it },
                    newNotePath = newNotePath,
                    onNewNotePathChange = { newNotePath = it },
                    editingEntityId = editingEntityId,
                    onCreateMarkdownNote = createMarkdownNote,
                    onOpenNote = openNote,
                    onRequestTwoWaySync = onRequestTwoWaySync,
                    onRequestImportFile = onRequestImportFile,
                    onResolveConflict = onResolveConflict,
                )
                VaultMarkdownEditorPane(
                    modifier = Modifier
                        .weight(0.55f)
                        .fillMaxSize(),
                    activeId = editingEntityId,
                    activePath = editingEntityId?.let { id ->
                        notes.firstOrNull { it.entityId == id }?.path ?: id
                    },
                    editingMarkdown = editingMarkdown,
                    onEditingMarkdownChange = { editingMarkdown = it },
                    showBackToList = false,
                    onBackToList = {},
                    onSaveOffline = {
                        val id = editingEntityId ?: return@VaultMarkdownEditorPane
                        vaultRepository.saveMarkdownEdit(id, editingMarkdown)
                        onRefresh()
                    },
                )
            }
        }
    }
}

@Composable
private fun VaultNoteListPane(
    modifier: Modifier,
    notes: List<VaultNoteSummary>,
    visibleNotes: List<VaultNoteSummary>,
    conflicts: List<GalaxySyncConflict>,
    outboxCount: Int,
    searchQuery: String,
    onSearchQueryChange: (String) -> Unit,
    newNotePath: String,
    onNewNotePathChange: (String) -> Unit,
    editingEntityId: String?,
    onCreateMarkdownNote: () -> Unit,
    onOpenNote: (VaultNoteSummary) -> Unit,
    onRequestTwoWaySync: () -> Unit,
    onRequestImportFile: () -> Unit,
    onResolveConflict: (entityId: String, keepLocal: Boolean) -> Unit,
) {
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(12.dp),
        color = Color.White,
        border = BorderStroke(1.dp, Color(0xFFE2E8F0)),
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "다중 노트 (${notes.size}) · 대기 ${outboxCount}건",
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )

            FlowRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                OutlinedButton(onClick = onRequestImportFile) {
                    SingleLineLabel("PDF/SDOCX 가져오기")
                }
                Button(onClick = onRequestTwoWaySync) {
                    SingleLineLabel("양방향 동기화")
                }
            }

            OutlinedTextField(
                value = searchQuery,
                onValueChange = onSearchQueryChange,
                label = { SingleLineLabel("로컬 한글 검색 (제목·경로·본문)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )

            // 경로 입력란은 전체 폭을 단독으로 확보하고 추가 버튼을 별도 행에 배치해 협소 현상을 차단합니다.
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                OutlinedTextField(
                    value = newNotePath,
                    onValueChange = onNewNotePathChange,
                    label = { SingleLineLabel("새 Markdown 경로") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.End,
                ) {
                    OutlinedButton(
                        enabled = newNotePath.trim().endsWith(".md"),
                        onClick = onCreateMarkdownNote,
                    ) {
                        SingleLineLabel("새 노트 추가")
                    }
                }
            }

            if (conflicts.isNotEmpty()) {
                Surface(
                    color = Color(0xFFFEF3C7),
                    shape = RoundedCornerShape(8.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(8.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = "동기화 충돌 ${conflicts.size}건 (로컬·서버 원본 보존)",
                            style = MaterialTheme.typography.labelMedium,
                            color = Color(0xFF92400E),
                            fontWeight = FontWeight.Bold,
                        )
                        conflicts.forEach { conflict ->
                            Column(
                                modifier = Modifier.fillMaxWidth(),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Text(
                                    text = conflict.path,
                                    style = MaterialTheme.typography.bodySmall,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                FlowRow(
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    verticalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    OutlinedButton(onClick = { onResolveConflict(conflict.entityId, true) }) {
                                        SingleLineLabel("로컬 유지")
                                    }
                                    OutlinedButton(onClick = { onResolveConflict(conflict.entityId, false) }) {
                                        SingleLineLabel("서버 적용")
                                    }
                                }
                            }
                        }
                    }
                }
            }

            LazyColumn(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                items(visibleNotes, key = { it.entityId }) { note ->
                    Surface(
                        shape = RoundedCornerShape(8.dp),
                        color = if (note.entityId == editingEntityId) Color(0xFFEFF6FF) else Color(0xFFF8FAFC),
                        border = BorderStroke(1.dp, Color(0xFFE2E8F0)),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(10.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(
                                text = note.title,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = "${note.path} · ${if (note.kind == VaultNoteKind.INK) "Ink" else "MD"} · r${note.revision}${if (note.localDirty) " · 전송 대기" else ""}",
                                style = MaterialTheme.typography.labelSmall,
                                color = Color(0xFF64748B),
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.End,
                            ) {
                                OutlinedButton(onClick = { onOpenNote(note) }) {
                                    SingleLineLabel(if (note.kind == VaultNoteKind.INK) "필기 열기" else "열기")
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun VaultMarkdownEditorPane(
    modifier: Modifier,
    activeId: String?,
    activePath: String?,
    editingMarkdown: String,
    onEditingMarkdownChange: (String) -> Unit,
    showBackToList: Boolean,
    onBackToList: () -> Unit,
    onSaveOffline: () -> Unit,
) {
    Surface(
        modifier = modifier,
        shape = RoundedCornerShape(12.dp),
        color = Color.White,
        border = BorderStroke(1.dp, Color(0xFFE2E8F0)),
    ) {
        if (activeId == null) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(24.dp),
                verticalArrangement = Arrangement.Center,
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text("목록에서 Markdown 노트를 선택하거나 새 노트를 추가하세요.")
            }
        } else {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = activePath ?: activeId,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                FlowRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (showBackToList) {
                        OutlinedButton(onClick = onBackToList) {
                            SingleLineLabel("목록으로")
                        }
                    }
                    Button(onClick = onSaveOffline) {
                        SingleLineLabel("오프라인 저장")
                    }
                }
                OutlinedTextField(
                    value = editingMarkdown,
                    onValueChange = onEditingMarkdownChange,
                    modifier = Modifier
                        .fillMaxWidth()
                        .weight(1f),
                    label = { SingleLineLabel("Markdown 원문") },
                )
            }
        }
    }
}

@Composable
internal fun SingleLineLabel(text: String) {
    Text(
        text = text,
        maxLines = 1,
        softWrap = false,
        overflow = TextOverflow.Ellipsis,
    )
}
