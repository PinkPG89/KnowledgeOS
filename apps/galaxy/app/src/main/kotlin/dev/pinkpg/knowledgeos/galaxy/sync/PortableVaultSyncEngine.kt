package dev.pinkpg.knowledgeos.galaxy.sync

import dev.pinkpg.knowledgeos.galaxy.BuildConfig
import dev.pinkpg.knowledgeos.galaxy.storage.GalaxyOutboxEntry
import dev.pinkpg.knowledgeos.galaxy.storage.GalaxySyncConflict
import dev.pinkpg.knowledgeos.galaxy.storage.GalaxySyncMeta
import dev.pinkpg.knowledgeos.galaxy.storage.LocalVaultRepository
import dev.pinkpg.knowledgeos.galaxy.storage.VaultNoteKind
import dev.pinkpg.knowledgeos.ink.decodeInkDocumentV1
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URI
import java.net.URLEncoder
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

data class GalaxySyncOutcome(
    val pulled: Int,
    val pushed: Int,
    val conflicts: Int,
    val resnapshotted: Boolean,
    val lastSeq: Long,
)

class SyncDeviceUnauthorizedException(message: String) : IOException(message)

/**
 * KnowledgeOS 공통 `/api/sync/v1` 프로토콜을 구현하는 Galaxy 양방향 동기화 엔진입니다.
 * - Release 빌드에서는 평문 HTTP를 차단(`allowCleartextHttp = BuildConfig.ALLOW_CLEARTEXT_HTTP`).
 * - 오프라인에서 누적된 Markdown·Ink outbox 작업을 멱등 `operation_id`로 재시도 전송합니다.
 * - 동시 편집 충돌 시 로컬 작업본을 덮어쓰지 않고 `LocalVaultRepository`의 충돌 목록에 보존합니다.
 * - 서버 복원 등으로 `409 resnapshot_required`가 반환되면 outbox를 유지한 채 자동 재스냅샷을 수행합니다.
 */
