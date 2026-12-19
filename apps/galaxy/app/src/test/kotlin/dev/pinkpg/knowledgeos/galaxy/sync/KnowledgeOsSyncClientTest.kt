package dev.pinkpg.knowledgeos.galaxy.sync

import dev.pinkpg.knowledgeos.galaxy.capture.InkCanvasController
import dev.pinkpg.knowledgeos.ink.InkSample
import dev.pinkpg.knowledgeos.ink.decodeInkDocumentV1
import java.io.BufferedInputStream
import java.io.IOException
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class KnowledgeOsSyncClientTest {
    @Test
    fun publishesInkWithSessionCookieAndIdempotencyReplay() {
        val seenKeys = mutableMapOf<String, String>()
        val publishCalls = AtomicInteger(0)
        var capturedInkJson = ""
        var capturedHeaderKey = ""
        val running = AtomicBoolean(true)

        val serverSocket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
        val serverThread = Thread {
            while (running.get()) {
                val socket = runCatching { serverSocket.accept() }.getOrNull() ?: break
                socket.use { client ->
                    val input = BufferedInputStream(client.getInputStream())
                    val req = readHttpRequest(input) ?: return@use
                    val output = client.getOutputStream()

                    when (req.path) {
                        "/api/web/session" -> {
                            val body = Json.parseToJsonElement(req.body).jsonObject
                            assertEquals("owner", body.getValue("id").jsonPrimitive.content)
                            assertEquals("secret-token", body.getValue("token").jsonPrimitive.content)
                            writeHttpResponse(
                                output = output,
                                status = "200 OK",
                                headers = mapOf(
                                    "Content-Type" to "application/json",
                                    "Set-Cookie" to "knowledgeos-web=test-cookie; HttpOnly; Path=/",
                                ),
                                body = """{"authenticated":true,"account":"owner"}""",
                            )
                        }

                        "/api/objects/ink" -> {
                            publishCalls.incrementAndGet()
                            assertEquals("knowledgeos-web=test-cookie", req.headers["cookie"])
                            assertEquals("owner", req.headers["x-knowledgeos-account"])
                            val idemKey = req.headers.getValue("idempotency-key")
                            capturedHeaderKey = idemKey

                            val root = Json.parseToJsonElement(req.body).jsonObject
                            capturedInkJson = root.getValue("ink_document").toString()

                            val replayed = seenKeys.containsKey(idemKey)
                            val objectId = seenKeys.getOrPut(idemKey) { "01950000-0000-7000-8000-0000000000aa" }
                            val resp = """
                                {
                                  "replayed": $replayed,
                                  "object": {
                                    "object_id": "$objectId",
                                    "object_type": "ink_note",
                                    "revision": 1,
                                    "title": "테스트 필기",
                                    "tags": ["galaxy"],
                                    "owner_account": "owner",
                                    "scope_root": "owner",
                                    "manifest_hash": "sha256:1234",
                                    "original_blob_id": "sha256:5678",
                                    "original_media_type": "application/vnd.knowledgeos.ink+json;version=1",
                                    "original_size_bytes": 128,
                                    "captured_at": "2026-12-18T00:00:00Z",
                                    "received_at": "2026-12-18T00:00:00Z",
                                    "updated_at": "2026-12-18T00:00:00Z"
                                  }
                                }
                            """.trimIndent()
                            writeHttpResponse(
                                output = output,
                                status = if (replayed) "200 OK" else "201 Created",
                                headers = mapOf("Content-Type" to "application/json"),
                                body = resp,
                            )
                        }

                        else -> {
                            writeHttpResponse(output, "404 Not Found", emptyMap(), "not found")
                        }
                    }
                }
            }
        }
        serverThread.isDaemon = true
        serverThread.start()

        try {
            val controller = InkCanvasController()
            controller.addStroke(
                listOf(
                    InkSample(5_000, 6_000, 0L, 500, 100, 200),
                    InkSample(15_000, 16_000, 10_000L, 550, 110, 210),
                ),
            )
            val doc = controller.toDocument()
            val client = KnowledgeOsSyncClient(allowCleartextHttp = true)
            val config = SyncEndpointConfig(
                baseUrl = "http://127.0.0.1:${serverSocket.localPort}",
                accountId = "owner",
                loginToken = "secret-token",
            )

            val first = client.publishInkIdempotent(
                config = config,
                title = "테스트 필기",
                tags = listOf("galaxy"),
                idempotencyKey = "idem-key-1",
                document = doc,
            )
            assertFalse(first.replayed)
            assertEquals("01950000-0000-7000-8000-0000000000aa", first.objectId)
            assertEquals(1L, first.revision)
            assertEquals("idem-key-1", capturedHeaderKey)

            val decodedSent = decodeInkDocumentV1(capturedInkJson.encodeToByteArray())
            assertEquals(doc.id, decodedSent.id)
            assertEquals(1, decodedSent.layers.single().strokes.size)

            val second = client.publishInkIdempotent(
                config = config,
                title = "테스트 필기",
                tags = listOf("galaxy"),
                idempotencyKey = "idem-key-1",
                document = doc,
            )
            assertTrue(second.replayed)
            assertEquals(first.objectId, second.objectId)
            assertEquals(2, publishCalls.get())
        } finally {
            running.set(false)
            runCatching { serverSocket.close() }
            serverThread.join(2_000L)
        }
    }

    @Test
    fun releasePolicyRejectsCleartextHttpAndAllowsHttpsOrigin() {
        val controller = InkCanvasController()
        controller.addStroke(
            listOf(
                InkSample(5_000, 6_000, 0L, 500, 100, 200),
                InkSample(15_000, 16_000, 10_000L, 550, 110, 210),
            ),
        )
        val doc = controller.toDocument()
        val releaseClient = KnowledgeOsSyncClient(allowCleartextHttp = false)
        val httpError = runCatching {
            releaseClient.publishInkIdempotent(
                config = SyncEndpointConfig(
                    baseUrl = "http://10.0.2.2:3000",
                    accountId = "owner",
                    loginToken = "secret-token",
                ),
                title = "릴리스 HTTP 차단 확인",
                tags = listOf("galaxy"),
                idempotencyKey = "idem-http-blocked",
                document = doc,
            )
        }.exceptionOrNull()
        assertTrue(httpError is IOException)
        assertTrue(httpError?.message?.contains("https://") == true)

        assertEquals(
            "https://notes.example.com",
            KnowledgeOsSyncClient.validateOrigin(" https://notes.example.com/ ", allowCleartextHttp = false),
        )
        assertTrue(
            runCatching {
                KnowledgeOsSyncClient.validateOrigin("https://", allowCleartextHttp = false)
            }.exceptionOrNull() is IOException,
        )
        assertTrue(
            runCatching {
                KnowledgeOsSyncClient.validateOrigin("ftp://notes.example.com", allowCleartextHttp = true)
            }.exceptionOrNull() is IOException,
        )
    }

    private data class SimpleHttpRequest(
        val path: String,
        val headers: Map<String, String>,
        val body: String,
    )

    private fun readHttpRequest(input: BufferedInputStream): SimpleHttpRequest? {
        val headerBytes = java.io.ByteArrayOutputStream()
        var matched = 0
        val delimiter = byteArrayOf('\r'.code.toByte(), '\n'.code.toByte(), '\r'.code.toByte(), '\n'.code.toByte())
        while (true) {
            val b = input.read()
            if (b == -1) return null
            headerBytes.write(b)
            matched = if (b.toByte() == delimiter[matched]) {
                matched + 1
            } else if (b.toByte() == delimiter[0]) {
                1
            } else {
                0
            }
            if (matched == delimiter.size) break
        }
        val headerText = headerBytes.toByteArray().decodeToString()
        val lines = headerText.split("\r\n").filter { it.isNotEmpty() }
        val requestLine = lines.firstOrNull() ?: return null
        val path = requestLine.split(' ').getOrNull(1) ?: return null
        val headers = mutableMapOf<String, String>()
        for (line in lines.drop(1)) {
            val colon = line.indexOf(':')
            if (colon > 0) {
                headers[line.substring(0, colon).trim().lowercase()] = line.substring(colon + 1).trim()
            }
        }
        val contentLength = headers["content-length"]?.toIntOrNull() ?: 0
        val bodyBytes = ByteArray(contentLength)
        var readTotal = 0
        while (readTotal < contentLength) {
            val n = input.read(bodyBytes, readTotal, contentLength - readTotal)
            if (n <= 0) break
            readTotal += n
        }
        return SimpleHttpRequest(
            path = path,
            headers = headers,
            body = bodyBytes.decodeToString(0, readTotal),
        )
    }

    private fun writeHttpResponse(
        output: java.io.OutputStream,
        status: String,
        headers: Map<String, String>,
        body: String,
    ) {
        val bodyBytes = body.encodeToByteArray()
        val head = buildString {
            append("HTTP/1.1 ").append(status).append("\r\n")
            for ((k, v) in headers) {
                append(k).append(": ").append(v).append("\r\n")
            }
            append("Content-Length: ").append(bodyBytes.size).append("\r\n")
            append("Connection: close\r\n\r\n")
        }
        output.write(head.encodeToByteArray())
        output.write(bodyBytes)
        output.flush()
    }
}
