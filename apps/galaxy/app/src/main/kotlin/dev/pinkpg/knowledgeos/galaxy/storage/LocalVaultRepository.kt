package dev.pinkpg.knowledgeos.galaxy.storage

import dev.pinkpg.knowledgeos.ink.InkDocumentV1
import dev.pinkpg.knowledgeos.ink.UuidV7
import dev.pinkpg.knowledgeos.ink.decodeInkDocumentV1
import dev.pinkpg.knowledgeos.ink.encode
import java.io.File
import java.io.FileOutputStream
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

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
 * 모든 노트 원문, 영속 outbox, 충돌 기록, 동기화 커서를 `tmp -> fsync -> rename`으로 원자 보존하며
 * 오프라인 상태에서 다중 노트 열람·편집·로컬 한글 검색과 재실행 복원을 지원합니다.
 */
class LocalVaultRepository(private val rootDir: File) {
    private val notesDir: File get() = File(rootDir, "notes")
    private val indexFile: File get() = File(rootDir, "vault-index.json")
    private val outboxFile: File get() = File(rootDir, "sync-outbox.json")
    private val conflictsFile: File get() = File(rootDir, "sync-conflicts.json")
    private val metaFile: File get() = File(rootDir, "sync-meta.json")

    @Synchronized
    fun listNotes(): List<VaultNoteSummary> = readIndex().sortedByDescending { it.updatedAtMs }