class PortableVaultSyncEngine(
    private val repository: LocalVaultRepository,
    private val connectTimeoutMs: Int = 5_000,
    private val readTimeoutMs: Int = 10_000,
    private val allowCleartextHttp: Boolean = BuildConfig.ALLOW_CLEARTEXT_HTTP,
) {
    fun connectAndSync(config: SyncEndpointConfig): GalaxySyncOutcome {
        val origin = KnowledgeOsSyncClient.validateOrigin(config.baseUrl, allowCleartextHttp)
        val existingMeta = repository.loadSyncMeta()
        val needsRegister = existingMeta.deviceToken.isNullOrBlank() ||
            existingMeta.serverUrl != origin ||
            existingMeta.accountId != config.accountId

        val meta = if (needsRegister) {
            val registered = registerDevice(origin, config.accountId, config.loginToken, config.deviceId)
            val next = GalaxySyncMeta(
                syncVaultId = registered.syncVaultId,
                logGeneration = null,
                lastSeq = 0L,
                deviceId = registered.deviceId,
                deviceToken = registered.deviceToken,
                serverUrl = origin,
                accountId = config.accountId,
            )
            repository.saveSyncMeta(next)
            next
        } else {
            existingMeta
        }

        return runSyncCycle(origin, meta)
    }

    fun syncWithSavedDevice(): GalaxySyncOutcome {
        val meta = repository.loadSyncMeta()
        val origin = meta.serverUrl
            ?: throw IOException("동기화 서버가 연결되어 있지 않습니다.")
        val validatedOrigin = KnowledgeOsSyncClient.validateOrigin(origin, allowCleartextHttp)
        if (meta.deviceToken.isNullOrBlank()) {
            throw SyncDeviceUnauthorizedException("등록된 기기 토큰이 없습니다. 다시 연결하세요.")
        }
        return runSyncCycle(validatedOrigin, meta)
    }

    private fun runSyncCycle(origin: String, initialMeta: GalaxySyncMeta): GalaxySyncOutcome {
        val token = initialMeta.deviceToken
            ?: throw SyncDeviceUnauthorizedException("Missing device token")
        var meta = initialMeta
        var pulled = 0
        var conflicts = 0
        var resnapshotted = false

        if (meta.logGeneration == null) {
            val snap = applySnapshot(origin, token, meta)
            pulled += snap.pulled
            conflicts += snap.conflicts
            meta = snap.meta
        } else {
            when (val res = fetchChanges(origin, token, meta.lastSeq, meta.logGeneration!!)) {
                is ChangesFetchResult.ResnapshotRequired -> {
                    resnapshotted = true
                    val snap = applySnapshot(origin, token, meta)
                    pulled += snap.pulled
                    conflicts += snap.conflicts
                    meta = snap.meta
                }
                is ChangesFetchResult.Page -> {
                    val applied = applyChangesPage(origin, token, meta, res.page)
                    pulled += applied.pulled
                    conflicts += applied.conflicts
                    meta = applied.meta
                }
            }
        }

        val conflictedIds = repository.listConflicts().map { it.entityId }.toSet()
        val outbox = repository.listOutbox()
        var pushed = 0

        for (entry in outbox) {
            if (entry.entityId in conflictedIds) continue
            when (val submit = submitOperation(origin, token, entry)) {
                is OpSubmitResult.Accepted -> {
                    pushed += 1
                    repository.recordPushReceipt(
                        operationId = entry.operationId,
                        entityId = submit.entityId,
                        path = submit.path,
                        revision = submit.revision,
                        contentHash = submit.contentHash,
                    )
                    if (submit.changeSeq > meta.lastSeq) {
                        meta = meta.copy(lastSeq = submit.changeSeq)
                        repository.saveSyncMeta(meta)
                    }
                }
                is OpSubmitResult.Conflict -> {
                    conflicts += 1
                    val serverContent = submit.currentHash?.let { hash ->
                        runCatching { fetchBlobText(origin, token, entry.entityId, hash) }.getOrNull()
                    }
                    repository.recordPushConflict(
                        operationId = entry.operationId,
                        conflict = GalaxySyncConflict(
                            entityId = entry.entityId,
                            path = submit.currentPath ?: entry.path,
                            reason = submit.reason,
                            localContent = entry.contentUtf8 ?: entry.inkJson ?: "",
                            serverRevision = submit.currentRevision,
                            serverHash = submit.currentHash,
                            serverContent = serverContent,
                            createdAtMs = System.currentTimeMillis(),
                        ),
                    )
                }
            }
        }

        return GalaxySyncOutcome(
            pulled = pulled,
            pushed = pushed,
            conflicts = conflicts,
            resnapshotted = resnapshotted,
            lastSeq = meta.lastSeq,
        )
    }

    private data class PullResult(val pulled: Int, val conflicts: Int, val meta: GalaxySyncMeta)

    private fun applySnapshot(origin: String, token: String, meta: GalaxySyncMeta): PullResult {
        val conn = openBearer(origin, "/api/sync/v1/snapshot", "GET", token)
        val code = conn.responseCode
        val body = readBody(conn, code)
        if (code == 401) throw SyncDeviceUnauthorizedException("기기 토큰이 만료/폐기되었습니다.")
        if (code !in 200..299) throw IOException("Snapshot failed (HTTP $code): $body")

        val root = Json.parseToJsonElement(body).jsonObject
        val syncVaultId = root.getValue("sync_vault_id").jsonPrimitive.content
        val logGeneration = root.getValue("log_generation").jsonPrimitive.content
        val cursor = root.getValue("snapshot_cursor").jsonPrimitive.long
        val entities = root.getValue("entities").jsonArray

        var pulled = 0
        var conflicts = 0
        for (el in entities) {
            val obj = el.jsonObject
            if (obj["deleted"]?.jsonPrimitive?.booleanOrNull == true) continue
            val kind = obj.getValue("kind").jsonPrimitive.content
            val entityId = obj.getValue("entity_id").jsonPrimitive.content
            val path = obj.getValue("path").jsonPrimitive.content
            val revision = obj.getValue("revision").jsonPrimitive.long
            val contentHash = obj["content_hash"]?.jsonPrimitive?.content ?: continue

            when (kind) {
                "markdown" -> {
                    val text = fetchBlobText(origin, token, entityId, contentHash)
                    if (repository.applyRemoteMarkdown(entityId, path, revision, contentHash, text)) {
                        conflicts += 1
                    } else {
                        pulled += 1
                    }
                }
                "knowledge_object" -> {
                    val syncedObj = fetchSyncObject(origin, token, entityId)
                    if (syncedObj != null) {
                        repository.applyRemoteInk(
                            entityId = entityId,
                            path = path,
                            title = syncedObj.title,
                            revision = revision,
                            manifestHash = contentHash,
                            document = syncedObj.document,
                        )
                        pulled += 1
                    }
                }
            }
        }

        val nextMeta = meta.copy(
            syncVaultId = syncVaultId,
            logGeneration = logGeneration,
            lastSeq = cursor,
        )
        repository.saveSyncMeta(nextMeta)
        return PullResult(pulled, conflicts, nextMeta)
    }

    private sealed interface ChangesFetchResult {
        data class Page(val page: JsonObject) : ChangesFetchResult
        data object ResnapshotRequired : ChangesFetchResult
    }

    private fun fetchChanges(
        origin: String,
        token: String,
        cursor: Long,
        logGeneration: String,
    ): ChangesFetchResult {
        val gen = URLEncoder.encode(logGeneration, "UTF-8")
        val conn = openBearer(
            origin,
            "/api/sync/v1/changes?cursor=$cursor&log_generation=$gen",
            "GET",
            token,
        )
        val code = conn.responseCode
        val body = readBody(conn, code)
        if (code == 401) throw SyncDeviceUnauthorizedException("기기 토큰이 만료/폐기되었습니다.")
        if (code == 409) {
            val errCode = runCatching {
                Json.parseToJsonElement(body).jsonObject["error"]?.jsonObject?.get("code")?.jsonPrimitive?.content
            }.getOrNull()
            if (errCode == "resnapshot_required") return ChangesFetchResult.ResnapshotRequired
        }
        if (code !in 200..299) throw IOException("Changes pull failed (HTTP $code): $body")
        return ChangesFetchResult.Page(Json.parseToJsonElement(body).jsonObject)
    }

    private fun applyChangesPage(
        origin: String,
        token: String,
        meta: GalaxySyncMeta,
        page: JsonObject,
    ): PullResult {
        val syncVaultId = page.getValue("sync_vault_id").jsonPrimitive.content
        val logGeneration = page.getValue("log_generation").jsonPrimitive.content
        val nextCursor = page.getValue("next_cursor").jsonPrimitive.long
        val events = page.getValue("events").jsonArray

        var pulled = 0
        var conflicts = 0
        for (el in events) {
            val ev = el.jsonObject
            val kind = ev.getValue("kind").jsonPrimitive.content
            val entityId = ev.getValue("entity_id").jsonPrimitive.content
            val path = ev.getValue("path").jsonPrimitive.content
            val revision = ev.getValue("revision").jsonPrimitive.long
            val deleted = ev["deleted"]?.jsonPrimitive?.booleanOrNull ?: false

            if (deleted) {
                if (repository.applyRemoteDelete(entityId, path, revision)) {
                    conflicts += 1
                }
                continue
            }
            val hash = ev["content_hash"]?.jsonPrimitive?.content ?: continue
            when (kind) {
                "markdown" -> {
                    val text = fetchBlobText(origin, token, entityId, hash)
                    if (repository.applyRemoteMarkdown(entityId, path, revision, hash, text)) {
                        conflicts += 1
                    } else {
                        pulled += 1
                    }
                }
                "knowledge_object" -> {
                    val syncedObj = fetchSyncObject(origin, token, entityId)
                    if (syncedObj != null) {
                        repository.applyRemoteInk(
                            entityId = entityId,
                            path = path,
                            title = syncedObj.title,
                            revision = revision,
                            manifestHash = hash,
                            document = syncedObj.document,
                        )
                        pulled += 1
                    }
                }
            }
        }

        val nextMeta = meta.copy(
            syncVaultId = syncVaultId,
            logGeneration = logGeneration,
            lastSeq = nextCursor,
        )
        repository.saveSyncMeta(nextMeta)
        return PullResult(pulled, conflicts, nextMeta)
    }

    private sealed interface OpSubmitResult {
        data class Accepted(
            val entityId: String,
            val path: String,
            val revision: Long,
            val contentHash: String?,
            val changeSeq: Long,
        ) : OpSubmitResult

        data class Conflict(
            val reason: String,
            val currentRevision: Long?,
            val currentHash: String?,
            val currentPath: String?,
        ) : OpSubmitResult
    }

    private fun submitOperation(
        origin: String,
        token: String,
        entry: GalaxyOutboxEntry,
    ): OpSubmitResult {
        val opJson = when (entry.op) {
            "create" -> buildJsonObject {
                put("op", "create")
                put("entity_id", entry.entityId)
                put("kind", "markdown")
                put("path", entry.path)
                put("content_utf8", entry.contentUtf8 ?: "")
            }
            "replace" -> buildJsonObject {
                put("op", "replace")
                put("entity_id", entry.entityId)
                put("base_revision", entry.baseRevision)
                put("base_hash", entry.baseHash ?: "")
                put("content_utf8", entry.contentUtf8 ?: "")
            }
            "upsert_ink_object" -> buildJsonObject {
                put("op", "upsert_ink_object")
                put("object_id", entry.entityId)
                put("base_revision", entry.baseRevision)
                entry.baseHash?.let { put("base_manifest_hash", it) }
                put("path", entry.path)
                put("ink_document_json", entry.inkJson ?: "")
            }
            else -> throw IOException("Unsupported outbox operation: ${entry.op}")
        }

        val payload = buildJsonObject {
            put("operation_id", entry.operationId)
            put("operation", opJson)
        }.toString().encodeToByteArray()

        val conn = openBearer(origin, "/api/sync/v1/operations", "POST", token)
        conn.setRequestProperty("Content-Type", "application/json")
        conn.doOutput = true
        conn.outputStream.use { it.write(payload) }

        val code = conn.responseCode
        val body = readBody(conn, code)
        if (code == 401) throw SyncDeviceUnauthorizedException("기기 토큰이 만료/폐기되었습니다.")
        if (code == 409) {
            val details = runCatching {
                Json.parseToJsonElement(body).jsonObject["error"]?.jsonObject?.get("details")?.jsonObject
            }.getOrNull()
            return OpSubmitResult.Conflict(
                reason = details?.get("reason")?.jsonPrimitive?.content ?: "sync_conflict",
                currentRevision = details?.get("current_revision")?.jsonPrimitive?.longOrNull,
                currentHash = details?.get("current_hash")?.jsonPrimitive?.content,
                currentPath = details?.get("current_path")?.jsonPrimitive?.content,
            )
        }
        if (code !in 200..299) throw IOException("Operation submit failed (HTTP $code): $body")

        val receipt = Json.parseToJsonElement(body).jsonObject
        return OpSubmitResult.Accepted(
            entityId = receipt.getValue("entity_id").jsonPrimitive.content,
            path = receipt.getValue("path").jsonPrimitive.content,
            revision = receipt.getValue("revision").jsonPrimitive.long,
            contentHash = receipt["content_hash"]?.jsonPrimitive?.content,
            changeSeq = receipt.getValue("change_seq").jsonPrimitive.long,
        )
    }

    private data class RemoteInkObject(
        val title: String,
        val document: dev.pinkpg.knowledgeos.ink.InkDocumentV1,
    )

    private fun fetchSyncObject(origin: String, token: String, objectId: String): RemoteInkObject? {
        val conn = openBearer(origin, "/api/sync/v1/objects/${URLEncoder.encode(objectId, "UTF-8")}", "GET", token)
        val code = conn.responseCode
        val body = readBody(conn, code)
        if (code !in 200..299) return null
        val obj = Json.parseToJsonElement(body).jsonObject
        val title = obj["title"]?.jsonPrimitive?.content ?: "Ink Object"
        val inkEl = obj["ink_document"] ?: return null
        if (inkEl.toString() == "null") return null
        val doc = decodeInkDocumentV1(inkEl.toString().encodeToByteArray())
        return RemoteInkObject(title = title, document = doc)
    }

    private fun fetchBlobText(origin: String, token: String, entityId: String, blobId: String): String {
        val encodedBlob = URLEncoder.encode(blobId, "UTF-8")
        val encodedEntity = URLEncoder.encode(entityId, "UTF-8")
        val conn = openBearer(origin, "/api/sync/v1/blobs/$encodedBlob?entity_id=$encodedEntity", "GET", token)
        val code = conn.responseCode
        val body = readBody(conn, code)
        if (code == 401) throw SyncDeviceUnauthorizedException("기기 토큰이 만료/폐기되었습니다.")
        if (code !in 200..299) throw IOException("Blob fetch failed (HTTP $code): $body")
        return body
    }

    private data class RegisteredDeviceInfo(
        val syncVaultId: String,
        val deviceId: String,
        val deviceToken: String,
    )

    private fun registerDevice(
        origin: String,
        accountId: String,
        loginToken: String,
        deviceName: String,
    ): RegisteredDeviceInfo {
        val loginBody = buildJsonObject {
            put("id", accountId)
            put("token", loginToken)
        }.toString().encodeToByteArray()

        val loginConn = openRaw("$origin/api/web/session", "POST")
        loginConn.setRequestProperty("Content-Type", "application/json")
        loginConn.setRequestProperty("Origin", origin)
        loginConn.doOutput = true
        loginConn.outputStream.use { it.write(loginBody) }
        val loginCode = loginConn.responseCode
        val loginResp = readBody(loginConn, loginCode)
        if (loginCode != 200) throw IOException("Login failed (HTTP $loginCode): $loginResp")

        val cookies = loginConn.headerFields["Set-Cookie"]
            ?: loginConn.headerFields["set-cookie"]
            ?: emptyList()
        val cookiePair = cookies
            .map { it.substringBefore(';').trim() }
            .firstOrNull { it.startsWith("knowledgeos-web=") || it.startsWith("__Host-knowledgeos-web=") }
            ?: throw IOException("Server did not return a session cookie")

        val regBody = buildJsonObject {
            put("device_name", deviceName)
        }.toString().encodeToByteArray()
        val regConn = openRaw("$origin/api/sync/v1/devices", "POST")
        regConn.setRequestProperty("Content-Type", "application/json")
        regConn.setRequestProperty("Origin", origin)
        regConn.setRequestProperty("Cookie", cookiePair)
        regConn.setRequestProperty("X-KnowledgeOS-Account", accountId)
        regConn.doOutput = true
        regConn.outputStream.use { it.write(regBody) }
        val regCode = regConn.responseCode
        val regResp = readBody(regConn, regCode)

        runCatching {
            val logoutConn = openRaw("$origin/api/web/session", "DELETE")
            logoutConn.setRequestProperty("Origin", origin)
            logoutConn.setRequestProperty("Cookie", cookiePair)
            logoutConn.setRequestProperty("X-KnowledgeOS-Account", accountId)
            logoutConn.responseCode
        }

        if (regCode !in 200..299) throw IOException("Device registration failed (HTTP $regCode): $regResp")
        val json = Json.parseToJsonElement(regResp).jsonObject
        return RegisteredDeviceInfo(
            syncVaultId = json.getValue("sync_vault_id").jsonPrimitive.content,
            deviceId = json.getValue("device_id").jsonPrimitive.content,
            deviceToken = json.getValue("device_token").jsonPrimitive.content,
        )
    }

    private fun openBearer(origin: String, pathAndQuery: String, method: String, token: String): HttpURLConnection {
        val conn = openRaw("$origin$pathAndQuery", method)
        conn.setRequestProperty("Authorization", "Bearer $token")
        return conn
    }

    private fun openRaw(url: String, method: String): HttpURLConnection {
        val uri = URI(url)
        val scheme = uri.scheme?.lowercase()
        if (scheme != "https" && !(allowCleartextHttp && scheme == "http")) {
            throw IOException("Cleartext HTTP is disabled; use an https:// server URL.")
        }
        val conn = uri.toURL().openConnection() as HttpURLConnection
        conn.requestMethod = method
        conn.connectTimeout = connectTimeoutMs
        conn.readTimeout = readTimeoutMs
        conn.instanceFollowRedirects = false
        return conn
    }

    private fun readBody(conn: HttpURLConnection, statusCode: Int): String {
        val stream = if (statusCode in 200..299) conn.inputStream else conn.errorStream
        return stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() } ?: ""
    }
}
