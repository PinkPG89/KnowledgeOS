package dev.pinkpg.knowledgeos.galaxy.storage

import dev.pinkpg.knowledgeos.ink.InkDocumentV1
import dev.pinkpg.knowledgeos.ink.UuidV7
import dev.pinkpg.knowledgeos.ink.decodeInkDocumentV1
import dev.pinkpg.knowledgeos.ink.encode
import java.io.File

enum class VaultNoteKind(val wire: String) {
    MARKDOWN("markdown"),
    INK("knowledge_object");

    companion object {
        fun fromWire(value: String): VaultNoteKind = when (value) {
            "knowledge_object", "ink" -> INK
            else -> MARKDOWN
        }
    }
}

data class VaultNoteSummary(
    val entityId: String,
    val kind: VaultNoteKind,
    val path: String,
    val title: String,
    val revision: Long,
    val contentHash: String,
    val localDirty: Boolean,
    val updatedAtMs: Long,
)

data class VaultNoteRecord(
    val summary: VaultNoteSummary,
    val markdownContent: String? = null,
    val inkDocument: InkDocumentV1? = null,
)

data class GalaxyOutboxEntry(
    val operationId: String,
    val entityId: String,
    val kind: VaultNoteKind,
    val path: String,
    val op: String, // "create", "replace", "upsert_ink_object"
    val baseRevision: Long,
    val baseHash: String?,
    val contentUtf8: String? = null,
    val inkJson: String? = null,
    val createdAtMs: Long,
)

data class GalaxySyncConflict(
    val entityId: String,
    val path: String,
    val reason: String,
    val localContent: String,
    val serverRevision: Long?,
    val serverHash: String?,
    val serverContent: String?,
    val createdAtMs: Long,
)

data class GalaxySyncMeta(
    val syncVaultId: String? = null,
    val logGeneration: String? = null,
    val lastSeq: Long = 0,
    val deviceId: String? = null,
    val deviceToken: String? = null,
    val serverUrl: String? = null,
    val accountId: String? = null,
)

data class LocalNoteSearchHit(
    val entityId: String,
    val kind: VaultNoteKind,
    val path: String,
    val title: String,
    val snippet: String,
    val localDirty: Boolean,
)

/**
 * Galaxy 앱 전용(app-private) 다중 노트(Markdown + Ink) 로컬 저장소입니다.
 * 잠금과 원자적 쓰기 순서는 이 클래스에서 단일 관리하며, 코덱([VaultPersistenceCodec])과
 * 검색([VaultLocalSearch])에 하위 처리를 위임합니다.
 */
