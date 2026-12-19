package dev.pinkpg.knowledgeos.galaxy.sync

import dev.pinkpg.knowledgeos.galaxy.BuildConfig
import dev.pinkpg.knowledgeos.ink.InkDocumentV1
import dev.pinkpg.knowledgeos.ink.encode
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URI
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.add
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put

data class SyncEndpointConfig(
    val baseUrl: String,
    val accountId: String,
    val loginToken: String,
    val deviceId: String = "galaxy-tab",
)

data class PublishedInkReceipt(
    val objectId: String,
    val revision: Long,
    val manifestHash: String,
    val originalBlobId: String,
    val replayed: Boolean,
)

/**
 * KnowledgeOS Rust/Axum 백엔드의 `/api/web/session` 및 `/api/objects/ink`와 통신해
 * `Idempotency-Key` 기반 중복 없는 Ink Object 게시를 수행합니다.
 */
class KnowledgeOsSyncClient(
    private val connectTimeoutMs: Int = 5_000,
    private val readTimeoutMs: Int = 10_000,
    private val allowCleartextHttp: Boolean = BuildConfig.ALLOW_CLEARTEXT_HTTP,
) {
    fun publishInkIdempotent(
        config: SyncEndpointConfig,
        title: String,
        tags: List<String>,
        idempotencyKey: String,
        document: InkDocumentV1,
        objectId: String? = null,
    ): PublishedInkReceipt {
        val origin = validateOrigin(config.baseUrl, allowCleartextHttp)
        val sessionCookie = login(origin, config.accountId, config.loginToken)

        val inkJsonElement: JsonElement =
            Json.parseToJsonElement(document.encode().decodeToString())
        val payload = buildJsonObject {
            objectId?.let { put("object_id", it) }
            put("title", title)
            put("tags", buildJsonArray { tags.forEach { add(it) } })
            put("client", "knowledgeos-galaxy-android")
            put("device_id", config.deviceId)
            put("ink_document", inkJsonElement)
        }.toString().encodeToByteArray()

        val conn = openConnection("$origin/api/objects/ink", "POST")
        conn.setRequestProperty("Content-Type", "application/json")
        conn.setRequestProperty("Origin", origin)
        conn.setRequestProperty("Cookie", sessionCookie)
        conn.setRequestProperty("X-KnowledgeOS-Account", config.accountId)
        conn.setRequestProperty("Idempotency-Key", idempotencyKey)
        conn.doOutput = true
        conn.outputStream.use { it.write(payload) }

        val code = conn.responseCode
        val body = readResponseBody(conn, code)
        if (code !in 200..299) {
            throw IOException("Ink publish failed (HTTP $code): $body")
        }

        val root = Json.parseToJsonElement(body).jsonObject
        val replayed = root.getValue("replayed").jsonPrimitive.boolean
        val obj = root.getValue("object").jsonObject
        return PublishedInkReceipt(
            objectId = obj.getValue("object_id").jsonPrimitive.content,
            revision = obj.getValue("revision").jsonPrimitive.long,
            manifestHash = obj.getValue("manifest_hash").jsonPrimitive.content,
            originalBlobId = obj.getValue("original_blob_id").jsonPrimitive.content,
            replayed = replayed,
        )
    }

    private fun login(origin: String, accountId: String, loginToken: String): String {
        val body = buildJsonObject {
            put("id", accountId)
            put("token", loginToken)
        }.toString().encodeToByteArray()

        val conn = openConnection("$origin/api/web/session", "POST")
        conn.setRequestProperty("Content-Type", "application/json")
        conn.setRequestProperty("Origin", origin)
        conn.doOutput = true
        conn.outputStream.use { it.write(body) }

        val code = conn.responseCode
        val text = readResponseBody(conn, code)
        if (code != 200) {
            throw IOException("Login failed (HTTP $code): $text")
        }
        val setCookies = conn.headerFields["Set-Cookie"]
            ?: conn.headerFields["set-cookie"]
            ?: emptyList()
        val cookiePair = setCookies
            .map { it.substringBefore(';').trim() }
            .firstOrNull { it.startsWith("knowledgeos-web=") || it.startsWith("__Host-knowledgeos-web=") }
            ?: throw IOException("Server did not return a session cookie")
        return cookiePair
    }

    private fun openConnection(url: String, method: String): HttpURLConnection {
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

    private fun readResponseBody(conn: HttpURLConnection, statusCode: Int): String {
        val stream = if (statusCode in 200..299) conn.inputStream else conn.errorStream
        return stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() } ?: ""
    }

    companion object {
        fun normalizeOrigin(rawUrl: String): String = rawUrl.trim().trimEnd('/')

        fun validateOrigin(rawUrl: String, allowCleartextHttp: Boolean): String {
            val normalized = normalizeOrigin(rawUrl)
            val uri = try {
                URI(normalized)
            } catch (err: Exception) {
                throw IOException("Invalid server URL: $rawUrl", err)
            }
            val scheme = uri.scheme?.lowercase()
            if (scheme != "https" && !(allowCleartextHttp && scheme == "http")) {
                throw IOException("Cleartext HTTP is disabled; use an https:// server URL.")
            }
            if (uri.host.isNullOrBlank()) {
                throw IOException("Server URL must include a host name.")
            }
            return normalized
        }
    }
}
