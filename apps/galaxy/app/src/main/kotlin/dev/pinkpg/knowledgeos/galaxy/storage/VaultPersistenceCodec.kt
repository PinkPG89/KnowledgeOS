package dev.pinkpg.knowledgeos.galaxy.storage

import java.io.File
import java.io.FileOutputStream
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

/**
 * `LocalVaultRepository`의 파일 원자 쓰기(`tmp -> fsync -> rename`)와
 * 인덱스·아웃박스·충돌·메타데이터 JSON 직렬화/역직렬화를 전담하는 내부 코덱입니다.
 * 잠금과 쓰기 순서는 호출자인 `LocalVaultRepository`가 일관되게 소유합니다.
 */
internal object VaultPersistenceCodec {
    fun atomicWriteBytes(target: File, bytes: ByteArray) {
        target.parentFile?.mkdirs()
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

    fun readIndex(file: File): List<VaultNoteSummary> {
        if (!file.isFile) return emptyList()
        return runCatching {
            val arr = Json.parseToJsonElement(file.readText(Charsets.UTF_8)).jsonArray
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

    fun writeIndex(file: File, items: List<VaultNoteSummary>) {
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
        atomicWriteBytes(file, arr.toString().encodeToByteArray())
    }

    fun readOutbox(file: File): List<GalaxyOutboxEntry> {
        if (!file.isFile) return emptyList()
        return runCatching {
            val arr: JsonArray = Json.parseToJsonElement(file.readText(Charsets.UTF_8)).jsonArray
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

    fun writeOutbox(file: File, items: List<GalaxyOutboxEntry>) {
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
        atomicWriteBytes(file, arr.toString().encodeToByteArray())
    }

    fun readConflicts(file: File): List<GalaxySyncConflict> {
        if (!file.isFile) return emptyList()
        return runCatching {
            val arr = Json.parseToJsonElement(file.readText(Charsets.UTF_8)).jsonArray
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
                    kind = obj["kind"]?.jsonPrimitive?.content?.let(VaultNoteKind::fromWire)
                        ?: VaultNoteKind.MARKDOWN,
                    serverTitle = obj["server_title"]?.jsonPrimitive?.content,
                )
            }
        }.getOrDefault(emptyList())
    }

    fun writeConflicts(file: File, items: List<GalaxySyncConflict>) {
        val arr = buildJsonArray {
            for (item in items) {
                add(
                    buildJsonObject {
                        put("entity_id", item.entityId)
                        put("kind", item.kind.wire)
                        put("path", item.path)
                        put("reason", item.reason)
                        put("local_content", item.localContent)
                        item.serverRevision?.let { put("server_revision", it) }
                        item.serverHash?.let { put("server_hash", it) }
                        item.serverContent?.let { put("server_content", it) }
                        item.serverTitle?.let { put("server_title", it) }
                        put("created_at_ms", item.createdAtMs)
                    },
                )
            }
        }
        atomicWriteBytes(file, arr.toString().encodeToByteArray())
    }

    fun readSyncMeta(
        file: File,
        tokenProtector: DeviceTokenProtector = DeviceTokenCipher.defaultProtector(),
    ): GalaxySyncMeta {
        if (!file.isFile) return GalaxySyncMeta()
        return runCatching {
            val obj = Json.parseToJsonElement(file.readText(Charsets.UTF_8)).jsonObject
            val encryptedToken = obj["device_token_enc"]?.jsonPrimitive?.content
            val legacyPlainToken = obj["device_token"]?.jsonPrimitive?.content
            val resolvedToken = when {
                !encryptedToken.isNullOrBlank() -> tokenProtector.unprotect(encryptedToken)
                !legacyPlainToken.isNullOrBlank() -> legacyPlainToken
                else -> null
            }
            GalaxySyncMeta(
                syncVaultId = obj["sync_vault_id"]?.jsonPrimitive?.content,
                logGeneration = obj["log_generation"]?.jsonPrimitive?.content,
                lastSeq = obj["last_seq"]?.jsonPrimitive?.longOrNull ?: 0L,
                deviceId = obj["device_id"]?.jsonPrimitive?.content,
                deviceToken = resolvedToken,
                serverUrl = obj["server_url"]?.jsonPrimitive?.content,
                accountId = obj["account_id"]?.jsonPrimitive?.content,
            )
        }.getOrDefault(GalaxySyncMeta())
    }

    fun writeSyncMeta(
        file: File,
        meta: GalaxySyncMeta,
        tokenProtector: DeviceTokenProtector = DeviceTokenCipher.defaultProtector(),
    ) {
        val encoded = buildJsonObject {
            meta.syncVaultId?.let { put("sync_vault_id", it) }
            meta.logGeneration?.let { put("log_generation", it) }
            put("last_seq", meta.lastSeq)
            meta.deviceId?.let { put("device_id", it) }
            meta.deviceToken?.takeIf { it.isNotBlank() }?.let { token ->
                put("device_token_enc", tokenProtector.protect(token))
            }
            meta.serverUrl?.let { put("server_url", it) }
            meta.accountId?.let { put("account_id", it) }
        }.toString().encodeToByteArray()
        atomicWriteBytes(file, encoded)
    }
}
