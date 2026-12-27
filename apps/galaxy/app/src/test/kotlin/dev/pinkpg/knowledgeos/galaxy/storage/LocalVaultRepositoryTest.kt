package dev.pinkpg.knowledgeos.galaxy.storage

import dev.pinkpg.knowledgeos.galaxy.capture.InkCanvasController
import dev.pinkpg.knowledgeos.ink.InkSample
import dev.pinkpg.knowledgeos.ink.encode
import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LocalVaultRepositoryTest {
    @Test
    fun persistsMultipleMarkdownAndInkNotesAcrossRestartWithKoreanSearch() {
        val dir = Files.createTempDirectory("galaxy-vault-repo").toFile()
        try {
            val repo = LocalVaultRepository(dir)
            val md1 = repo.createMarkdownNote(
                path = "team/회의 메모.md",
                content = "# 주간 회의\n동기화 아키텍처와 오프라인 저장소 논의\n",
                nowMs = 1_000L,
            )
            val md2 = repo.createMarkdownNote(
                path = "team/체크리스트.md",
                content = "# 배포 전 확인\n갤럭시 S펜 필기 검증\n",
                nowMs = 2_000L,
            )

            val controller = InkCanvasController()
            controller.addStroke(
                listOf(
                    InkSample(1_000, 2_000, 0L, 400, 100, 100),
                    InkSample(9_000, 8_000, 12_000L, 600, 120, 110),
                ),
            )
            val ink = repo.saveInkNoteOffline(
                path = "team/현장스케치.ink",
                title = "현장 스케치 필기",
                document = controller.toDocument(),
                nowMs = 3_000L,
            )

            assertEquals(3, repo.listOutbox().size)

            // Reopen repository from disk to verify full restart persistence.
            val reopened = LocalVaultRepository(dir)
            val notes = reopened.listNotes()
            assertEquals(3, notes.size)
            assertEquals(3, reopened.listOutbox().size)

            val loadedMd1 = reopened.loadNote(md1.summary.entityId)
            assertNotNull(loadedMd1)
            assertEquals("# 주간 회의\n동기화 아키텍처와 오프라인 저장소 논의\n", loadedMd1?.markdownContent)

            val loadedInk = reopened.loadNote(ink.summary.entityId)
            assertNotNull(loadedInk?.inkDocument)
            assertEquals(1, loadedInk?.inkDocument?.layers?.single()?.strokes?.size)

            val mdHits = reopened.searchNotes("오프라인 아키텍처")
            assertEquals(listOf(md1.summary.entityId), mdHits.map { it.entityId })

            val inkHits = reopened.searchNotes("스케치")
            assertEquals(listOf(ink.summary.entityId), inkHits.map { it.entityId })

            // Editing an existing note updates content and keeps one latest outbox entry per entity.
            reopened.saveMarkdownEdit(md2.summary.entityId, "# 배포 전 확인\n수정된 체크리스트\n", nowMs = 4_000L)
            assertEquals(3, reopened.listOutbox().size)
            assertEquals("# 배포 전 확인\n수정된 체크리스트\n", reopened.loadNote(md2.summary.entityId)?.markdownContent)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun preservesConflictAndSupportsKeepLocalAndAcceptServerResolution() {
        val dir = Files.createTempDirectory("galaxy-vault-conflict").toFile()
        try {
            val repo = LocalVaultRepository(dir)
            val entityId = "01985000-0000-7000-8000-000000000501"
            val hashV1 = LocalInkRepository.sha256Prefixed("# 원문\n".encodeToByteArray())
            val hashV2 = LocalInkRepository.sha256Prefixed("# 서버 수정본\n".encodeToByteArray())

            assertFalse(repo.applyRemoteMarkdown(entityId, "notes/doc.md", 1L, hashV1, "# 원문\n"))
            repo.saveMarkdownEdit(entityId, "# 갤럭시 오프라인 수정\n")

            // Remote edit arrives while local edit is dirty -> conflict recorded, local file untouched!
            val conflicted = repo.applyRemoteMarkdown(entityId, "notes/doc.md", 2L, hashV2, "# 서버 수정본\n")
            assertTrue(conflicted)
            assertEquals("# 갤럭시 오프라인 수정\n", repo.loadNote(entityId)?.markdownContent)
            assertEquals(1, repo.listConflicts().size)
            assertEquals("# 서버 수정본\n", repo.listConflicts().single().serverContent)

            // KeepLocal re-enqueues a Replace targeting server rev 2 / hashV2.
            assertTrue(repo.resolveConflict(entityId, keepLocal = true))
            assertTrue(repo.listConflicts().isEmpty())
            val queued = repo.listOutbox().single { it.entityId == entityId }
            assertEquals(2L, queued.baseRevision)
            assertEquals(hashV2, queued.baseHash)
            assertEquals("# 갤럭시 오프라인 수정\n", queued.contentUtf8)

            // Another conflict resolved with AcceptServer overwrites local content cleanly.
            val hashV3 = LocalInkRepository.sha256Prefixed("# 서버 최종본\n".encodeToByteArray())
            assertTrue(repo.applyRemoteMarkdown(entityId, "notes/doc.md", 3L, hashV3, "# 서버 최종본\n"))
            assertTrue(repo.resolveConflict(entityId, keepLocal = false))
            assertTrue(repo.listConflicts().isEmpty())
            assertTrue(repo.listOutbox().none { it.entityId == entityId })
            assertEquals("# 서버 최종본\n", repo.loadNote(entityId)?.markdownContent)
            assertEquals(3L, repo.loadNote(entityId)?.summary?.revision)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun encryptsDeviceTokenAtRestAndSupportsLegacyMigrationAndTamperRejection() {
        val dir = Files.createTempDirectory("galaxy-vault-token-sec").toFile()
        try {
            val protector = AesGcmDeviceTokenProtector.ephemeral()
            val repo = LocalVaultRepository(dir, protector)
            val rawSecret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

            repo.saveSyncMeta(
                GalaxySyncMeta(
                    syncVaultId = "01985000-0000-7000-8000-000000000001",
                    deviceId = "01985000-0000-7000-8000-000000000002",
                    deviceToken = rawSecret,
                    serverUrl = "https://kos.example.test",
                    accountId = "editor",
                ),
            )

            val metaFile = File(dir, "sync-meta.json")
            val onDisk = metaFile.readText(Charsets.UTF_8)
            assertFalse("plaintext device token must not be written to disk", onDisk.contains(rawSecret))
            assertFalse("legacy plaintext key must not be written", onDisk.contains("\"device_token\""))
            assertTrue("encrypted device token key must exist", onDisk.contains("\"device_token_enc\""))
            assertTrue(onDisk.contains(DeviceTokenCipher.WIRE_PREFIX))

            val loaded = LocalVaultRepository(dir, protector).loadSyncMeta()
            assertEquals(rawSecret, loaded.deviceToken)
            assertEquals("editor", loaded.accountId)

            // Tampered ciphertext must fail closed to null (trigger re-auth, never crash).
            metaFile.writeText(
                """{"device_id":"d1","device_token_enc":"ks-aesgcm-v1:AAAAAAAAAAAAAAAA:AAAA"}""",
                Charsets.UTF_8,
            )
            val tampered = LocalVaultRepository(dir, protector).loadSyncMeta()
            assertNull(tampered.deviceToken)

            // Legacy plaintext sync-meta.json remains readable for smooth upgrade.
            metaFile.writeText(
                """{"device_id":"d1","device_token":"$rawSecret"}""",
                Charsets.UTF_8,
            )
            val legacyLoaded = LocalVaultRepository(dir, protector).loadSyncMeta()
            assertEquals(rawSecret, legacyLoaded.deviceToken)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun preservesInkConflictAndResolvesKeepLocalAndAcceptServerAcrossRestart() {
        val dir = Files.createTempDirectory("galaxy-vault-ink-conflict").toFile()
        try {
            val repo = LocalVaultRepository(dir)
            val entityId = "01985000-0000-7000-8000-000000000601"

            val v1Controller = InkCanvasController()
            v1Controller.addStroke(
                listOf(
                    InkSample(1_000, 1_000, 0L, 400, 0, 0),
                    InkSample(2_000, 2_000, 5_000L, 450, 0, 0),
                ),
            )
            val docV1 = v1Controller.toDocument().copy(id = entityId)
            val hashV1 = LocalInkRepository.sha256Prefixed(docV1.encode())

            assertFalse(
                repo.applyRemoteInk(
                    entityId = entityId,
                    path = "team/필기충돌.ink",
                    title = "초기 필기",
                    revision = 1L,
                    manifestHash = hashV1,
                    document = docV1,
                ),
            )

            // Offline local edit adds a second stroke.
            val localController = InkCanvasController()
            localController.addStroke(
                listOf(
                    InkSample(1_000, 1_000, 0L, 400, 0, 0),
                    InkSample(2_000, 2_000, 5_000L, 450, 0, 0),
                ),
            )
            localController.addStroke(
                listOf(
                    InkSample(5_000, 5_000, 0L, 600, 0, 0),
                    InkSample(9_000, 7_000, 8_000L, 650, 0, 0),
                ),
            )
            val localDoc = localController.toDocument().copy(id = entityId)
            repo.saveInkNoteOffline("team/필기충돌.ink", "로컬 필기", localDoc, nowMs = 2_000L)

            // Remote rev 2 with 3 strokes arrives while local is dirty -> conflict preserved, local untouched.
            val serverV2Controller = InkCanvasController()
            repeat(3) { idx ->
                val base = (idx + 1) * 1_500
                serverV2Controller.addStroke(
                    listOf(
                        InkSample(base, base, 0L, 500, 0, 0),
                        InkSample(base + 500, base + 500, 4_000L, 520, 0, 0),
                    ),
                )
            }
            val serverDocV2 = serverV2Controller.toDocument().copy(id = entityId)
            val hashV2 = LocalInkRepository.sha256Prefixed(serverDocV2.encode())

            assertTrue(
                repo.applyRemoteInk(
                    entityId = entityId,
                    path = "team/필기충돌.ink",
                    title = "서버 필기 v2",
                    revision = 2L,
                    manifestHash = hashV2,
                    document = serverDocV2,
                    nowMs = 3_000L,
                ),
            )

            // Reopen from disk to ensure conflict kind & both copies survive restart.
            val reopened = LocalVaultRepository(dir)
            val conflict = reopened.listConflicts().single()
            assertEquals(VaultNoteKind.INK, conflict.kind)
            assertEquals("서버 필기 v2", conflict.serverTitle)
            assertEquals(2L, conflict.serverRevision)
            assertEquals(hashV2, conflict.serverHash)
            assertEquals(2, reopened.loadNote(entityId)?.inkDocument?.layers?.single()?.strokes?.size)
            assertFalse("must not write markdown file for ink conflict", File(dir, "notes/$entityId.md").exists())
            assertTrue(File(dir, "notes/$entityId.kosink.json").isFile)

            // Resolve with keepLocal -> preserves Ink kind, 2 strokes, and queues upsert_ink_object targeting rev 2/hashV2.
            assertTrue(reopened.resolveConflict(entityId, keepLocal = true, nowMs = 4_000L))
            assertTrue(reopened.listConflicts().isEmpty())
            val afterKeepLocal = LocalVaultRepository(dir)
            val keptNote = afterKeepLocal.loadNote(entityId)
            assertEquals(VaultNoteKind.INK, keptNote?.summary?.kind)
            assertEquals(2, keptNote?.inkDocument?.layers?.single()?.strokes?.size)
            val queued = afterKeepLocal.listOutbox().single { it.entityId == entityId }
            assertEquals("upsert_ink_object", queued.op)
            assertEquals(VaultNoteKind.INK, queued.kind)
            assertEquals(2L, queued.baseRevision)
            assertEquals(hashV2, queued.baseHash)
            assertNotNull(queued.inkJson)
            assertFalse(File(dir, "notes/$entityId.md").exists())

            // Next remote rev 3 conflicts again -> acceptServer writes validated server Ink JSON & manifest hash.
            val serverV3Controller = InkCanvasController()
            repeat(4) { idx ->
                val base = (idx + 1) * 1_200
                serverV3Controller.addStroke(
                    listOf(
                        InkSample(base, base, 0L, 450, 0, 0),
                        InkSample(base + 300, base + 400, 3_000L, 480, 0, 0),
                    ),
                )
            }
            val serverDocV3 = serverV3Controller.toDocument().copy(id = entityId)
            val hashV3 = LocalInkRepository.sha256Prefixed(serverDocV3.encode())
            assertTrue(
                afterKeepLocal.applyRemoteInk(
                    entityId = entityId,
                    path = "team/필기충돌.ink",
                    title = "서버 필기 v3",
                    revision = 3L,
                    manifestHash = hashV3,
                    document = serverDocV3,
                    nowMs = 5_000L,
                ),
            )
            assertTrue(afterKeepLocal.resolveConflict(entityId, keepLocal = false, nowMs = 6_000L))

            val afterAcceptServer = LocalVaultRepository(dir)
            assertTrue(afterAcceptServer.listConflicts().isEmpty())
            assertTrue(afterAcceptServer.listOutbox().none { it.entityId == entityId })
            val acceptedNote = afterAcceptServer.loadNote(entityId)
            assertEquals(VaultNoteKind.INK, acceptedNote?.summary?.kind)
            assertEquals("서버 필기 v3", acceptedNote?.summary?.title)
            assertEquals(3L, acceptedNote?.summary?.revision)
            assertEquals(hashV3, acceptedNote?.summary?.contentHash)
            assertFalse(acceptedNote?.summary?.localDirty ?: true)
            assertEquals(4, acceptedNote?.inkDocument?.layers?.single()?.strokes?.size)
            assertFalse(File(dir, "notes/$entityId.md").exists())
        } finally {
            dir.deleteRecursively()
        }
    }
}
