package dev.pinkpg.knowledgeos.galaxy.sync

import dev.pinkpg.knowledgeos.galaxy.capture.InkCanvasController
import dev.pinkpg.knowledgeos.galaxy.storage.LocalInkRepository
import dev.pinkpg.knowledgeos.galaxy.storage.LocalVaultRepository
import dev.pinkpg.knowledgeos.galaxy.storage.VaultNoteKind
import dev.pinkpg.knowledgeos.ink.InkSample
import dev.pinkpg.knowledgeos.ink.encode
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
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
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
                            val reqGen = queryParam(req.path, "log_generation")
                            val reqCursor = queryParam(req.path, "cursor")?.toLongOrNull() ?: 0L
                            if (forceResnapshot.get() && reqGen != "01985000-0000-7000-8000-000000000099") {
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
                            } else if (forceResnapshot.get()) {
                                writeHttpResponse(
                                    out,
                                    "200 OK",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                      "log_generation": "01985000-0000-7000-8000-000000000099",
                                      "next_cursor": ${maxOf(reqCursor, 12L)},
                                      "has_more": false,
                                      "events": []
                                    }
                                    """.trimIndent(),
                                )
                            } else if (reqCursor >= 2L) {
                                writeHttpResponse(
                                    out,
                                    "200 OK",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                      "log_generation": "01985000-0000-7000-8000-000000000010",
                                      "next_cursor": ${maxOf(reqCursor, 11L)},
                                      "has_more": false,
                                      "events": []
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

    @Test
    fun consumesMultiPageSnapshotResumesMidFailureAndCleansDeletedCacheOnResnapshot() {
        val dir = Files.createTempDirectory("galaxy-sync-multipage").toFile()
        val deviceToken = "b".repeat(64)
        val e1 = "01985000-0000-7000-8000-000000000101"
        val e2 = "01985000-0000-7000-8000-000000000102"
        val e3 = "01985000-0000-7000-8000-000000000103"
        val body1 = "# 문서 1\n"
        val body2 = "# 문서 2\n"
        val body3 = "# 문서 3\n"
        val hash1 = LocalInkRepository.sha256Prefixed(body1.encodeToByteArray())
        val hash2 = LocalInkRepository.sha256Prefixed(body2.encodeToByteArray())
        val hash3 = LocalInkRepository.sha256Prefixed(body3.encodeToByteArray())

        val failSecondPageOnce = AtomicBoolean(true)
        val resnapshotMode = AtomicBoolean(false)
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
                        pathOnly == "/api/web/session" && req.method == "POST" -> writeHttpResponse(
                            out,
                            "200 OK",
                            mapOf("Content-Type" to "application/json", "Set-Cookie" to "knowledgeos-web=sess; Path=/"),
                            """{"id":"owner","role":"editor","root":""}""",
                        )
                        pathOnly == "/api/web/session" && req.method == "DELETE" -> writeHttpResponse(
                            out,
                            "204 No Content",
                            emptyMap(),
                            "",
                        )
                        pathOnly == "/api/sync/v1/devices" -> writeHttpResponse(
                            out,
                            "201 Created",
                            mapOf("Content-Type" to "application/json"),
                            """
                            {
                              "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                              "log_generation": "01985000-0000-7000-8000-000000000010",
                              "device_id": "01985000-0000-7000-8000-000000000021",
                              "device_token": "$deviceToken",
                              "account_id": "owner",
                              "device_name": "galaxy-tab",
                              "role": "editor",
                              "scope_root": ""
                            }
                            """.trimIndent(),
                        )
                        pathOnly == "/api/sync/v1/snapshot" -> {
                            val after = queryParam(req.path, "after_entity_id")
                            if (resnapshotMode.get()) {
                                // Only e1 survives after resnapshot (e2 clean deleted, e3 dirty deleted).
                                writeHttpResponse(
                                    out,
                                    "200 OK",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                      "log_generation": "01985000-0000-7000-8000-000000000020",
                                      "snapshot_cursor": 10,
                                      "entities": [
                                        {"entity_id":"$e1","kind":"markdown","path":"a.md","revision":1,"content_hash":"$hash1","size_bytes":10,"deleted":false,"updated_at":"2026-12-20T00:00:00Z"}
                                      ]
                                    }
                                    """.trimIndent(),
                                )
                            } else if (after == null) {
                                writeHttpResponse(
                                    out,
                                    "200 OK",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                      "log_generation": "01985000-0000-7000-8000-000000000010",
                                      "snapshot_cursor": 3,
                                      "next_after_entity_id": "$e1",
                                      "entities": [
                                        {"entity_id":"$e1","kind":"markdown","path":"a.md","revision":1,"content_hash":"$hash1","size_bytes":10,"deleted":false,"updated_at":"2026-12-20T00:00:00Z"}
                                      ]
                                    }
                                    """.trimIndent(),
                                )
                            } else if (after == e1) {
                                if (failSecondPageOnce.compareAndSet(true, false)) {
                                    writeHttpResponse(out, "503 Service Unavailable", emptyMap(), "transient error")
                                } else {
                                    writeHttpResponse(
                                        out,
                                        "200 OK",
                                        mapOf("Content-Type" to "application/json"),
                                        """
                                        {
                                          "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                          "log_generation": "01985000-0000-7000-8000-000000000010",
                                          "snapshot_cursor": 4,
                                          "entities": [
                                            {"entity_id":"$e2","kind":"markdown","path":"b.md","revision":1,"content_hash":"$hash2","size_bytes":10,"deleted":false,"updated_at":"2026-12-20T00:00:00Z"},
                                            {"entity_id":"$e3","kind":"markdown","path":"c.md","revision":1,"content_hash":"$hash3","size_bytes":10,"deleted":false,"updated_at":"2026-12-20T00:00:00Z"}
                                          ]
                                        }
                                        """.trimIndent(),
                                    )
                                }
                            } else {
                                writeHttpResponse(out, "400 Bad Request", emptyMap(), "unexpected cursor")
                            }
                        }
                        pathOnly == "/api/sync/v1/changes" -> {
                            val reqGen = queryParam(req.path, "log_generation")
                            if (resnapshotMode.get() && reqGen != "01985000-0000-7000-8000-000000000020") {
                                writeHttpResponse(
                                    out,
                                    "409 Conflict",
                                    mapOf("Content-Type" to "application/json"),
                                    """{"error":{"code":"resnapshot_required","message":"gen changed"}}""",
                                )
                            } else {
                                writeHttpResponse(
                                    out,
                                    "200 OK",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                      "log_generation": "${reqGen ?: "01985000-0000-7000-8000-000000000010"}",
                                      "next_cursor": ${queryParam(req.path, "cursor")?.toLongOrNull() ?: 3L},
                                      "has_more": false,
                                      "events": []
                                    }
                                    """.trimIndent(),
                                )
                            }
                        }
                        pathOnly.startsWith("/api/sync/v1/blobs/") -> {
                            val decoded = java.net.URLDecoder.decode(pathOnly, "UTF-8")
                            val body = when {
                                decoded.contains(hash1) -> body1
                                decoded.contains(hash2) -> body2
                                else -> body3
                            }
                            writeHttpResponse(out, "200 OK", mapOf("Content-Type" to "application/octet-stream"), body)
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
                loginToken = "b".repeat(64),
            )

            // First attempt fails on page 2 -> logGeneration MUST remain null so cursor is not prematurely committed!
            val firstErr = runCatching { engine.connectAndSync(config) }.exceptionOrNull()
            assertNotNull(firstErr)
            assertNull(repo.loadSyncMeta().logGeneration)

            // Retry completes all snapshot pages and fixes conservative first-page cursor (3).
            val resumed = engine.syncWithSavedDevice()
            assertEquals(3, resumed.pulled)
            assertEquals(3L, resumed.lastSeq)
            assertEquals(3, repo.listNotes().size)
            assertEquals(body2, repo.loadNote(e2)?.markdownContent)
            assertEquals(body3, repo.loadNote(e3)?.markdownContent)

            // Edit e3 locally (dirty), keep e2 clean, then trigger server resnapshot where e2 & e3 were deleted.
            repo.saveMarkdownEdit(e3, "# 문서 3 로컬 편집\n")
            resnapshotMode.set(true)
            val resnap = engine.syncWithSavedDevice()
            assertTrue(resnap.resnapshotted)
            assertEquals(1, resnap.conflicts)
            assertNull("clean deleted e2 must be purged", repo.loadNote(e2))
            assertEquals("# 문서 3 로컬 편집\n", repo.loadNote(e3)?.markdownContent)
            assertEquals(listOf(e3), repo.listConflicts().map { it.entityId })
        } finally {
            running.set(false)
            runCatching { serverSocket.close() }
            serverThread.join(2_000L)
            dir.deleteRecursively()
        }
    }

    @Test
    fun doesNotSkipOtherDeviceChangeWhenPushReceiptHasHigherSeqAndConsumesHasMore() {
        val dir = Files.createTempDirectory("galaxy-sync-cursor-order").toFile()
        val deviceToken = "c".repeat(64)
        val eLocal = "01985000-0000-7000-8000-000000000201"
        val eOther2 = "01985000-0000-7000-8000-000000000202"
        val eOther4 = "01985000-0000-7000-8000-000000000204"
        val localV1 = "# 내 노트\nv1\n"
        val localV2 = "# 내 노트\nv2\n"
        val otherBody2 = "# 다른 기기 seq 2\n"
        val otherBody4 = "# 다른 기기 seq 4\n"
        val hLocal1 = LocalInkRepository.sha256Prefixed(localV1.encodeToByteArray())
        val hLocal2 = LocalInkRepository.sha256Prefixed(localV2.encodeToByteArray())
        val hOther2 = LocalInkRepository.sha256Prefixed(otherBody2.encodeToByteArray())
        val hOther4 = LocalInkRepository.sha256Prefixed(otherBody4.encodeToByteArray())

        val pushed = AtomicBoolean(false)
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
                        pathOnly == "/api/web/session" && req.method == "POST" -> writeHttpResponse(
                            out,
                            "200 OK",
                            mapOf("Content-Type" to "application/json", "Set-Cookie" to "knowledgeos-web=sess; Path=/"),
                            """{"id":"owner","role":"editor","root":""}""",
                        )
                        pathOnly == "/api/web/session" && req.method == "DELETE" -> writeHttpResponse(
                            out,
                            "204 No Content",
                            emptyMap(),
                            "",
                        )
                        pathOnly == "/api/sync/v1/devices" -> writeHttpResponse(
                            out,
                            "201 Created",
                            mapOf("Content-Type" to "application/json"),
                            """
                            {
                              "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                              "log_generation": "01985000-0000-7000-8000-000000000010",
                              "device_id": "01985000-0000-7000-8000-000000000022",
                              "device_token": "$deviceToken",
                              "account_id": "owner",
                              "device_name": "galaxy-tab",
                              "role": "editor",
                              "scope_root": ""
                            }
                            """.trimIndent(),
                        )
                        pathOnly == "/api/sync/v1/snapshot" -> writeHttpResponse(
                            out,
                            "200 OK",
                            mapOf("Content-Type" to "application/json"),
                            """
                            {
                              "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                              "log_generation": "01985000-0000-7000-8000-000000000010",
                              "snapshot_cursor": 1,
                              "entities": [
                                {"entity_id":"$eLocal","kind":"markdown","path":"mine.md","revision":1,"content_hash":"$hLocal1","size_bytes":12,"deleted":false,"updated_at":"2026-12-20T00:00:00Z"}
                              ]
                            }
                            """.trimIndent(),
                        )
                        pathOnly == "/api/sync/v1/operations" -> {
                            pushed.set(true)
                            val root = Json.parseToJsonElement(req.body).jsonObject
                            val opId = root.getValue("operation_id").jsonPrimitive.content
                            // Push gets change_seq = 3 while another device concurrently wrote seq = 2 and seq = 4!
                            writeHttpResponse(
                                out,
                                "201 Created",
                                mapOf("Content-Type" to "application/json"),
                                """
                                {
                                  "operation_id": "$opId",
                                  "entity_id": "$eLocal",
                                  "kind": "markdown",
                                  "revision": 2,
                                  "path": "mine.md",
                                  "content_hash": "$hLocal2",
                                  "deleted": false,
                                  "change_seq": 3,
                                  "replayed": false
                                }
                                """.trimIndent(),
                            )
                        }
                        pathOnly == "/api/sync/v1/changes" -> {
                            val cursor = queryParam(req.path, "cursor")?.toLongOrNull() ?: 0L
                            if (!pushed.get()) {
                                writeHttpResponse(
                                    out,
                                    "200 OK",
                                    mapOf("Content-Type" to "application/json"),
                                    """{"sync_vault_id":"01985000-0000-7000-8000-000000000001","log_generation":"01985000-0000-7000-8000-000000000010","next_cursor":1,"has_more":false,"events":[]}""",
                                )
                            } else if (cursor == 1L) {
                                // First page: seq=2 (other device) with has_more=true!
                                writeHttpResponse(
                                    out,
                                    "200 OK",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                      "log_generation": "01985000-0000-7000-8000-000000000010",
                                      "next_cursor": 2,
                                      "has_more": true,
                                      "events": [
                                        {"seq":2,"entity_id":"$eOther2","kind":"markdown","path":"other2.md","revision":1,"content_hash":"$hOther2","size_bytes":20,"deleted":false,"recorded_at":"2026-12-20T00:01:00Z"}
                                      ]
                                    }
                                    """.trimIndent(),
                                )
                            } else if (cursor == 2L) {
                                // Second page: seq=3 (echo) and seq=4 (other device), has_more=false.
                                writeHttpResponse(
                                    out,
                                    "200 OK",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                                      "log_generation": "01985000-0000-7000-8000-000000000010",
                                      "next_cursor": 4,
                                      "has_more": false,
                                      "events": [
                                        {"seq":3,"entity_id":"$eLocal","kind":"markdown","path":"mine.md","revision":2,"content_hash":"$hLocal2","size_bytes":12,"deleted":false,"recorded_at":"2026-12-20T00:01:01Z"},
                                        {"seq":4,"entity_id":"$eOther4","kind":"markdown","path":"other4.md","revision":1,"content_hash":"$hOther4","size_bytes":20,"deleted":false,"recorded_at":"2026-12-20T00:01:02Z"}
                                      ]
                                    }
                                    """.trimIndent(),
                                )
                            } else {
                                writeHttpResponse(
                                    out,
                                    "200 OK",
                                    mapOf("Content-Type" to "application/json"),
                                    """{"sync_vault_id":"01985000-0000-7000-8000-000000000001","log_generation":"01985000-0000-7000-8000-000000000010","next_cursor":$cursor,"has_more":false,"events":[]}""",
                                )
                            }
                        }
                        pathOnly.startsWith("/api/sync/v1/blobs/") -> {
                            val decoded = java.net.URLDecoder.decode(pathOnly, "UTF-8")
                            val body = when {
                                decoded.contains(hLocal2) -> localV2
                                decoded.contains(hOther2) -> otherBody2
                                decoded.contains(hOther4) -> otherBody4
                                else -> localV1
                            }
                            writeHttpResponse(out, "200 OK", mapOf("Content-Type" to "application/octet-stream"), body)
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
            engine.connectAndSync(
                SyncEndpointConfig(
                    baseUrl = "http://127.0.0.1:${serverSocket.localPort}",
                    accountId = "owner",
                    loginToken = "c".repeat(64),
                ),
            )

            repo.saveMarkdownEdit(eLocal, localV2)
            val outcome = engine.syncWithSavedDevice()
            assertEquals(1, outcome.pushed)
            assertEquals(4L, outcome.lastSeq)
            assertEquals(otherBody2, repo.loadNote(eOther2)?.markdownContent)
            assertEquals(otherBody4, repo.loadNote(eOther4)?.markdownContent)
            assertEquals(localV2, repo.loadNote(eLocal)?.markdownContent)
        } finally {
            running.set(false)
            runCatching { serverSocket.close() }
            serverThread.join(2_000L)
            dir.deleteRecursively()
        }
    }

    @Test
    fun preservesInkConflictOnPushConflictAndResyncsCleanlyAfterKeepLocal() {
        val dir = Files.createTempDirectory("galaxy-sync-ink-conflict").toFile()
        val deviceToken = "d".repeat(64)
        val inkId = "01985000-0000-7000-8000-000000000301"

        val v1Ctrl = InkCanvasController()
        v1Ctrl.addStroke(listOf(InkSample(1_000, 1_000, 0L, 400, 0, 0), InkSample(2_000, 2_000, 4_000L, 420, 0, 0)))
        val v1Doc = v1Ctrl.toDocument().copy(id = inkId)
        val v1Json = v1Doc.encode().decodeToString()
        val v1Hash = LocalInkRepository.sha256Prefixed(v1Doc.encode())

        val v2Ctrl = InkCanvasController()
        repeat(3) { i ->
            v2Ctrl.addStroke(
                listOf(
                    InkSample((i + 1) * 1_000, 1_000, 0L, 450, 0, 0),
                    InkSample((i + 1) * 1_000 + 400, 2_000, 4_000L, 470, 0, 0),
                ),
            )
        }
        val v2Doc = v2Ctrl.toDocument().copy(id = inkId)
        val v2Json = v2Doc.encode().decodeToString()
        val v2Hash = LocalInkRepository.sha256Prefixed(v2Doc.encode())

        val pushAttempts = AtomicInteger(0)
        val serverNowV2 = AtomicBoolean(false)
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
                        pathOnly == "/api/web/session" && req.method == "POST" -> writeHttpResponse(
                            out,
                            "200 OK",
                            mapOf("Content-Type" to "application/json", "Set-Cookie" to "knowledgeos-web=sess; Path=/"),
                            """{"id":"owner","role":"editor","root":""}""",
                        )
                        pathOnly == "/api/web/session" && req.method == "DELETE" -> writeHttpResponse(
                            out,
                            "204 No Content",
                            emptyMap(),
                            "",
                        )
                        pathOnly == "/api/sync/v1/devices" -> writeHttpResponse(
                            out,
                            "201 Created",
                            mapOf("Content-Type" to "application/json"),
                            """
                            {
                              "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                              "log_generation": "01985000-0000-7000-8000-000000000010",
                              "device_id": "01985000-0000-7000-8000-000000000023",
                              "device_token": "$deviceToken",
                              "account_id": "owner",
                              "device_name": "galaxy-tab",
                              "role": "editor",
                              "scope_root": ""
                            }
                            """.trimIndent(),
                        )
                        pathOnly == "/api/sync/v1/snapshot" -> writeHttpResponse(
                            out,
                            "200 OK",
                            mapOf("Content-Type" to "application/json"),
                            """
                            {
                              "sync_vault_id": "01985000-0000-7000-8000-000000000001",
                              "log_generation": "01985000-0000-7000-8000-000000000010",
                              "snapshot_cursor": 1,
                              "entities": [
                                {"entity_id":"$inkId","kind":"knowledge_object","path":"team/sketch.ink","revision":1,"content_hash":"$v1Hash","size_bytes":256,"deleted":false,"updated_at":"2026-12-20T00:00:00Z"}
                              ]
                            }
                            """.trimIndent(),
                        )
                        pathOnly == "/api/sync/v1/objects/$inkId" -> {
                            val title = if (serverNowV2.get()) "서버 수정 필기 v2" else "초기 필기 v1"
                            val docJson = if (serverNowV2.get()) v2Json else v1Json
                            writeHttpResponse(
                                out,
                                "200 OK",
                                mapOf("Content-Type" to "application/json"),
                                """{"id":"$inkId","title":"$title","ink_document":$docJson}""",
                            )
                        }
                        pathOnly == "/api/sync/v1/changes" -> writeHttpResponse(
                            out,
                            "200 OK",
                            mapOf("Content-Type" to "application/json"),
                            """{"sync_vault_id":"01985000-0000-7000-8000-000000000001","log_generation":"01985000-0000-7000-8000-000000000010","next_cursor":${queryParam(req.path, "cursor")?.toLongOrNull() ?: 1L},"has_more":false,"events":[]}""",
                        )
                        pathOnly == "/api/sync/v1/operations" -> {
                            val attempt = pushAttempts.incrementAndGet()
                            val root = Json.parseToJsonElement(req.body).jsonObject
                            val opId = root.getValue("operation_id").jsonPrimitive.content
                            val op = root.getValue("operation").jsonObject
                            assertEquals("upsert_ink_object", op.getValue("op").jsonPrimitive.content)
                            if (attempt == 1) {
                                serverNowV2.set(true)
                                writeHttpResponse(
                                    out,
                                    "409 Conflict",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "error": {
                                        "code": "sync_conflict",
                                        "message": "revision mismatch",
                                        "details": {
                                          "reason": "base_revision_mismatch",
                                          "current_revision": 2,
                                          "current_hash": "$v2Hash",
                                          "current_path": "team/sketch.ink"
                                        }
                                      }
                                    }
                                    """.trimIndent(),
                                )
                            } else {
                                assertEquals(2L, op.getValue("base_revision").jsonPrimitive.content.toLong())
                                val sentJson = op.getValue("ink_document_json").jsonPrimitive.content
                                val sentHash = LocalInkRepository.sha256Prefixed(sentJson.encodeToByteArray())
                                writeHttpResponse(
                                    out,
                                    "201 Created",
                                    mapOf("Content-Type" to "application/json"),
                                    """
                                    {
                                      "operation_id": "$opId",
                                      "entity_id": "$inkId",
                                      "kind": "knowledge_object",
                                      "revision": 3,
                                      "path": "team/sketch.ink",
                                      "content_hash": "$sentHash",
                                      "deleted": false,
                                      "change_seq": 5,
                                      "replayed": false
                                    }
                                    """.trimIndent(),
                                )
                            }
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
            engine.connectAndSync(
                SyncEndpointConfig(
                    baseUrl = "http://127.0.0.1:${serverSocket.localPort}",
                    accountId = "owner",
                    loginToken = "d".repeat(64),
                ),
            )
            assertEquals(1, repo.loadNote(inkId)?.inkDocument?.layers?.single()?.strokes?.size)

            // Draw a 2-stroke local Ink edit offline.
            val localCtrl = InkCanvasController()
            repeat(2) { i ->
                localCtrl.addStroke(
                    listOf(
                        InkSample((i + 1) * 2_000, 3_000, 0L, 500, 0, 0),
                        InkSample((i + 1) * 2_000 + 500, 4_000, 5_000L, 520, 0, 0),
                    ),
                )
            }
            val localDoc = localCtrl.toDocument().copy(id = inkId)
            val localHash = LocalInkRepository.sha256Prefixed(localDoc.encode())
            repo.saveInkNoteOffline("team/sketch.ink", "갤럭시 로컬 필기", localDoc)

            // Push hits 409 -> fetches remote Ink JSON from /api/sync/v1/objects/{id} and preserves Ink conflict.
            val firstSync = engine.syncWithSavedDevice()
            assertEquals(1, firstSync.conflicts)
            assertEquals(0, firstSync.pushed)
            val conflict = repo.listConflicts().single()
            assertEquals(VaultNoteKind.INK, conflict.kind)
            assertEquals("서버 수정 필기 v2", conflict.serverTitle)
            assertEquals(v2Json, conflict.serverContent)
            assertEquals(2, repo.loadNote(inkId)?.inkDocument?.layers?.single()?.strokes?.size)

            // Keep local Ink and resync -> pushes upsert_ink_object targeting rev 2, succeeds as rev 3!
            assertTrue(repo.resolveConflict(inkId, keepLocal = true))
            val secondSync = engine.syncWithSavedDevice()
            assertEquals(1, secondSync.pushed)
            assertEquals(0, secondSync.conflicts)
            assertTrue(repo.listConflicts().isEmpty())

            val reopened = LocalVaultRepository(dir)
            val finalNote = reopened.loadNote(inkId)
            assertEquals(VaultNoteKind.INK, finalNote?.summary?.kind)
            assertEquals(3L, finalNote?.summary?.revision)
            assertEquals(localHash, finalNote?.summary?.contentHash)
            assertFalse(finalNote?.summary?.localDirty ?: true)
            assertEquals(2, finalNote?.inkDocument?.layers?.single()?.strokes?.size)
        } finally {
            running.set(false)
            runCatching { serverSocket.close() }
            serverThread.join(2_000L)
            dir.deleteRecursively()
        }
    }

    private fun queryParam(pathAndQuery: String, key: String): String? {
        val query = pathAndQuery.substringAfter('?', "")
        if (query.isEmpty()) return null
        return query.split('&')
            .mapNotNull { part ->
                val eq = part.indexOf('=')
                if (eq <= 0) null else part.substring(0, eq) to java.net.URLDecoder.decode(part.substring(eq + 1), "UTF-8")
            }
            .firstOrNull { it.first == key }
            ?.second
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