    @Synchronized
    fun loadNote(entityId: String): VaultNoteRecord? {
        val summary = readIndex().firstOrNull { it.entityId == entityId } ?: return null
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
        val title = extractMarkdownTitle(path, content)
        val summary = VaultNoteSummary(
            entityId = entityId,
            kind = VaultNoteKind.MARKDOWN,
            path = path,
            title = title,
            revision = 0,
            contentHash = hash,
            localDirty = true,
            updatedAtMs = nowMs,
        )
        atomicWriteBytes(noteFileFor(entityId, VaultNoteKind.MARKDOWN), bytes)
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
        val existing = readIndex().firstOrNull { it.entityId == entityId }
            ?: error("Unknown note entityId: $entityId")
        check(existing.kind == VaultNoteKind.MARKDOWN) { "Not a markdown note: $entityId" }

        ensureDirs()
        val bytes = newContent.encodeToByteArray()
        val newHash = LocalInkRepository.sha256Prefixed(bytes)
        val updated = existing.copy(
            title = extractMarkdownTitle(existing.path, newContent),
            localDirty = true,
            updatedAtMs = nowMs,
        )
        atomicWriteBytes(noteFileFor(entityId, VaultNoteKind.MARKDOWN), bytes)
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
        val existing = readIndex().firstOrNull { it.entityId == entityId }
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
        atomicWriteBytes(noteFileFor(entityId, VaultNoteKind.INK), encoded)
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
        val existing = readIndex().firstOrNull { it.entityId == entityId }
        if (existing != null && existing.localDirty) {
            val localText = noteFileFor(entityId, VaultNoteKind.MARKDOWN)
                .takeIf { it.isFile }
                ?.readText(Charsets.UTF_8)
                ?: ""
            if (existing.revision == revision && existing.contentHash == contentHash) {
                return false
            }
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
        atomicWriteBytes(noteFileFor(entityId, VaultNoteKind.MARKDOWN), content.encodeToByteArray())
        upsertIndexEntry(
            VaultNoteSummary(
                entityId = entityId,
                kind = VaultNoteKind.MARKDOWN,
                path = path,
                title = extractMarkdownTitle(path, content),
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
        val existing = readIndex().firstOrNull { it.entityId == entityId }
        if (existing != null && existing.localDirty && existing.revision == revision && existing.contentHash == manifestHash) {
            return
        }
        ensureDirs()
        atomicWriteBytes(noteFileFor(entityId, VaultNoteKind.INK), document.encode())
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
    fun applyRemoteDelete(entityId: String, path: String, revision: Long, nowMs: Long = System.currentTimeMillis()): Boolean {
        val existing = readIndex().firstOrNull { it.entityId == entityId } ?: return false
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
        writeIndex(readIndex().filterNot { it.entityId == entityId })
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
        writeOutbox(readOutbox().filterNot { it.operationId == operationId })
        val existing = readIndex().firstOrNull { it.entityId == entityId } ?: return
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
    fun recordPushConflict(
        operationId: String,
        conflict: GalaxySyncConflict,
    ) {
        writeOutbox(readOutbox().filterNot { it.operationId == operationId })
        putConflict(conflict)
    }

    @Synchronized
    fun resolveConflict(
        entityId: String,
        keepLocal: Boolean,
        nowMs: Long = System.currentTimeMillis(),
    ): Boolean {
        val conflict = readConflicts().firstOrNull { it.entityId == entityId } ?: return false
        val existing = readIndex().firstOrNull { it.entityId == entityId }
        val serverRev = conflict.serverRevision ?: existing?.revision ?: 1L
        val serverHash = conflict.serverHash ?: existing?.contentHash ?: ""
        writeOutbox(readOutbox().filterNot { it.entityId == entityId })

        if (!keepLocal && conflict.serverContent != null) {
            ensureDirs()
            atomicWriteBytes(
                noteFileFor(entityId, VaultNoteKind.MARKDOWN),
                conflict.serverContent.encodeToByteArray(),
            )
            upsertIndexEntry(
                VaultNoteSummary(
                    entityId = entityId,
                    kind = VaultNoteKind.MARKDOWN,
                    path = conflict.path,
                    title = extractMarkdownTitle(conflict.path, conflict.serverContent),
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
            atomicWriteBytes(
                noteFileFor(entityId, VaultNoteKind.MARKDOWN),
                localText.encodeToByteArray(),
            )
            upsertIndexEntry(
                VaultNoteSummary(
                    entityId = entityId,
                    kind = VaultNoteKind.MARKDOWN,
                    path = conflict.path,
                    title = extractMarkdownTitle(conflict.path, localText),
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
        writeConflicts(readConflicts().filterNot { it.entityId == entityId })
        return true
    }

    @Synchronized
    fun searchNotes(rawQuery: String): List<LocalNoteSearchHit> {
        val tokens = rawQuery.trim().lowercase().split(Regex("\\s+")).filter { it.isNotEmpty() }
        if (tokens.isEmpty()) return emptyList()

        val hits = mutableListOf<LocalNoteSearchHit>()
        for (summary in readIndex()) {
            val body = when (summary.kind) {
                VaultNoteKind.MARKDOWN -> noteFileFor(summary.entityId, summary.kind)
                    .takeIf { it.isFile }
                    ?.readText(Charsets.UTF_8)
                    ?: ""
                VaultNoteKind.INK -> noteFileFor(summary.entityId, summary.kind)
                    .takeIf { it.isFile }
                    ?.let { file ->
                        runCatching {
                            val doc = decodeInkDocumentV1(file.readBytes())
                            doc.extensions["com.knowledgeos.handwriting_text"]
                                ?.jsonObject
                                ?.values
                                ?.joinToString("\n") { it.jsonPrimitive.content }
                                .orEmpty()
                        }.getOrDefault("")
                    }
                    ?: ""
            }
            val haystack = "${summary.path}\n${summary.title}\n$body".lowercase()
            if (tokens.all { haystack.contains(it) }) {
                hits += LocalNoteSearchHit(
                    entityId = summary.entityId,
                    kind = summary.kind,
                    path = summary.path,
                    title = summary.title,
                    snippet = buildSnippet(body.ifBlank { summary.title }, tokens.first()),
                    localDirty = summary.localDirty,
                )
            }
        }
        return hits.sortedBy { it.path }
    }

    @Synchronized
    fun listOutbox(): List<GalaxyOutboxEntry> = readOutbox()

    @Synchronized
    fun listConflicts(): List<GalaxySyncConflict> = readConflicts()

    @Synchronized
    fun loadSyncMeta(): GalaxySyncMeta {
        if (!metaFile.isFile) return GalaxySyncMeta()
        return runCatching {
            val obj = Json.parseToJsonElement(metaFile.readText(Charsets.UTF_8)).jsonObject
            GalaxySyncMeta(
                syncVaultId = obj["sync_vault_id"]?.jsonPrimitive?.content,
                logGeneration = obj["log_generation"]?.jsonPrimitive?.content,
                lastSeq = obj["last_seq"]?.jsonPrimitive?.longOrNull ?: 0L,
                deviceId = obj["device_id"]?.jsonPrimitive?.content,
                deviceToken = obj["device_token"]?.jsonPrimitive?.content,
                serverUrl = obj["server_url"]?.jsonPrimitive?.content,
                accountId = obj["account_id"]?.jsonPrimitive?.content,
            )
        }.getOrDefault(GalaxySyncMeta())
    }

    @Synchronized
    fun saveSyncMeta(meta: GalaxySyncMeta) {
        ensureDirs()
        val encoded = buildJsonObject {
            meta.syncVaultId?.let { put("sync_vault_id", it) }
            meta.logGeneration?.let { put("log_generation", it) }
            put("last_seq", meta.lastSeq)
            meta.deviceId?.let { put("device_id", it) }
            meta.deviceToken?.let { put("device_token", it) }
            meta.serverUrl?.let { put("server_url", it) }
            meta.accountId?.let { put("account_id", it) }
        }.toString().encodeToByteArray()
        atomicWriteBytes(metaFile, encoded)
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
        val current = readIndex().filterNot { it.entityId == summary.entityId } + summary
        writeIndex(current)
    }

    private fun readIndex(): List<VaultNoteSummary> {
        if (!indexFile.isFile) return emptyList()
        return runCatching {
            val arr = Json.parseToJsonElement(indexFile.readText(Charsets.UTF_8)).jsonArray
            arr.map { el ->
                val obj = el.jsonObject
                VaultNoteSummary(
                    entityId = obj.getValue("entity_id").jsonPrimitive.content,
                    kind = VaultNoteKind.fromWire(obj.getValue("kind").jsonPrimitive.content),
                    path = obj.getValue("path").jsonPrimitive.content,
                    title = obj.getValue("title").jsonPrimitive.content,
                    revision = obj.getValue("revision").jsonPrimitive.long,
                    contentHash = obj.getValue("content_hash").jsonPrimitive.content,
                    localDirty = obj["local_dirty"]?.jsonPrimitive?.booleanOrNull ?: false,
                    updatedAtMs = obj.getValue("updated_at_ms").jsonPrimitive.long,
                )
            }
        }.getOrDefault(emptyList())
    }

    private fun writeIndex(items: List<VaultNoteSummary>) {
        ensureDirs()
        val arr = buildJsonArray {
            for (item in items) {
                add(
                    buildJsonObject {
                        put("entity_id", item.entityId)
                        put("kind", item.kind.wire)
                        put("path", item.path)
                        put("title", item.title)
                        put("revision", item.revision)
                        put("content_hash", item.contentHash)
                        put("local_dirty", item.localDirty)
                        put("updated_at_ms", item.updatedAtMs)
                    },
                )
            }
        }
        atomicWriteBytes(indexFile, arr.toString().encodeToByteArray())
    }

    private fun replaceOutboxForEntity(entry: GalaxyOutboxEntry) {
        val updated = readOutbox().filterNot { it.entityId == entry.entityId } + entry
        writeOutbox(updated)
    }

    private fun readOutbox(): List<GalaxyOutboxEntry> {
        if (!outboxFile.isFile) return emptyList()
        return runCatching {
            val arr: JsonArray = Json.parseToJsonElement(outboxFile.readText(Charsets.UTF_8)).jsonArray
            arr.map { el ->
                val obj: JsonObject = el.jsonObject
                GalaxyOutboxEntry(
                    operationId = obj.getValue("operation_id").jsonPrimitive.content,
                    entityId = obj.getValue("entity_id").jsonPrimitive.content,
                    kind = VaultNoteKind.fromWire(obj.getValue("kind").jsonPrimitive.content),
                    path = obj.getValue("path").jsonPrimitive.content,
                    op = obj.getValue("op").jsonPrimitive.content,
                    baseRevision = obj.getValue("base_revision").jsonPrimitive.long,
                    baseHash = obj["base_hash"]?.jsonPrimitive?.content,
                    contentUtf8 = obj["content_utf8"]?.jsonPrimitive?.content,
                    inkJson = obj["ink_json"]?.jsonPrimitive?.content,
                    createdAtMs = obj.getValue("created_at_ms").jsonPrimitive.long,
                )
            }
        }.getOrDefault(emptyList())
    }

    private fun writeOutbox(items: List<GalaxyOutboxEntry>) {
        ensureDirs()
        val arr = buildJsonArray {
            for (item in items) {
                add(
                    buildJsonObject {
                        put("operation_id", item.operationId)
                        put("entity_id", item.entityId)
                        put("kind", item.kind.wire)
                        put("path", item.path)
                        put("op", item.op)
                        put("base_revision", item.baseRevision)
                        item.baseHash?.let { put("base_hash", it) }
                        item.contentUtf8?.let { put("content_utf8", it) }
                        item.inkJson?.let { put("ink_json", it) }
                        put("created_at_ms", item.createdAtMs)
                    },
                )
            }
        }
        atomicWriteBytes(outboxFile, arr.toString().encodeToByteArray())
    }

    private fun putConflict(conflict: GalaxySyncConflict) {
        val updated = readConflicts().filterNot { it.entityId == conflict.entityId } + conflict
        writeConflicts(updated)
    }

    private fun readConflicts(): List<GalaxySyncConflict> {
        if (!conflictsFile.isFile) return emptyList()
        return runCatching {
            val arr = Json.parseToJsonElement(conflictsFile.readText(Charsets.UTF_8)).jsonArray
            arr.map { el ->
                val obj = el.jsonObject
                GalaxySyncConflict(
                    entityId = obj.getValue("entity_id").jsonPrimitive.content,
                    path = obj.getValue("path").jsonPrimitive.content,
                    reason = obj.getValue("reason").jsonPrimitive.content,
                    localContent = obj.getValue("local_content").jsonPrimitive.content,
                    serverRevision = obj["server_revision"]?.jsonPrimitive?.longOrNull,
                    serverHash = obj["server_hash"]?.jsonPrimitive?.content,
                    serverContent = obj["server_content"]?.jsonPrimitive?.content,
                    createdAtMs = obj.getValue("created_at_ms").jsonPrimitive.long,
                )
            }
        }.getOrDefault(emptyList())
    }

    private fun writeConflicts(items: List<GalaxySyncConflict>) {
        ensureDirs()
        val arr = buildJsonArray {
            for (item in items) {
                add(
                    buildJsonObject {
                        put("entity_id", item.entityId)
                        put("path", item.path)
                        put("reason", item.reason)
                        put("local_content", item.localContent)
                        item.serverRevision?.let { put("server_revision", it) }
                        item.serverHash?.let { put("server_hash", it) }
                        item.serverContent?.let { put("server_content", it) }
                        put("created_at_ms", item.createdAtMs)
                    },
                )
            }
        }
        atomicWriteBytes(conflictsFile, arr.toString().encodeToByteArray())
    }

    private fun atomicWriteBytes(target: File, bytes: ByteArray) {
        val temp = File(target.parentFile, ".${target.name}.${System.nanoTime()}.tmp")
        try {
            FileOutputStream(temp).use { fos ->
                fos.write(bytes)
                fos.flush()
                fos.fd.sync()
            }
            if (!temp.renameTo(target)) {
                if (target.exists() && !target.delete()) {
                    error("Failed to replace ${target.name}")
                }
                check(temp.renameTo(target)) { "Atomic rename failed for ${target.name}" }
            }
        } catch (t: Throwable) {
            temp.delete()
            throw t
        }
    }

    companion object {
        fun extractMarkdownTitle(path: String, content: String): String {
            for (line in content.lineSequence()) {
                val trimmed = line.trim()
                if (trimmed.startsWith("# ")) {
                    val heading = trimmed.removePrefix("# ").trim()
                    if (heading.isNotEmpty()) return heading
                }
            }
            val name = path.substringAfterLast('/')
            return name.removeSuffix(".md").ifBlank { "제목 없음" }
        }

        private fun buildSnippet(content: String, token: String): String {
            val flat = content.replace(Regex("\\s+"), " ").trim()
            if (flat.isEmpty()) return ""
            val idx = flat.lowercase().indexOf(token)
            if (idx < 0) return flat.take(100)
            val start = (idx - 24).coerceAtLeast(0)
            val end = (idx + token.length + 64).coerceAtMost(flat.length)
            val prefix = if (start > 0) "…" else ""
            val suffix = if (end < flat.length) "…" else ""
            return "$prefix${flat.substring(start, end)}$suffix"
        }
    }
}
