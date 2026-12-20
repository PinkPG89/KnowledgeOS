package dev.pinkpg.knowledgeos.galaxy.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.pinkpg.knowledgeos.galaxy.storage.GalaxySyncConflict
import dev.pinkpg.knowledgeos.galaxy.storage.LocalVaultRepository
import dev.pinkpg.knowledgeos.galaxy.storage.VaultNoteKind
import dev.pinkpg.knowledgeos.galaxy.storage.VaultNoteSummary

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

    Row(
        modifier = Modifier.fillMaxSize(),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        // 좌측: 다중 노트 목록 + 오프라인 검색 + 충돌 해결
        Surface(
            modifier = Modifier
                .weight(0.45f)
                .fillMaxSize(),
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
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = "다중 노트 (${notes.size}) · 대기 ${outboxCount}건",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        OutlinedButton(onClick = onRequestImportFile) {
                            Text("PDF/SDOCX 가져오기")
                        }
                        Button(onClick = onRequestTwoWaySync) {
                            Text("양방향 동기화")
                        }
                    }
                }

                OutlinedTextField(
                    value = searchQuery,
                    onValueChange = { searchQuery = it },
                    label = { Text("로컬 한글 검색 (제목·경로·본문)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    OutlinedTextField(
                        value = newNotePath,
                        onValueChange = { newNotePath = it },
                        label = { Text("새 Markdown 경로") },
                        singleLine = true,
                        modifier = Modifier.weight(1f),
                    )
                    OutlinedButton(
                        enabled = newNotePath.trim().endsWith(".md"),
                        onClick = {
                            val trimmed = newNotePath.trim()
                            val created = vaultRepository.createMarkdownNote(
                                path = trimmed,
                                content = "# ${trimmed.substringAfterLast('/').removeSuffix(".md")}\n\n",
                            )
                            editingEntityId = created.summary.entityId
                            editingMarkdown = created.markdownContent.orEmpty()
                            onRefresh()
                        },
                    ) {
                        Text("추가")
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
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(
                                        text = conflict.path,
                                        style = MaterialTheme.typography.bodySmall,
                                        modifier = Modifier.weight(1f),
                                    )
                                    OutlinedButton(onClick = { onResolveConflict(conflict.entityId, true) }) {
                                        Text("로컬 유지")
                                    }
                                    OutlinedButton(onClick = { onResolveConflict(conflict.entityId, false) }) {
                                        Text("서버 적용")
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
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = note.title,
                                        style = MaterialTheme.typography.bodyMedium,
                                        fontWeight = FontWeight.Medium,
                                    )
                                    Text(
                                        text = "${note.path} · ${if (note.kind == VaultNoteKind.INK) "Ink" else "MD"} · r${note.revision}${if (note.localDirty) " · 전송 대기" else ""}",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = Color(0xFF64748B),
                                    )
                                }
                                OutlinedButton(
                                    onClick = {
                                        if (note.kind == VaultNoteKind.INK) {
                                            onOpenInkNote(note.entityId)
                                        } else {
                                            val loaded = vaultRepository.loadNote(note.entityId)
                                            editingEntityId = note.entityId
                                            editingMarkdown = loaded?.markdownContent.orEmpty()
                                        }
                                    },
                                ) {
                                    Text(if (note.kind == VaultNoteKind.INK) "필기 열기" else "열기")
                                }
                            }
                        }
                    }
                }
            }
        }

        // 우측: Markdown 오프라인 열람·편집기
        Surface(
            modifier = Modifier
                .weight(0.55f)
                .fillMaxSize(),
            shape = RoundedCornerShape(12.dp),
            color = Color.White,
            border = BorderStroke(1.dp, Color(0xFFE2E8F0)),
        ) {
            val activeId = editingEntityId
            if (activeId == null) {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(24.dp),
                    verticalArrangement = Arrangement.Center,
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text("좌측 목록에서 Markdown 노트를 선택하거나 새 노트를 추가하세요.")
                }
            } else {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = notes.firstOrNull { it.entityId == activeId }?.path ?: activeId,
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Button(
                            onClick = {
                                vaultRepository.saveMarkdownEdit(activeId, editingMarkdown)
                                onRefresh()
                            },
                        ) {
                            Text("오프라인 저장")
                        }
                    }
                    OutlinedTextField(
                        value = editingMarkdown,
                        onValueChange = { editingMarkdown = it },
                        modifier = Modifier
                            .fillMaxWidth()
                            .weight(1f),
                        label = { Text("Markdown 원문") },
                    )
                }
            }
        }
    }
}
