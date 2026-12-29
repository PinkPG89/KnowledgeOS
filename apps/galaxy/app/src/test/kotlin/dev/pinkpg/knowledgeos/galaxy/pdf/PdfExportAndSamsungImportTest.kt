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
            // Build a valid PDF with /FlateDecode stream, /Resources, /Contents array, CropBox, and Rotate 90/270
            val flatePayload = "FAKE_FLATE_BINARY_BYTES_\u00E9\u00F1"
            val stream2 = "1 0 0 RG 20 20 m 200 20 l S"
            val objects = listOf(
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 842] /CropBox [0 0 595 842] /Rotate 90 /Resources << /Font << /F1 7 0 R >> >> /Contents [4 0 R 5 0 R] >>",
                "<< /Filter /FlateDecode /Length ${flatePayload.length} >>\nstream\n$flatePayload\nendstream",
                "<< /Length 0 >>\nstream\n\nendstream",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 792 612] /Rotate 270 /Contents 8 0 R >>",
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
                "<< /Length ${stream2.length} >>\nstream\n$stream2\nendstream",
            )
            val pdfOut = ByteArrayOutputStream()
            pdfOut.write("%PDF-1.4\n".toByteArray(Charsets.ISO_8859_1))
            val offsets = mutableListOf<Int>()
            for ((i, body) in objects.withIndex()) {
                offsets.add(pdfOut.size())
                pdfOut.write("${i + 1} 0 obj\n$body\nendobj\n".toByteArray(Charsets.ISO_8859_1))
            }
            val xrefPos = pdfOut.size()
            pdfOut.write("xref\n0 ${objects.size + 1}\n0000000000 65535 f \n".toByteArray(Charsets.ISO_8859_1))
            for (off in offsets) {
                pdfOut.write(String.format(java.util.Locale.US, "%010d 00000 n \n", off).toByteArray(Charsets.ISO_8859_1))
            }
            pdfOut.write("trailer\n<< /Size ${objects.size + 1} /Root 1 0 R >>\nstartxref\n$xrefPos\n%%EOF\n".toByteArray(Charsets.ISO_8859_1))
            val originalPdf = pdfOut.toByteArray()

            val preserved = pdfStore.preserveOriginalPdf("mixed-rotated.pdf", originalPdf)
            assertEquals(2, preserved.pageCount)
            // CropBox preferred over MediaBox on page 1
            assertEquals(595.0, preserved.pageGeometries[0].widthPt, 0.01)
            assertEquals(842.0, preserved.pageGeometries[0].heightPt, 0.01)
            assertEquals(90, preserved.pageGeometries[0].normalizedRotationDeg)
            assertEquals(792.0, preserved.pageGeometries[1].widthPt, 0.01)
            assertEquals(612.0, preserved.pageGeometries[1].heightPt, 0.01)
            assertEquals(270, preserved.pageGeometries[1].normalizedRotationDeg)

            val doc = pdfStore.createAnnotationDocument(preserved)
            val controller = InkCanvasController()
            controller.loadDocument(doc)
            assertEquals(preserved.sha256, controller.linkedPdfSha256())
            controller.addStroke(
                listOf(
                    InkSample(84_000, 29_700, 0L, 500, 0, 0),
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

            // Verify asymmetric corner (u=0.2, v=0.1) rotation transforms across 0/90/180/270 deg
            val g0 = PdfPageGeometry(500.0, 800.0, 0)
            val (x0, y0) = SharePdfExporter.mapCanvasUmToPdfPt(84_000, 29_700, 420_000, 297_000, g0)
            assertEquals(100.0, x0, 0.5)
            assertEquals(720.0, y0, 0.5)
            val g90 = PdfPageGeometry(500.0, 800.0, 90)
            val (x90, y90) = SharePdfExporter.mapCanvasUmToPdfPt(84_000, 29_700, 420_000, 297_000, g90)
            assertEquals(50.0, x90, 0.5)
            assertEquals(160.0, y90, 0.5)
            val g180 = PdfPageGeometry(500.0, 800.0, 180)
            val (x180, y180) = SharePdfExporter.mapCanvasUmToPdfPt(84_000, 29_700, 420_000, 297_000, g180)
            assertEquals(400.0, x180, 0.5)
            assertEquals(80.0, y180, 0.5)
            val g270 = PdfPageGeometry(500.0, 800.0, 270)
            val (x270, y270) = SharePdfExporter.mapCanvasUmToPdfPt(84_000, 29_700, 420_000, 297_000, g270)
            assertEquals(450.0, x270, 0.5)
            assertEquals(640.0, y270, 0.5)

            // Incremental update preserves original bytes verbatim (including /FlateDecode & /Resources)
            val composite = SharePdfExporter.exportAnnotatedPdf(controller.toDocument(), originalPdf)
            assertArrayEquals(originalPdf, composite.copyOfRange(0, originalPdf.size))
            val text = composite.toString(Charsets.ISO_8859_1)
            assertTrue(text.contains("/Filter /FlateDecode"))
            assertTrue(text.contains("/Resources << /Font << /F1 7 0 R >> >>"))
            assertTrue(text.contains("/Contents [4 0 R 5 0 R 9 0 R ]"))
            assertTrue(text.contains("/Contents [8 0 R 10 0 R]"))
            assertTrue(text.contains("/Prev $xrefPos"))
            // Preserved original PDF remains byte-identical on disk
            assertArrayEquals(originalPdf, pdfStore.readVerifiedOriginalPdf(preserved.sha256))

            // Bounded stream reader enforces size cap before full allocation with readable byte unit
            val oversized = ByteArray(1024) { 0x41 }
            val err = runCatching {
                PdfAnnotationStore.readBoundedStream(oversized.inputStream(), maxBytes = 512)
            }.exceptionOrNull()
            assertTrue(err is IllegalArgumentException)
            assertTrue(err!!.message!!.contains("512 bytes"))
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
