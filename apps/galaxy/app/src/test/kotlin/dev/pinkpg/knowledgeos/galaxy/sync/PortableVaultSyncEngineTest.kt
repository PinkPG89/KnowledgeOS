package dev.pinkpg.knowledgeos.galaxy.sync

import dev.pinkpg.knowledgeos.galaxy.capture.InkCanvasController
import dev.pinkpg.knowledgeos.galaxy.storage.LocalInkRepository
import dev.pinkpg.knowledgeos.galaxy.storage.LocalVaultRepository
import dev.pinkpg.knowledgeos.ink.InkSample
import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.nio.file.Files
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PortableVaultSyncEngineTest {
    @Test
    fun syncsMarkdownAndInkTwoWayHandlesConflictAndResnapshot() {
        val dir = Files.createTempDirectory("galaxy-sync-engine").toFile()
        val entityShared = "01985000-0000-7000-8000-000000000701"
        val v1Text = "# 공유 노트\n초기 본문\n"
        val v2ServerText = "# 공유 노트\n데스크톱에서 먼저 수정\n"
        val v1Hash = LocalInkRepository.sha256Prefixed(v1Text.encodeToByteArray())
        val v2Hash = LocalInkRepository.sha256Prefixed(v2ServerText.encodeToByteArray())
        val v3Hash = LocalInkRepository.sha256Prefixed("# 공유 노트\n갤럭시 유지본\n".encodeToByteArray())

        val forceResnapshot = AtomicBoolean(false)
        val serverRev = AtomicInteger(1)
        val opCount = AtomicInteger(0)
        val deviceToken = "a".repeat(64)
        val running = AtomicBoolean(true)

        val serverSocket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
        val serverThread = Thread {
            while (running.get()) {
                val socket = runCatching { serverSocket.accept() }.getOrNull() ?: break
                socket.use { client ->
                    val req = readHttpRequest(BufferedInputStream(client.getInputStream())) ?: return@use
                    val out = client.getOutputStream()
                    val pathOnly = req.path.substringBefore('?')

                    when {
                        pathOnly == "/api/web/session" && req.method == "POST" -> {
                            writeHttpResponse(
                                out,
                                "200 OK",
                                mapOf(
                                    "Content-Type" to "application/json",
                                    "Set-Cookie" to "knowledgeos-web=sess; HttpOnly; Path=/",
                                ),
                                """{"id":"owner","role":"editor","root":""}""",
                            )
                        }

                        pathOnly == "/api/web/session" && req.method == "DELETE" -> {
                            writeHttpResponse(out, "204 No Content", emptyMap(), "")
                        }

                        pathOnly == "/api/sync/v1/devices" -> {
                            writeHttpResponse(
                                out,
                                "201 Created",
                                mapOf("Content-Type" to "application/json"),
                                """
                                {
                                  "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                  "log_generation": "01985000-0000-7000-8000-000000000010",
                                  "device_id": "01985000-0000-7000-8000-000000000020",
                                  "device_token": "$deviceToken",
                                  "account_id": "owner",
                                  "device_name": "galaxy-tab",
                                  "role": "editor",
                                  "scope_root": ""
                                }
                                """.trimIndent(),
                            )
                        }

                        pathOnly == "/api/sync/v1/snapshot" -> {
                            assertEquals("Bearer $deviceToken", req.headers["authorization"])
                            val gen = if (forceResnapshot.get()) {
                                "01985000-0000-7000-8000-000000000099"
                            } else {
                                "01985000-0000-7000-8000-000000000010"
                            }
                            val rev = serverRev.get()
                            val hash = if (rev == 1) v1Hash else v2Hash
                            writeHttpResponse(
                                out,
                                "200 OK",
                                mapOf("Content-Type" to "application/json"),
                                """
                                {
                                  "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                  "log_generation": "$gen",
                                  "snapshot_cursor": $rev,
                                  "entities": [
                                    {
                                      "entity_id": "$entityShared",
                                      "kind": "markdown",
                                      "path": "team/공유.md",
                                      "revision": $rev,
                                      "content_hash": "$hash",
                                      "size_bytes": 32,
                                      "deleted": false,
                                      "updated_at": "2026-12-20T00:00:00Z"
                                    }
                                  ]
                                }
                                """.trimIndent(),
                            )
                        }

                        pathOnly == "/api/sync/v1/changes" -> {
                            assertEquals("Bearer $deviceToken", req.headers["authorization"])
                            if (forceResnapshot.get()) {
                                writeHttpResponse(
                                    out,
                                    "409 Conflict",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "error": {
                                        "code": "resnapshot_required",
                                        "message": "log generation changed",
                                        "details": {"current_generation": "01985000-0000-7000-8000-000000000099"}
                                      }
                                    }
                                    """.trimIndent(),
                                )
                            } else {
                                writeHttpResponse(
                                    out,
                                    "200 OK",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                      "log_generation": "01985000-0000-7000-8000-000000000010",
                                      "next_cursor": 2,
                                      "has_more": false,
                                      "events": [
                                        {
                                          "seq": 2,
                                          "entity_id": "$entityShared",
                                          "kind": "markdown",
                                          "path": "team/공유.md",
                                          "revision": 2,
                                          "content_hash": "$v2Hash",
                                          "size_bytes": 48,
                                          "deleted": false,
                                          "recorded_at": "2026-12-20T00:01:00Z"
                                        }
                                      ]
                                    }
                                    """.trimIndent(),
                                )
                            }
                        }

                        pathOnly.startsWith("/api/sync/v1/blobs/") -> {
                            val decoded = java.net.URLDecoder.decode(pathOnly, "UTF-8")
                            val body = if (decoded.contains(v2Hash)) v2ServerText else v1Text
                            writeHttpResponse(out, "200 OK", mapOf("Content-Type" to "application/octet-stream"), body)
                        }

                        pathOnly == "/api/sync/v1/operations" -> {
                            assertEquals("Bearer $deviceToken", req.headers["authorization"])
                            val root = Json.parseToJsonElement(req.body).jsonObject
                            val opId = root.getValue("operation_id").jsonPrimitive.content
                            val op = root.getValue("operation").jsonObject
                            val opKind = op.getValue("op").jsonPrimitive.content
                            val seq = 10 + opCount.incrementAndGet()
                            val entityId = if (opKind == "upsert_ink_object") {
                                op.getValue("object_id").jsonPrimitive.content
                            } else {
                                op.getValue("entity_id").jsonPrimitive.content
                            }
                            val kind = if (opKind == "upsert_ink_object") "knowledge_object" else "markdown"
                            val path = op["path"]?.jsonPrimitive?.content ?: "team/공유.md"
                            val rev = if (opKind == "replace") 3 else 1
                            writeHttpResponse(
                                out,
                                "201 Created",
                                mapOf("Content-Type" to "application/json"),
                                """
                                {
                                  "operation_id": "$opId",
                                  "entity_id": "$entityId",
                                  "kind": "$kind",
                                  "revision": $rev,
                                  "path": "$path",
                                  "content_hash": "$v3Hash",
                                  "deleted": false,
                                  "change_seq": $seq,
                                  "replayed": false
                                }
                                """.trimIndent(),
                            )
                        }

                        else -> writeHttpResponse(out, "404 Not Found", emptyMap(), "not found")
                    }
                }
            }
        }
        serverThread.isDaemon = true
        serverThread.start()

        try {
            val repo = LocalVaultRepository(dir)
            val engine = PortableVaultSyncEngine(repository = repo, allowCleartextHttp = true)
            val config = SyncEndpointConfig(
                baseUrl = "http://127.0.0.1:${serverSocket.localPort}",
                accountId = "owner",
                loginToken = "a".repeat(64),
            )

            // 1. Initial connect + snapshot hydrate
            val initial = engine.connectAndSync(config)
            assertEquals(1, initial.pulled)
            assertEquals(0, initial.conflicts)
            assertEquals(v1Text, repo.loadNote(entityShared)?.markdownContent)

            // 2. Offline edits: edit shared Markdown AND draw a new Ink note offline
            repo.saveMarkdownEdit(entityShared, "# 공유 노트\n갤럭시 유지본\n")
            val inkController = InkCanvasController()
            inkController.addStroke(
                listOf(
                    InkSample(2_000, 3_000, 0L, 500, 0, 0),
                    InkSample(8_000, 9_000, 5_000L, 520, 0, 0),
                ),
            )
            val inkDoc = inkController.toDocument()
            repo.saveInkNoteOffline("team/갤럭시필기.ink", "갤럭시 필기", inkDoc)

            // 3. Reconnect sync: server updated shared note to rev 2 -> conflict preserved, Ink note pushed cleanly!
            serverRev.set(2)
            val second = engine.syncWithSavedDevice()
            assertEquals(1, second.conflicts)
            assertEquals(1, second.pushed)
            assertEquals("# 공유 노트\n갤럭시 유지본\n", repo.loadNote(entityShared)?.markdownContent)
            assertEquals(1, repo.listConflicts().size)
            assertEquals(1L, repo.loadNote(inkDoc.id)?.summary?.revision)

            // 4. Resolve conflict (keepLocal) + trigger server resnapshot_required -> recovers & pushes rev 3!
            assertTrue(repo.resolveConflict(entityShared, keepLocal = true))
            forceResnapshot.set(true)
            val third = engine.syncWithSavedDevice()
            assertTrue(third.resnapshotted)
            assertEquals(1, third.pushed)
            assertEquals(0, repo.listConflicts().size)
            assertEquals(3L, repo.loadNote(entityShared)?.summary?.revision)
        } finally {
            running.set(false)
            runCatching { serverSocket.close() }
            serverThread.join(2_000L)
            dir.deleteRecursively()
        }
    }

    @Test
    fun releaseModeBlocksCleartextHttpInPortableVaultSyncEngine() {
        val dir = Files.createTempDirectory("galaxy-sync-release-guard").toFile()
        try {
            val repo = LocalVaultRepository(dir)
            val releaseEngine = PortableVaultSyncEngine(repository = repo, allowCleartextHttp = false)
            val err = runCatching {
                releaseEngine.connectAndSync(
                    SyncEndpointConfig(
                        baseUrl = "http://10.0.2.2:3000",
                        accountId = "owner",
                        loginToken = "a".repeat(64),
                    ),
                )
            }.exceptionOrNull()
            assertTrue(err is IOException)
            assertTrue(err?.message?.contains("https://") == true)
        } finally {
            dir.deleteRecursively()
        }
    }

    private data class SimpleHttpRequest(
        val method: String,
        val path: String,
        val headers: Map<String, String>,
        val body: String,
    )

    private fun readHttpRequest(input: BufferedInputStream): SimpleHttpRequest? {
        val headerBytes = ByteArrayOutputStream()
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
        val lines = headerBytes.toByteArray().decodeToString().split("\r\n").filter { it.isNotEmpty() }
        val parts = lines.firstOrNull()?.split(' ') ?: return null
        val method = parts.getOrNull(0) ?: return null
        val path = parts.getOrNull(1) ?: return null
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
        return SimpleHttpRequest(method, path, headers, bodyBytes.decodeToString(0, readTotal))
    }

    private fun writeHttpResponse(
        output: OutputStream,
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
