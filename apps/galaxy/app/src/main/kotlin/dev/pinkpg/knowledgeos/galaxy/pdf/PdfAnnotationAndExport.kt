package dev.pinkpg.knowledgeos.galaxy.pdf

import dev.pinkpg.knowledgeos.galaxy.capture.InkCoordinateMapper
import dev.pinkpg.knowledgeos.galaxy.storage.LocalInkRepository
import dev.pinkpg.knowledgeos.ink.InkDocumentV1
import dev.pinkpg.knowledgeos.ink.InkLayer
import dev.pinkpg.knowledgeos.ink.UuidV7
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.util.Locale
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

data class PreservedPdfSource(
    val fileName: String,
    val sha256: String,
    val pageCount: Int,
    val storedFile: File,
)

/**
 * PDF 원본 바이트를 변형 없이 보존하면서 별도 `InkDocumentV1` 주석 오버레이와 연결합니다.
 */
class PdfAnnotationStore(private val rootDir: File) {
    private val pdfDir: File get() = File(rootDir, "pdfs")

    fun preserveOriginalPdf(fileName: String, pdfBytes: ByteArray): PreservedPdfSource {
        require(isValidPdfHeader(pdfBytes)) { "Invalid PDF header: expected %PDF-" }
        pdfDir.mkdirs()
        val sha = LocalInkRepository.sha256Prefixed(pdfBytes)
        val hex = sha.removePrefix("sha256:")
        val target = File(pdfDir, "$hex.pdf")
        if (!target.isFile) {
            val tmp = File(pdfDir, ".$hex.${System.nanoTime()}.tmp")
            try {
                FileOutputStream(tmp).use { fos ->
                    fos.write(pdfBytes)
                    fos.flush()
                    fos.fd.sync()
                }
                if (!tmp.renameTo(target)) {
                    check(target.isFile) { "Failed to store preserved PDF $hex" }
                    tmp.delete()
                }
            } catch (t: Throwable) {
                tmp.delete()
                throw t
            }
        }
        val pages = estimatePdfPageCount(pdfBytes)
        return PreservedPdfSource(
            fileName = fileName,
            sha256 = sha,
            pageCount = pages,
            storedFile = target,
        )
    }

    fun readVerifiedOriginalPdf(sha256: String): ByteArray {
        val hex = sha256.removePrefix("sha256:")
        require(hex.length == 64 && hex.all { it in '0'..'9' || it in 'a'..'f' }) {
            "Invalid sha256 digest"
        }
        val file = File(pdfDir, "$hex.pdf")
        check(file.isFile) { "Preserved PDF not found for $sha256" }
        val bytes = file.readBytes()
        check(LocalInkRepository.sha256Prefixed(bytes) == sha256) {
            "Preserved PDF digest mismatch for $sha256"
        }
        return bytes
    }

    fun createAnnotationDocument(source: PreservedPdfSource): InkDocumentV1 {
        val layers = (1..source.pageCount).map { idx ->
            InkLayer(
                id = UuidV7.generate(),
                name = "page-$idx",
                visible = true,
                locked = false,
                strokes = emptyList(),
            )
        }
        return InkDocumentV1(
            id = UuidV7.generate(),
            canvas = InkCoordinateMapper.DEFAULT_CANVAS,
            durationUs = 0L,
            layers = layers,
            extensions = buildJsonObject {
                put(
                    "com.knowledgeos.pdf_source",
                    buildJsonObject {
                        put("file_name", source.fileName)
                        put("sha256", source.sha256)
                        put("page_count", source.pageCount)
                    },
                )
            },
        )
    }

    companion object {
        fun isValidPdfHeader(bytes: ByteArray): Boolean =
            bytes.size >= 5 &&
                bytes[0] == '%'.code.toByte() &&
                bytes[1] == 'P'.code.toByte() &&
                bytes[2] == 'D'.code.toByte() &&
                bytes[3] == 'F'.code.toByte() &&
                bytes[4] == '-'.code.toByte()

        fun estimatePdfPageCount(bytes: ByteArray): Int {
            val text = bytes.toString(Charsets.ISO_8859_1)
            val matches = Regex("/Type\\s*/Page\\b").findAll(text).count()
            return matches.coerceAtLeast(1)
        }
    }
}

/**
 * 다중 페이지 `InkDocumentV1` 필기 노트를 공유 가능한 표준 벡터 PDF 1.4 바이트로 내보냅니다.
 * 외부 네이티브 라이브러리나 Android 런타임 없이 순수 JVM과 기기에서 동일하게 동작합니다.
 */
