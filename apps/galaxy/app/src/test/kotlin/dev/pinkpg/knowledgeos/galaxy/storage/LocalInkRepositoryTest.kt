package dev.pinkpg.knowledgeos.galaxy.storage

import dev.pinkpg.knowledgeos.galaxy.capture.InkCanvasController
import dev.pinkpg.knowledgeos.ink.InkSample
import java.nio.file.Files
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LocalInkRepositoryTest {
    @Test
    fun offlineAtomicSaveRestoresExactStrokesAcrossRestartAndTracksSyncState() {
        val dir = Files.createTempDirectory("kos-galaxy-repo-").toFile()
        try {
            val repo1 = LocalInkRepository(dir)
            val controller = InkCanvasController()
            controller.addStroke(
                listOf(
                    InkSample(12_000, 24_000, 0L, 500, 120, 400),
                    InkSample(36_000, 48_000, 12_000L, 620, 140, 410),
                ),
            )

            val saved1 = repo1.saveOffline("비행기 모드 노트", controller.toDocument(), nowMs = 1_700_000_000_000L)
            val rawBytes1 = repo1.readRawInkBytes()
            assertNotNull(rawBytes1)
            assertFalse(saved1.isSyncedLatest)

            // Same content keeps same idempotency key
            val savedAgain = repo1.saveOffline("비행기 모드 노트", controller.toDocument(), nowMs = 1_700_000_001_000L)
            assertEquals(saved1.idempotencyKey, savedAgain.idempotencyKey)

            // Simulate app force-kill and restart with a fresh repository instance
            val repo2 = LocalInkRepository(dir)
            val restored = repo2.loadLatest()
            assertNotNull(restored)
            assertEquals("비행기 모드 노트", restored!!.title)
            assertEquals(saved1.document.id, restored.document.id)
            assertEquals(saved1.sha256, restored.sha256)
            assertEquals(1, restored.document.layers.single().strokes.size)
            assertArrayEquals(rawBytes1, repo2.readRawInkBytes())

            // Mark synced and verify persistence across another restart
            val synced = repo2.markSynced(
                objectId = "01950000-0000-7000-8000-000000000001",
                revision = 1L,
                manifestHash = "sha256:abcd",
                syncedSha256 = restored.sha256,
            )
            assertNotNull(synced)
            assertTrue(synced!!.isSyncedLatest)

            val repo3 = LocalInkRepository(dir)
            val restoredSynced = repo3.loadLatest()!!
            assertTrue(restoredSynced.isSyncedLatest)
            assertEquals(1L, restoredSynced.syncedRevision)

            // Adding a new stroke generates a new idempotency key and marks as unsynced
            controller.addStroke(listOf(InkSample(80_000, 90_000, 20_000L, 400, 100, 100)))
            val edited = repo3.saveOffline("비행기 모드 노트", controller.toDocument(), nowMs = 1_700_000_002_000L)
            assertNotEquals(saved1.idempotencyKey, edited.idempotencyKey)
            assertFalse(edited.isSyncedLatest)
            assertEquals("01950000-0000-7000-8000-000000000001", edited.syncedObjectId)
        } finally {
            dir.deleteRecursively()
        }
    }
}
