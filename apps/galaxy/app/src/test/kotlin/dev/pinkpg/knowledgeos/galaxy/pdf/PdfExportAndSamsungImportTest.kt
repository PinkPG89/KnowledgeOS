package dev.pinkpg.knowledgeos.galaxy.pdf

import dev.pinkpg.knowledgeos.galaxy.capture.InkCanvasController
import dev.pinkpg.knowledgeos.galaxy.migration.SamsungNotesImporter
import dev.pinkpg.knowledgeos.galaxy.storage.LocalVaultRepository
import dev.pinkpg.knowledgeos.ink.InkSample
import java.io.ByteArrayOutputStream
import java.nio.file.Files
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PdfExportAndSamsungImportTest {
    @Test
    fun preservesOriginalPdfBytesAndExportsMultiPageVectorSharePdf() {
        val dir = Files.createTempDirectory("galaxy-pdf-test").toFile()
        try {
            val pdfStore = PdfAnnotationStore(dir)
            val originalPdf = (
                "%PDF-1.4\n" +
                    "1 0 obj << /Type /Page >> endobj\n" +
                    "2 0 obj << /Type /Page >> endobj\n" +
                    "%%EOF\n"
                ).encodeToByteArray()

            val preserved = pdfStore.preserveOriginalPdf("강의자료.pdf", originalPdf)
            assertEquals(2, preserved.pageCount)
            assertArrayEquals(originalPdf, pdfStore.readVerifiedOriginalPdf(preserved.sha256))

            val annotationDoc = pdfStore.createAnnotationDocument(preserved)
            val controller = InkCanvasController()
            controller.loadDocument(annotationDoc)
            assertEquals(2, controller.pageCount)

            controller.addStroke(
                listOf(
                    InkSample(15_000, 20_000, 0L, 500, 0, 0),
                    InkSample(60_000, 45_000, 10_000L, 550, 0, 0),
                ),
            )
            controller.selectPage(1)
            controller.addStroke(
                listOf(
                    InkSample(30_000, 30_000, 15_000L, 500, 0, 0),
                    InkSample(90_000, 80_000, 25_000L, 550, 0, 0),
                ),
            )

            // Export shareable multi-page vector PDF via stream writer (same path as SAF) and reopen from disk
            val exportFile = dir.resolve("exported-share.pdf")
            val writtenBytes = exportFile.outputStream().use { out ->
                SharePdfExporter.writeToStream(controller.toDocument(), out)
            }
            val exported = exportFile.readBytes()
            assertEquals(writtenBytes, exported.size)
            val exportedText = exported.toString(Charsets.US_ASCII)
            assertTrue(exportedText.startsWith("%PDF-1.4\n"))
            assertTrue(exportedText.contains("/Count 2"))
            assertTrue(exportedText.contains("xref\n"))
            assertTrue(exportedText.trimEnd().endsWith("%%EOF"))

            // Stream write failure propagates cleanly without claiming success
            val failingStream = object : java.io.OutputStream() {
                override fun write(b: Int) {
                    throw java.io.IOException("disk full")
                }
            }
            val writeErr = runCatching {
                SharePdfExporter.writeToStream(controller.toDocument(), failingStream)
            }.exceptionOrNull()
            assertTrue(writeErr is java.io.IOException)

            // Original PDF bytes remain completely unmodified after annotation & export
            assertArrayEquals(originalPdf, pdfStore.readVerifiedOriginalPdf(preserved.sha256))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun importsPdfIntoVaultAndReopensOriginalAndAnnotationsAfterRestart() {
        val dir = Files.createTempDirectory("galaxy-pdf-import-restart").toFile()
        try {
            val vaultDir = dir.resolve("vault")
            val pdfDir = dir.resolve("pdfs")
            val rawDir = dir.resolve("raw")
            val originalPdf = (
                "%PDF-1.4\n" +
                    "1 0 obj << /Type /Page >> endobj\n" +
                    "2 0 obj << /Type /Page >> endobj\n" +
                    "3 0 obj << /Type /Page >> endobj\n" +
                    "%%EOF\n"
                ).encodeToByteArray()

            val importer = SamsungNotesImporter(
                LocalVaultRepository(vaultDir),
                PdfAnnotationStore(pdfDir),
                rawDir,
            )
            val report = importer.importPdf("발표자료.pdf", originalPdf)
            assertEquals("pdf", report.sourceFormat)

            // Simulate app restart: reopen repositories fresh from disk
            val reopenedVault = LocalVaultRepository(vaultDir)
            val reopenedPdfStore = PdfAnnotationStore(pdfDir)
            val loaded = reopenedVault.loadNote(report.createdEntityId)
            assertEquals(3, loaded?.inkDocument?.layers?.size)
            assertArrayEquals(originalPdf, reopenedPdfStore.readVerifiedOriginalPdf(report.originalSha256))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun importsSamsungSdocxSafelyRejectsZipSlipAndSearchesKoreanHandwritingText() {
        val dir = Files.createTempDirectory("galaxy-samsung-import").toFile()
        try {
            val repo = LocalVaultRepository(dir.resolve("vault"))
            val pdfStore = PdfAnnotationStore(dir.resolve("pdfs"))
            val importer = SamsungNotesImporter(repo, pdfStore, dir.resolve("raw"))

            // 1. Valid SDOCX ZIP with Korean XML text, PNG image, and proprietary binary entry
            val validSdocx = buildZipBytes(
                mapOf(
                    "note/content.xml" to "<note><title>삼성노트 회의록</title><body>핵심 결정사항: 로컬 퍼스트 전환</body></note>".encodeToByteArray(),
                    "media/diagram.png" to byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47),
                    "proprietary/strokes.bin" to byteArrayOf(1, 2, 3, 4),
                ),
            )
            val report = importer.importSdocx("2026-회의록.sdocx", validSdocx)
            assertEquals("sdocx", report.sourceFormat)
            assertTrue(report.extractedText.contains("로컬 퍼스트 전환"))
            assertEquals(listOf("media/diagram.png"), report.preservedMediaEntries)
            assertEquals(listOf("proprietary/strokes.bin"), report.unsupportedEntries)

            // Imported note is searchable immediately in LocalVaultRepository
            val sdocxHits = repo.searchNotes("로컬 퍼스트")
            assertEquals(1, sdocxHits.size)
            assertEquals(report.createdEntityId, sdocxHits.single().entityId)

            // 2. Malicious Zip-slip entry (`../evil.md`) is strictly rejected
            val maliciousZip = buildZipBytes(
                mapOf("../evil.txt" to "pwned".encodeToByteArray()),
            )
            val zipErr = runCatching { importer.importSdocx("evil.sdocx", maliciousZip) }.exceptionOrNull()
            assertTrue(zipErr is IllegalArgumentException)

            // 3. Korean handwriting recognition text projection on an Ink note is searchable locally
            val controller = InkCanvasController()
            controller.addStroke(
                listOf(
                    InkSample(10_000, 10_000, 0L, 500, 0, 0),
                    InkSample(30_000, 15_000, 5_000L, 500, 0, 0),
                ),
            )
            controller.setPageRecognizedText(0, "손글씨 한국어 검색 검증 키워드")
            val savedInk = repo.saveInkNoteOffline("galaxy/손글씨.ink", "손글씨 메모", controller.toDocument())

            val handwritingHits = repo.searchNotes("한국어 검색 검증")
            assertEquals(listOf(savedInk.summary.entityId), handwritingHits.map { it.entityId })
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun handlesRotatedMixedSizeMultiPagePdfCompositeExportAndBoundedImportLimit() {
        val dir = Files.createTempDirectory("galaxy-pdf-rotated-test").toFile()
        try {
            val pdfStore = PdfAnnotationStore(dir)
            val stream1 = "0 0 1 RG 10 10 m 100 10 l S"
            val stream2 = "1 0 0 RG 20 20 m 200 20 l S"
            val originalPdf = buildString {
                append("%PDF-1.4\n")
                append("1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n")
                append("2 0 obj << /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >> endobj\n")
                append("3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Rotate 90 /Contents 4 0 R >> endobj\n")
                append("4 0 obj << /Length ${stream1.length} >>\nstream\n$stream1\nendstream\nendobj\n")
                append("5 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 792 612] /Rotate 270 /Contents 6 0 R >> endobj\n")
                append("6 0 obj << /Length ${stream2.length} >>\nstream\n$stream2\nendstream\nendobj\n")
                append("%%EOF\n")
            }.encodeToByteArray()

            val preserved = pdfStore.preserveOriginalPdf("mixed-rotated.pdf", originalPdf)
            assertEquals(2, preserved.pageCount)
            assertEquals(595.0, preserved.pageGeometries[0].widthPt, 0.01)
            assertEquals(842.0, preserved.pageGeometries[0].heightPt, 0.01)
            assertEquals(90, preserved.pageGeometries[0].normalizedRotationDeg)
            assertEquals(842.0, preserved.pageGeometries[0].effectiveWidthPt, 0.01)
            assertEquals(792.0, preserved.pageGeometries[1].widthPt, 0.01)
            assertEquals(612.0, preserved.pageGeometries[1].heightPt, 0.01)
            assertEquals(270, preserved.pageGeometries[1].normalizedRotationDeg)

            val doc = pdfStore.createAnnotationDocument(preserved)
            val controller = InkCanvasController()
            controller.loadDocument(doc)
            assertEquals(preserved.sha256, controller.linkedPdfSha256())
            controller.addStroke(
                listOf(
                    InkSample(210_000, 148_500, 0L, 500, 0, 0),
                    InkSample(300_000, 200_000, 5_000L, 500, 0, 0),
                ),
            )
            controller.selectPage(1)
            controller.addStroke(
                listOf(
                    InkSample(100_000, 100_000, 6_000L, 500, 0, 0),
                    InkSample(150_000, 120_000, 10_000L, 500, 0, 0),
                ),
            )

            // Verify rotation coordinate transform maps center consistently
            val (rx90, ry90) = SharePdfExporter.mapCanvasUmToPdfPt(
                210_000,
                148_500,
                controller.canvas.widthUm,
                controller.canvas.heightUm,
                preserved.pageGeometries[0],
            )
            assertEquals(595.0 * 0.5, rx90, 1.0)
            assertEquals(842.0 * 0.5, ry90, 1.0)

            val composite = SharePdfExporter.exportAnnotatedPdf(controller.toDocument(), originalPdf)
            val text = composite.toString(Charsets.US_ASCII)
            assertTrue(text.contains("/MediaBox [0 0 595.00 842.00] /Rotate 90"))
            assertTrue(text.contains("/MediaBox [0 0 792.00 612.00] /Rotate 270"))
            assertTrue(text.contains(stream1))
            assertTrue(text.contains(stream2))
            assertTrue(text.contains("/Count 2"))
            // Preserved original PDF remains byte-identical
            assertArrayEquals(originalPdf, pdfStore.readVerifiedOriginalPdf(preserved.sha256))

            // Bounded stream reader enforces size cap before full allocation
            val oversized = ByteArray(1024) { 0x41 }
            val err = runCatching {
                PdfAnnotationStore.readBoundedStream(oversized.inputStream(), maxBytes = 512)
            }.exceptionOrNull()
            assertTrue(err is IllegalArgumentException)
        } finally {
            dir.deleteRecursively()
        }
    }

    private fun buildZipBytes(entries: Map<String, ByteArray>): ByteArray {
        val out = ByteArrayOutputStream()
        ZipOutputStream(out).use { zos ->
            for ((name, bytes) in entries) {
                zos.putNextEntry(ZipEntry(name))
                zos.write(bytes)
                zos.closeEntry()
            }
        }
        return out.toByteArray()
    }
}
