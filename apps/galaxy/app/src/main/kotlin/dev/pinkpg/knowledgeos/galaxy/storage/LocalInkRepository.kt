package dev.pinkpg.knowledgeos.galaxy.storage

import dev.pinkpg.knowledgeos.ink.InkDocumentV1
import dev.pinkpg.knowledgeos.ink.UuidV7
import dev.pinkpg.knowledgeos.ink.decodeInkDocumentV1
import dev.pinkpg.knowledgeos.ink.encode
import java.io.File
import java.io.FileOutputStream
import java.security.MessageDigest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put

data class LocalNoteState(
    val title: String,
    val document: InkDocumentV1,
    val sha256: String,
    val localSavedAtMs: Long,
    val idempotencyKey: String,
    val syncedObjectId: String? = null,
    val syncedRevision: Long? = null,
    val syncedManifestHash: String? = null,
    val syncedSha256: String? = null,
) {
    val isSyncedLatest: Boolean
        get() = syncedObjectId != null && syncedSha256 == sha256
}

/**
 * 네트워크 없이 app-private storage에 Ink v1 원본을 원자적으로 저장(tmp -> fsync -> rename)하고
 * 앱 강제 종료·재실행 이후 동일한 획과 동기화 메타데이터를 복원합니다.
 */
class LocalInkRepository(private val rootDir: File) {
    private val inkFile: File get() = File(rootDir, "active-note.kosink.json")
    private val metaFile: File get() = File(rootDir, "active-note.meta.json")

    fun saveOffline(
        title: String,
        document: InkDocumentV1,
        nowMs: Long = System.currentTimeMillis(),
    ): LocalNoteState {
        rootDir.mkdirs()
        val encoded = document.encode()
        val digest = sha256Prefixed(encoded)

        val existingMeta = readMetaOrNull()
        val sameDoc = existingMeta != null && existingMeta.documentId == document.id
        val sameContent = sameDoc && existingMeta!!.sha256 == digest
        val idempotencyKey = if (sameContent) {
            existingMeta!!.idempotencyKey
        } else {
            "ink-${document.id}-${UuidV7.generate(nowMs)}"
        }

        atomicWriteBytes(inkFile, encoded)

        val meta = StoredMeta(
            title = title,
            documentId = document.id,
            sha256 = digest,
            localSavedAtMs = nowMs,
            idempotencyKey = idempotencyKey,
            syncedObjectId = if (sameDoc) existingMeta?.syncedObjectId else null,
            syncedRevision = if (sameDoc) existingMeta?.syncedRevision else null,
            syncedManifestHash = if (sameDoc) existingMeta?.syncedManifestHash else null,
            syncedSha256 = if (sameDoc) existingMeta?.syncedSha256 else null,
        )
        atomicWriteBytes(metaFile, meta.encode())

        return LocalNoteState(
            title = meta.title,
            document = document,
            sha256 = meta.sha256,
            localSavedAtMs = meta.localSavedAtMs,
            idempotencyKey = meta.idempotencyKey,
            syncedObjectId = meta.syncedObjectId,
            syncedRevision = meta.syncedRevision,
            syncedManifestHash = meta.syncedManifestHash,
            syncedSha256 = meta.syncedSha256,
        )
    }

    fun markSynced(
        objectId: String,
        revision: Long,
        manifestHash: String,
        syncedSha256: String,
    ): LocalNoteState? {
        val current = loadLatest() ?: return null
        val updatedMeta = StoredMeta(
            title = current.title,
            documentId = current.document.id,
            sha256 = current.sha256,
            localSavedAtMs = current.localSavedAtMs,
            idempotencyKey = current.idempotencyKey,
            syncedObjectId = objectId,
            syncedRevision = revision,
            syncedManifestHash = manifestHash,
            syncedSha256 = syncedSha256,
        )
        atomicWriteBytes(metaFile, updatedMeta.encode())
        return current.copy(
            syncedObjectId = objectId,
            syncedRevision = revision,
            syncedManifestHash = manifestHash,
            syncedSha256 = syncedSha256,
        )
    }

    fun loadLatest(): LocalNoteState? {
        if (!inkFile.isFile) return null
        val bytes = inkFile.readBytes()
        val document = decodeInkDocumentV1(bytes)
        val digest = sha256Prefixed(bytes)
        val meta = readMetaOrNull()
        return LocalNoteState(
            title = meta?.title ?: "Galaxy 필기 노트",
            document = document,
            sha256 = digest,
            localSavedAtMs = meta?.localSavedAtMs ?: inkFile.lastModified(),
            idempotencyKey = meta?.idempotencyKey ?: "ink-${document.id}-recovered",
            syncedObjectId = meta?.syncedObjectId,
            syncedRevision = meta?.syncedRevision,
            syncedManifestHash = meta?.syncedManifestHash,
            syncedSha256 = meta?.syncedSha256,
        )
    }

    fun readRawInkBytes(): ByteArray? = if (inkFile.isFile) inkFile.readBytes() else null

    private fun readMetaOrNull(): StoredMeta? {
        if (!metaFile.isFile) return null
        return runCatching {
            val obj = Json.parseToJsonElement(metaFile.readText(Charsets.UTF_8)).jsonObject
            StoredMeta(
                title = obj.getValue("title").jsonPrimitive.content,
                documentId = obj.getValue("document_id").jsonPrimitive.content,
                sha256 = obj.getValue("sha256").jsonPrimitive.content,
                localSavedAtMs = obj.getValue("local_saved_at_ms").jsonPrimitive.long,
                idempotencyKey = obj.getValue("idempotency_key").jsonPrimitive.content,
                syncedObjectId = obj["synced_object_id"]?.jsonPrimitive?.content,
                syncedRevision = obj["synced_revision"]?.jsonPrimitive?.long,
                syncedManifestHash = obj["synced_manifest_hash"]?.jsonPrimitive?.content,
                syncedSha256 = obj["synced_sha256"]?.jsonPrimitive?.content,
            )
        }.getOrNull()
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
                // Fallback when filesystem prevents overwrite rename directly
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

    private data class StoredMeta(
        val title: String,
        val documentId: String,
        val sha256: String,
        val localSavedAtMs: Long,
        val idempotencyKey: String,
        val syncedObjectId: String?,
        val syncedRevision: Long?,
        val syncedManifestHash: String?,
        val syncedSha256: String?,
    ) {
        fun encode(): ByteArray = buildJsonObject {
            put("schema_version", 1)
            put("title", title)
            put("document_id", documentId)
            put("sha256", sha256)
            put("local_saved_at_ms", localSavedAtMs)
            put("idempotency_key", idempotencyKey)
            syncedObjectId?.let { put("synced_object_id", it) }
            syncedRevision?.let { put("synced_revision", it) }
            syncedManifestHash?.let { put("synced_manifest_hash", it) }
            syncedSha256?.let { put("synced_sha256", it) }
        }.toString().encodeToByteArray()
    }

    companion object {
        fun sha256Prefixed(bytes: ByteArray): String {
            val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
            val hex = buildString(64) {
                for (b in digest) {
                    val v = b.toInt() and 0xFF
                    append("0123456789abcdef"[v ushr 4])
                    append("0123456789abcdef"[v and 0x0F])
                }
            }
            return "sha256:$hex"
        }
    }
}