object SharePdfExporter {
    private const val UM_PER_PT = 25_400.0 / 72.0

    fun writeToStream(document: InkDocumentV1, output: java.io.OutputStream): Int {
        val bytes = exportVectorPdf(document)
        output.write(bytes)
        output.flush()
        return bytes.size
    }

    fun exportVectorPdf(document: InkDocumentV1): ByteArray {
        val pages = document.layers.ifEmpty {
            listOf(InkLayer(UuidV7.generate(), "page-1", visible = true, locked = false, strokes = emptyList()))
        }
        val widthPt = document.canvas.widthUm / UM_PER_PT
        val heightPt = document.canvas.heightUm / UM_PER_PT

        val objects = mutableListOf<String>()
        // Obj 1: Catalog, Obj 2: Pages
        val pageObjIds = mutableListOf<Int>()
        val contentObjIds = mutableListOf<Int>()

        // Reserve indices 1 (Catalog) and 2 (Pages)
        objects.add("")
        objects.add("")

        for (page in pages) {
            val pageObjId = objects.size + 1
            val contentObjId = objects.size + 2
            pageObjIds.add(pageObjId)
            contentObjIds.add(contentObjId)

            val stream = buildPageStream(page, heightPt)
            val streamBytes = stream.encodeToByteArray()

            objects.add(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${fmt(widthPt)} ${fmt(heightPt)}] /Contents $contentObjId 0 R >>",
            )
            objects.add(
                "<< /Length ${streamBytes.size} >>\nstream\n$stream\nendstream",
            )
        }

        objects[0] = "<< /Type /Catalog /Pages 2 0 R >>"
        val kids = pageObjIds.joinToString(" ") { "$it 0 R" }
        objects[1] = "<< /Type /Pages /Kids [$kids] /Count ${pageObjIds.size} >>"

        val out = ByteArrayOutputStream()
        fun writeAscii(s: String) = out.write(s.toByteArray(Charsets.US_ASCII))

        writeAscii("%PDF-1.4\n")
        val offsets = mutableListOf<Int>()
        for ((index, body) in objects.withIndex()) {
            offsets.add(out.size())
            writeAscii("${index + 1} 0 obj\n")
            out.write(body.toByteArray(Charsets.US_ASCII))
            writeAscii("\nendobj\n")
        }

        val xrefOffset = out.size()
        writeAscii("xref\n0 ${objects.size + 1}\n")
        writeAscii("0000000000 65535 f \n")
        for (offset in offsets) {
            writeAscii(String.format(Locale.US, "%010d 00000 n \n", offset))
        }
        writeAscii("trailer\n<< /Size ${objects.size + 1} /Root 1 0 R >>\n")
        writeAscii("startxref\n$xrefOffset\n%%EOF\n")
        return out.toByteArray()
    }

    private fun buildPageStream(layer: InkLayer, heightPt: Double): String = buildString {
        append("1 J 1 j\n") // round line cap & join
        for (stroke in layer.strokes) {
            if (stroke.samples.isEmpty()) continue
            val (r, g, b) = parseRgbaHex(stroke.brush.color)
            val lineWidthPt = (stroke.brush.sizeUm / UM_PER_PT).coerceAtLeast(0.5)
            append("${fmt(r)} ${fmt(g)} ${fmt(b)} RG\n")
            append("${fmt(lineWidthPt)} w\n")
            val first = stroke.samples.first()
            val x0 = first.xUm / UM_PER_PT
            val y0 = heightPt - (first.yUm / UM_PER_PT)
            append("${fmt(x0)} ${fmt(y0)} m\n")
            if (stroke.samples.size == 1) {
                append("${fmt(x0 + 0.1)} ${fmt(y0)} l\n")
            } else {
                for (sample in stroke.samples.drop(1)) {
                    val x = sample.xUm / UM_PER_PT
                    val y = heightPt - (sample.yUm / UM_PER_PT)
                    append("${fmt(x)} ${fmt(y)} l\n")
                }
            }
            append("S\n")
        }
    }

    private fun parseRgbaHex(hex: String): Triple<Double, Double, Double> {
        val clean = hex.removePrefix("#")
        if (clean.length < 6) return Triple(0.12, 0.16, 0.22)
        val r = clean.substring(0, 2).toIntOrNull(16) ?: 31
        val g = clean.substring(2, 4).toIntOrNull(16) ?: 41
        val b = clean.substring(4, 6).toIntOrNull(16) ?: 55
        return Triple(r / 255.0, g / 255.0, b / 255.0)
    }

    private fun fmt(v: Double): String = String.format(Locale.US, "%.2f", v)
}