class LocalVaultRepository(
    private val rootDir: File,
    private val tokenProtector: DeviceTokenProtector = DeviceTokenCipher.defaultProtector(),
) {
    private val notesDir: File get() = File(rootDir, "notes")
    private val indexFile: File get() = File(rootDir, "vault-index.json")
    private val outboxFile: File get() = File(rootDir, "sync-outbox.json")
    private val conflictsFile: File get() = File(rootDir, "sync-conflicts.json")
    private val metaFile: File get() = File(rootDir, "sync-meta.json")

    @Synchronized
    fun listNotes(): List<VaultNoteSummary> =
        VaultPersistenceCodec.readIndex(indexFile).sortedByDescending { it.updatedAtMs }

    @Synchronized
    fun loadNote(entityId: String): VaultNoteRecord? {
        val summary = VaultPersistenceCodec.readIndex(indexFile)
            .firstOrNull { it.entityId == entityId } ?: return null
        val file = noteFileFor(entityId, summary.kind)
        if (!file.isFile) return null
        val bytes = file.readBytes()
        return when (summary.kind) {
            VaultNoteKind.MARKDOWN -> VaultNoteRecord(
                summary = summary,
                markdownContent = bytes.decodeToString(),
            )
            VaultNoteKind.INK -> VaultNoteRecord(
                summary = summary,
                inkDocument = decodeInkDocumentV1(bytes),
            )
        }
    }

    @Synchronized
    fun createMarkdownNote(
        path: String,
        content: String,
        entityId: String = UuidV7.generate(),
        nowMs: Long = System.currentTimeMillis(),
    ): VaultNoteRecord {
        ensureDirs()
        val bytes = content.encodeToByteArray()
        val hash = LocalInkRepository.sha256Prefixed(bytes)
        val summary = VaultNoteSummary(
            entityId = entityId,
            kind = VaultNoteKind.MARKDOWN,
            path = path,
            title = VaultLocalSearch.extractMarkdownTitle(path, content),
            revision = 0,
            contentHash = hash,
            localDirty = true,
            updatedAtMs = nowMs,
        )
        VaultPersistenceCodec.atomicWriteBytes(noteFileFor(entityId, VaultNoteKind.MARKDOWN), bytes)
        upsertIndexEntry(summary)
        replaceOutboxForEntity(
            GalaxyOutboxEntry(
                operationId = UuidV7.generate(nowMs),
                entityId = entityId,
                kind = VaultNoteKind.MARKDOWN,
                path = path,
                op = "create",
                baseRevision = 0,
                baseHash = null,
                contentUtf8 = content,
                createdAtMs = nowMs,
            ),
        )
        return VaultNoteRecord(summary = summary, markdownContent = content)
    }

    @Synchronized
    fun saveMarkdownEdit(
        entityId: String,
        newContent: String,
        nowMs: Long = System.currentTimeMillis(),
    ): VaultNoteRecord {
        val existing = VaultPersistenceCodec.readIndex(indexFile)
            .firstOrNull { it.entityId == entityId }
            ?: error("Unknown note entityId: $entityId")
        check(existing.kind == VaultNoteKind.MARKDOWN) { "Not a markdown note: $entityId" }

        ensureDirs()
        val bytes = newContent.encodeToByteArray()
        val newHash = LocalInkRepository.sha256Prefixed(bytes)
        val updated = existing.copy(
            title = VaultLocalSearch.extractMarkdownTitle(existing.path, newContent),
            localDirty = true,
            updatedAtMs = nowMs,
        )
        VaultPersistenceCodec.atomicWriteBytes(noteFileFor(entityId, VaultNoteKind.MARKDOWN), bytes)
        upsertIndexEntry(updated)

        val op = if (existing.revision == 0L) "create" else "replace"
        replaceOutboxForEntity(
            GalaxyOutboxEntry(
                operationId = UuidV7.generate(nowMs),
                entityId = entityId,
                kind = VaultNoteKind.MARKDOWN,
                path = existing.path,
                op = op,
                baseRevision = existing.revision,
                baseHash = if (existing.revision == 0L) null else existing.contentHash,
                contentUtf8 = newContent,
                createdAtMs = nowMs,
            ),
        )
        return VaultNoteRecord(
            summary = updated.copy(contentHash = if (existing.revision == 0L) newHash else existing.contentHash),
            markdownContent = newContent,
        )
    }

    @Synchronized
    fun saveInkNoteOffline(
        path: String,
        title: String,
        document: InkDocumentV1,
        entityId: String = document.id,
        nowMs: Long = System.currentTimeMillis(),
    ): VaultNoteRecord {
        ensureDirs()
        val existing = VaultPersistenceCodec.readIndex(indexFile)
            .firstOrNull { it.entityId == entityId }
        val encoded = document.encode()
        val hash = LocalInkRepository.sha256Prefixed(encoded)
        val baseRev = existing?.revision ?: 0L
        val baseHash = if (baseRev > 0L) existing?.contentHash else null
        val summary = VaultNoteSummary(
            entityId = entityId,
            kind = VaultNoteKind.INK,
            path = existing?.path ?: path,
            title = title.ifBlank { "Galaxy 필기 노트" },
            revision = baseRev,
            contentHash = existing?.contentHash ?: hash,
            localDirty = true,
            updatedAtMs = nowMs,
        )
        VaultPersistenceCodec.atomicWriteBytes(noteFileFor(entityId, VaultNoteKind.INK), encoded)
        upsertIndexEntry(summary)
        replaceOutboxForEntity(
            GalaxyOutboxEntry(
                operationId = UuidV7.generate(nowMs),
                entityId = entityId,
                kind = VaultNoteKind.INK,
                path = summary.path,
                op = "upsert_ink_object",
                baseRevision = baseRev,
                baseHash = baseHash,
                inkJson = encoded.decodeToString(),
                createdAtMs = nowMs,
            ),
        )
        return VaultNoteRecord(summary = summary, inkDocument = document)
    }

    @Synchronized
    fun applyRemoteMarkdown(
        entityId: String,
        path: String,
        revision: Long,
        contentHash: String,
        content: String,
        nowMs: Long = System.currentTimeMillis(),
    ): Boolean {
        val existing = VaultPersistenceCodec.readIndex(indexFile)
            .firstOrNull { it.entityId == entityId }
        if (existing != null && existing.localDirty) {
            if (existing.revision == revision && existing.contentHash == contentHash) {
                return false
            }
            val localText = noteFileFor(entityId, VaultNoteKind.MARKDOWN)
                .takeIf { it.isFile }
                ?.readText(Charsets.UTF_8)
                ?: ""
            if (localText != content) {
                putConflict(
                    GalaxySyncConflict(
                        entityId = entityId,
                        path = path,
                        reason = "concurrent offline edit conflict",
                        localContent = localText,
                        serverRevision = revision,
                        serverHash = contentHash,
                        serverContent = content,
                        createdAtMs = nowMs,
                    ),
                )
                return true
            }
        }
        ensureDirs()
        VaultPersistenceCodec.atomicWriteBytes(
            noteFileFor(entityId, VaultNoteKind.MARKDOWN),
            content.encodeToByteArray(),
        )
        upsertIndexEntry(
            VaultNoteSummary(
                entityId = entityId,
                kind = VaultNoteKind.MARKDOWN,
                path = path,
                title = VaultLocalSearch.extractMarkdownTitle(path, content),
                revision = revision,
                contentHash = contentHash,
                localDirty = false,
                updatedAtMs = nowMs,
            ),
        )
        return false
    }

    @Synchronized
    fun applyRemoteInk(
        entityId: String,
        path: String,
        title: String,
        revision: Long,
        manifestHash: String,
        document: InkDocumentV1,
        nowMs: Long = System.currentTimeMillis(),
    ) {
        val existing = VaultPersistenceCodec.readIndex(indexFile)
            .firstOrNull { it.entityId == entityId }
        if (existing != null && existing.localDirty && existing.revision == revision && existing.contentHash == manifestHash) {
            return
        }
        ensureDirs()
        VaultPersistenceCodec.atomicWriteBytes(
            noteFileFor(entityId, VaultNoteKind.INK),
            document.encode(),
        )
        upsertIndexEntry(
            VaultNoteSummary(
                entityId = entityId,
                kind = VaultNoteKind.INK,
                path = path,
                title = title,
                revision = revision,
                contentHash = manifestHash,
                localDirty = false,
                updatedAtMs = nowMs,
            ),
        )
    }

    @Synchronized
    fun applyRemoteDelete(
        entityId: String,
        path: String,
        revision: Long,
        nowMs: Long = System.currentTimeMillis(),
    ): Boolean {
        val existing = VaultPersistenceCodec.readIndex(indexFile)
            .firstOrNull { it.entityId == entityId } ?: return false
        if (existing.localDirty) {
            val localText = noteFileFor(entityId, existing.kind)
                .takeIf { it.isFile }
                ?.readText(Charsets.UTF_8)
                ?: ""
            putConflict(
                GalaxySyncConflict(
                    entityId = entityId,
                    path = path,
                    reason = "remote deleted while local edits pending",
                    localContent = localText,
                    serverRevision = revision,
                    serverHash = null,
                    serverContent = null,
                    createdAtMs = nowMs,
                ),
            )
            return true
        }
        noteFileFor(entityId, existing.kind).delete()
        VaultPersistenceCodec.writeIndex(
            indexFile,
            VaultPersistenceCodec.readIndex(indexFile).filterNot { it.entityId == entityId },
        )
        return false
    }

    @Synchronized
    fun recordPushReceipt(
        operationId: String,
        entityId: String,
        path: String,
        revision: Long,
        contentHash: String?,
        nowMs: Long = System.currentTimeMillis(),
    ) {
        VaultPersistenceCodec.writeOutbox(
            outboxFile,
            VaultPersistenceCodec.readOutbox(outboxFile).filterNot { it.operationId == operationId },
        )
        val existing = VaultPersistenceCodec.readIndex(indexFile)
            .firstOrNull { it.entityId == entityId } ?: return
        upsertIndexEntry(
            existing.copy(
                path = path,
                revision = revision,
                contentHash = contentHash ?: existing.contentHash,
                localDirty = false,
                updatedAtMs = nowMs,
            ),
        )
    }

    @Synchronized
    fun recordPushConflict(operationId: String, conflict: GalaxySyncConflict) {
        VaultPersistenceCodec.writeOutbox(
            outboxFile,
            VaultPersistenceCodec.readOutbox(outboxFile).filterNot { it.operationId == operationId },
        )
        putConflict(conflict)
    }

    @Synchronized
    fun resolveConflict(
        entityId: String,
        keepLocal: Boolean,
        nowMs: Long = System.currentTimeMillis(),
    ): Boolean {
        val conflict = VaultPersistenceCodec.readConflicts(conflictsFile)
            .firstOrNull { it.entityId == entityId } ?: return false
        val existing = VaultPersistenceCodec.readIndex(indexFile)
            .firstOrNull { it.entityId == entityId }
        val serverRev = conflict.serverRevision ?: existing?.revision ?: 1L
        val serverHash = conflict.serverHash ?: existing?.contentHash ?: ""
        VaultPersistenceCodec.writeOutbox(
            outboxFile,
            VaultPersistenceCodec.readOutbox(outboxFile).filterNot { it.entityId == entityId },
        )

        if (!keepLocal && conflict.serverContent != null) {
            ensureDirs()
            VaultPersistenceCodec.atomicWriteBytes(
                noteFileFor(entityId, VaultNoteKind.MARKDOWN),
                conflict.serverContent.encodeToByteArray(),
            )
            upsertIndexEntry(
                VaultNoteSummary(
                    entityId = entityId,
                    kind = VaultNoteKind.MARKDOWN,
                    path = conflict.path,
                    title = VaultLocalSearch.extractMarkdownTitle(conflict.path, conflict.serverContent),
                    revision = serverRev,
                    contentHash = serverHash,
                    localDirty = false,
                    updatedAtMs = nowMs,
                ),
            )
        } else {
            val localText = noteFileFor(entityId, VaultNoteKind.MARKDOWN)
                .takeIf { it.isFile }
                ?.readText(Charsets.UTF_8)
                ?: conflict.localContent
            ensureDirs()
            VaultPersistenceCodec.atomicWriteBytes(
                noteFileFor(entityId, VaultNoteKind.MARKDOWN),
                localText.encodeToByteArray(),
            )
            upsertIndexEntry(
                VaultNoteSummary(
                    entityId = entityId,
                    kind = VaultNoteKind.MARKDOWN,
                    path = conflict.path,
                    title = VaultLocalSearch.extractMarkdownTitle(conflict.path, localText),
                    revision = serverRev,
                    contentHash = serverHash,
                    localDirty = true,
                    updatedAtMs = nowMs,
                ),
            )
            replaceOutboxForEntity(
                GalaxyOutboxEntry(
                    operationId = UuidV7.generate(nowMs),
                    entityId = entityId,
                    kind = VaultNoteKind.MARKDOWN,
                    path = conflict.path,
                    op = "replace",
                    baseRevision = serverRev,
                    baseHash = serverHash,
                    contentUtf8 = localText,
                    createdAtMs = nowMs,
                ),
            )
        }
        VaultPersistenceCodec.writeConflicts(
            conflictsFile,
            VaultPersistenceCodec.readConflicts(conflictsFile).filterNot { it.entityId == entityId },
        )
        return true
    }

    @Synchronized
    fun searchNotes(rawQuery: String): List<LocalNoteSearchHit> =
        VaultLocalSearch.search(
            entries = VaultPersistenceCodec.readIndex(indexFile),
            rawQuery = rawQuery,
            resolveFile = ::noteFileFor,
        )

    @Synchronized
    fun listOutbox(): List<GalaxyOutboxEntry> = VaultPersistenceCodec.readOutbox(outboxFile)

    @Synchronized
    fun listConflicts(): List<GalaxySyncConflict> = VaultPersistenceCodec.readConflicts(conflictsFile)

    @Synchronized
    fun loadSyncMeta(): GalaxySyncMeta = VaultPersistenceCodec.readSyncMeta(metaFile, tokenProtector)

    @Synchronized
    fun saveSyncMeta(meta: GalaxySyncMeta) {
        ensureDirs()
        VaultPersistenceCodec.writeSyncMeta(metaFile, meta, tokenProtector)
    }

    private fun ensureDirs() {
        rootDir.mkdirs()
        notesDir.mkdirs()
    }

    private fun noteFileFor(entityId: String, kind: VaultNoteKind): File {
        val ext = if (kind == VaultNoteKind.INK) "kosink.json" else "md"
        return File(notesDir, "$entityId.$ext")
    }

    private fun upsertIndexEntry(summary: VaultNoteSummary) {
        val current = VaultPersistenceCodec.readIndex(indexFile)
            .filterNot { it.entityId == summary.entityId } + summary
        VaultPersistenceCodec.writeIndex(indexFile, current)
    }

    private fun replaceOutboxForEntity(entry: GalaxyOutboxEntry) {
        val updated = VaultPersistenceCodec.readOutbox(outboxFile)
            .filterNot { it.entityId == entry.entityId } + entry
        VaultPersistenceCodec.writeOutbox(outboxFile, updated)
    }

    private fun putConflict(conflict: GalaxySyncConflict) {
        val updated = VaultPersistenceCodec.readConflicts(conflictsFile)
            .filterNot { it.entityId == conflict.entityId } + conflict
        VaultPersistenceCodec.writeConflicts(conflictsFile, updated)
    }
}
