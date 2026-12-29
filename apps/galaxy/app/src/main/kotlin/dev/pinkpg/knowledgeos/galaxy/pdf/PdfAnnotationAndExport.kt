package dev.pinkpg.knowledgeos.galaxy.pdf

import dev.pinkpg.knowledgeos.galaxy.capture.InkCoordinateMapper
import dev.pinkpg.knowledgeos.galaxy.storage.LocalInkRepository
import dev.pinkpg.knowledgeos.ink.InkDocumentV1
import dev.pinkpg.knowledgeos.ink.InkLayer
import dev.pinkpg.knowledgeos.ink.UuidV7
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.InputStream
import java.util.Locale
import kotlinx.serialization.json.addJsonObject
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

data class PdfPageGeometry(
    val widthPt: Double,
    val heightPt: Double,
    val rotationDeg: Int = 0,
) {
    /** 회전(90°/270°)이 적용된 실제 표시 폭(pt). */
    val effectiveWidthPt: Double
        get() = if (normalizedRotationDeg == 90 || normalizedRotationDeg == 270) heightPt else widthPt

    /** 회전(90°/270°)이 적용된 실제 표시 높이(pt). */
    val effectiveHeightPt: Double
        get() = if (normalizedRotationDeg == 90 || normalizedRotationDeg == 270) widthPt else heightPt

    val normalizedRotationDeg: Int
        get() = ((rotationDeg % 360) + 360) % 360
}

data class PreservedPdfSource(
    val fileName: String,
    val sha256: String,
    val pageCount: Int,
    val storedFile: File,
    val pageGeometries: List<PdfPageGeometry> = emptyList(),
)

/**
 * PDF 원본 바이트를 변형 없이 보존하면서 별도 `InkDocumentV1` 주석 오버레이와 연결합니다.
 */
class PdfAnnotationStore(private val rootDir: File) {
    private val pdfDir: File get() = File(rootDir, "pdfs")

    fun preserveOriginalPdf(fileName: String, pdfBytes: ByteArray): PreservedPdfSource {
        require(pdfBytes.size <= MAX_PDF_BYTES) {
            "PDF file exceeds maximum import size (${MAX_PDF_BYTES / (1024 * 1024)} MiB)"
        }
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
        val geometries = inspectPdfPages(pdfBytes)
        return PreservedPdfSource(
            fileName = fileName,
            sha256 = sha,
            pageCount = geometries.size,
            storedFile = target,
            pageGeometries = geometries,
        )
    }

    fun resolvePreservedPdfFile(sha256: String): File? {
        val hex = sha256.removePrefix("sha256:")
        if (hex.length != 64 || !hex.all { it in '0'..'9' || it in 'a'..'f' }) return null
        val file = File(pdfDir, "$hex.pdf")
        return file.takeIf { it.isFile }
    }

    fun readVerifiedOriginalPdf(sha256: String): ByteArray {
        val file = resolvePreservedPdfFile(sha256)
            ?: throw IllegalStateException("Preserved PDF not found for $sha256")
        val bytes = file.readBytes()
        check(LocalInkRepository.sha256Prefixed(bytes) == sha256) {
            "Preserved PDF digest mismatch for $sha256"
        }
        return bytes
    }

    fun createAnnotationDocument(source: PreservedPdfSource): InkDocumentV1 {
        val geometries = source.pageGeometries.ifEmpty {
            List(source.pageCount.coerceAtLeast(1)) { DEFAULT_PAGE_GEOMETRY }
        }
        val layers = geometries.indices.map { idx ->
            InkLayer(
                id = UuidV7.generate(),
                name = "page-${idx + 1}",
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
                        put("page_count", geometries.size)
                        put(
                            "page_geometries",
                            buildJsonArray {
                                for (g in geometries) {
                                    addJsonObject {
                                        put("width_pt", g.widthPt)
                                        put("height_pt", g.heightPt)
                                        put("rotation_deg", g.normalizedRotationDeg)
                                    }
                                }
                            },
                        )
                    },
                )
            },
        )
    }

    companion object {
        const val MAX_PDF_BYTES: Int = 32 * 1024 * 1024
        val DEFAULT_PAGE_GEOMETRY = PdfPageGeometry(widthPt = 595.28, heightPt = 841.89, rotationDeg = 0)

        fun isValidPdfHeader(bytes: ByteArray): Boolean =
            bytes.size >= 5 &&
                bytes[0] == '%'.code.toByte() &&
                bytes[1] == 'P'.code.toByte() &&
                bytes[2] == 'D'.code.toByte() &&
                bytes[3] == 'F'.code.toByte() &&
                bytes[4] == '-'.code.toByte()

        /** 제한 크기(`maxBytes`)를 초과하는 입력 스트림을 전체 적재 전에 즉시 차단합니다. */
        fun readBoundedStream(input: InputStream, maxBytes: Int = MAX_PDF_BYTES): ByteArray {
            val out = ByteArrayOutputStream()
            val buf = ByteArray(16 * 1024)
            var total = 0
            while (true) {
                val read = input.read(buf)
                if (read <= 0) break
                total += read
                require(total <= maxBytes) {
                    "파일 크기가 최대 허용 한도(${maxBytes / (1024 * 1024)} MiB)를 초과했습니다."
                }
                out.write(buf, 0, read)
            }
            return out.toByteArray()
        }

        /**
         * PDF 객체 사전에서 개별 `/Type /Page` 엔트리(단 `/Type /Pages` 제외)와
         * `/MediaBox`·`/CropBox`·`/Rotate` 및 부모 `/Pages` 상속 값을 추출합니다.
         */
        fun inspectPdfPages(bytes: ByteArray): List<PdfPageGeometry> {
            val text = bytes.toString(Charsets.ISO_8859_1)
            val objRegex = Regex("""(\d+)\s+\d+\s+obj\b(.*?)endobj""", setOf(RegexOption.DOT_MATCHES_ALL))
            val mediaBoxRegex = Regex("""/(?:CropBox|MediaBox)\s*\[\s*([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s*]""")
            val rotateRegex = Regex("""/Rotate\s+(-?\d+)""")
            val pageTypeRegex = Regex("""/Type\s*/Page(?![A-Za-z])""")
            val pagesTypeRegex = Regex("""/Type\s*/Pages(?![A-Za-z])""")
            val countRegex = Regex("""/Count\s+(\d+)""")

            var inheritedBox: Pair<Double, Double>? = null
            var inheritedRotate = 0
            var declaredCount = 0
            val foundPages = mutableListOf<PdfPageGeometry>()

            for (match in objRegex.findAll(text)) {
                val body = match.groupValues[2]
                if (pagesTypeRegex.containsMatchIn(body)) {
                    mediaBoxRegex.find(body)?.let { box ->
                        val w = (box.groupValues[3].toDouble() - box.groupValues[1].toDouble()).let { kotlin.math.abs(it) }
                        val h = (box.groupValues[4].toDouble() - box.groupValues[2].toDouble()).let { kotlin.math.abs(it) }
                        if (w > 1.0 && h > 1.0) inheritedBox = w to h
                    }
                    rotateRegex.find(body)?.groupValues?.get(1)?.toIntOrNull()?.let { inheritedRotate = it }
                    countRegex.find(body)?.groupValues?.get(1)?.toIntOrNull()?.let { c ->
                        if (c > declaredCount) declaredCount = c
                    }
                } else if (pageTypeRegex.containsMatchIn(body)) {
                    val box = mediaBoxRegex.find(body)?.let { m ->
                        val w = kotlin.math.abs(m.groupValues[3].toDouble() - m.groupValues[1].toDouble())
                        val h = kotlin.math.abs(m.groupValues[4].toDouble() - m.groupValues[2].toDouble())
                        if (w > 1.0 && h > 1.0) w to h else null
                    } ?: inheritedBox ?: (DEFAULT_PAGE_GEOMETRY.widthPt to DEFAULT_PAGE_GEOMETRY.heightPt)
                    val rot = rotateRegex.find(body)?.groupValues?.get(1)?.toIntOrNull() ?: inheritedRotate
                    foundPages.add(PdfPageGeometry(widthPt = box.first, heightPt = box.second, rotationDeg = rot))
                }
            }

            if (foundPages.isNotEmpty()) return foundPages
            val fallbackCount = declaredCount.coerceAtLeast(1)
            val fallbackBox = inheritedBox ?: (DEFAULT_PAGE_GEOMETRY.widthPt to DEFAULT_PAGE_GEOMETRY.heightPt)
            return List(fallbackCount) {
                PdfPageGeometry(fallbackBox.first, fallbackBox.second, inheritedRotate)
            }
        }

        fun estimatePdfPageCount(bytes: ByteArray): Int = inspectPdfPages(bytes).size
    }
}

/**
 * 다중 페이지 `InkDocumentV1` 필기 노트를 공유 가능한 표준 벡터 PDF 1.4 바이트로 내보냅니다.
 * 연결된 원본 PDF가 있을 때는 원본 바이트를 변형하지 않고 각 페이지의 크기·회전과 원본 스트림 위에
 * 필기 주석 레이어를 합성해 내보냅니다.
 */
object SharePdfExporter {
    private const val UM_PER_PT = 25_400.0 / 72.0

    fun writeToStream(document: InkDocumentV1, output: java.io.OutputStream): Int {
        val bytes = exportVectorPdf(document)
        output.write(bytes)
        output.flush()
        return bytes.size
    }

    fun writeAnnotatedToStream(
        document: InkDocumentV1,
        originalPdfBytes: ByteArray?,
        output: java.io.OutputStream,
    ): Int {
        val bytes = exportAnnotatedPdf(document, originalPdfBytes)
        output.write(bytes)
        output.flush()
        return bytes.size
    }

    fun exportVectorPdf(document: InkDocumentV1): ByteArray =
        exportAnnotatedPdf(document, originalPdfBytes = null)

    fun exportAnnotatedPdf(document: InkDocumentV1, originalPdfBytes: ByteArray?): ByteArray {
        val pages = document.layers.ifEmpty {
            listOf(InkLayer(UuidV7.generate(), "page-1", visible = true, locked = false, strokes = emptyList()))
        }
        val geometriesFromExt = extractExtensionGeometries(document)
        val sourcePages = if (originalPdfBytes != null && PdfAnnotationStore.isValidPdfHeader(originalPdfBytes)) {
            extractSourcePageContents(originalPdfBytes)
        } else {
            emptyList()
        }

        val defaultW = document.canvas.widthUm / UM_PER_PT
        val defaultH = document.canvas.heightUm / UM_PER_PT

        val objects = mutableListOf<String>()
        val pageObjIds = mutableListOf<Int>()

        // Obj 1: Catalog, Obj 2: Pages
        objects.add("")
        objects.add("")

        for ((idx, page) in pages.withIndex()) {
            val sourcePage = sourcePages.getOrNull(idx)
            val geom = sourcePage?.geometry
                ?: geometriesFromExt.getOrNull(idx)
                ?: PdfPageGeometry(defaultW, defaultH, 0)

            val pageObjId = objects.size + 1
            val contentObjId = objects.size + 2
            pageObjIds.add(pageObjId)

            val combinedStream = buildString {
                if (!sourcePage?.rawContentStream.isNullOrBlank()) {
                    append("q\n")
                    append(sourcePage!!.rawContentStream.trim())
                    append("\nQ\n")
                }
                append(buildAnnotationOverlayStream(page, document.canvas.widthUm, document.canvas.heightUm, geom))
            }
            val streamBytes = combinedStream.encodeToByteArray()
            val rotateEntry = if (geom.normalizedRotationDeg != 0) " /Rotate ${geom.normalizedRotationDeg}" else ""

            objects.add(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${fmt(geom.widthPt)} ${fmt(geom.heightPt)}]$rotateEntry /Contents $contentObjId 0 R >>",
            )
            objects.add(
                "<< /Length ${streamBytes.size} >>\nstream\n$combinedStream\nendstream",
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

    /**
     * 정규화된 캔버스 좌표 `(xUm, yUm)`을 페이지 크기 및 `/Rotate`(0/90/180/270)에 맞춰
     * PDF MediaBox 좌표계 `(xPt, yPt)`로 정확히 사상합니다.
     */
    fun mapCanvasUmToPdfPt(
        xUm: Int,
        yUm: Int,
        canvasWidthUm: Int,
        canvasHeightUm: Int,
        geometry: PdfPageGeometry,
    ): Pair<Double, Double> {
        val u = (xUm.toDouble() / canvasWidthUm.coerceAtLeast(1).toDouble()).coerceIn(0.0, 1.0)
        val v = (yUm.toDouble() / canvasHeightUm.coerceAtLeast(1).toDouble()).coerceIn(0.0, 1.0)
        val w = geometry.widthPt
        val h = geometry.heightPt
        return when (geometry.normalizedRotationDeg) {
            90 -> (v * w) to (u * h)
            180 -> ((1.0 - u) * w) to (v * h)
            270 -> ((1.0 - v) * w) to ((1.0 - u) * h)
            else -> (u * w) to ((1.0 - v) * h)
        }
    }

    private fun buildAnnotationOverlayStream(
        layer: InkLayer,
        canvasWidthUm: Int,
        canvasHeightUm: Int,
        geometry: PdfPageGeometry,
    ): String = buildString {
        append("q\n1 J 1 j\n")
        for (stroke in layer.strokes) {
            if (stroke.samples.isEmpty()) continue
            val (r, g, b) = parseRgbaHex(stroke.brush.color)
            val lineWidthPt = (stroke.brush.sizeUm / UM_PER_PT).coerceAtLeast(0.5)
            append("${fmt(r)} ${fmt(g)} ${fmt(b)} RG\n")
            append("${fmt(lineWidthPt)} w\n")
            val first = stroke.samples.first()
            val (x0, y0) = mapCanvasUmToPdfPt(first.xUm, first.yUm, canvasWidthUm, canvasHeightUm, geometry)
            append("${fmt(x0)} ${fmt(y0)} m\n")
            if (stroke.samples.size == 1) {
                append("${fmt(x0 + 0.1)} ${fmt(y0)} l\n")
            } else {
                for (sample in stroke.samples.drop(1)) {
                    val (x, y) = mapCanvasUmToPdfPt(sample.xUm, sample.yUm, canvasWidthUm, canvasHeightUm, geometry)
                    append("${fmt(x)} ${fmt(y)} l\n")
                }
            }
            append("S\n")
        }
        append("Q\n")
    }

    private data class ExtractedSourcePage(
        val geometry: PdfPageGeometry,
        val rawContentStream: String?,
    )

    private fun extractSourcePageContents(pdfBytes: ByteArray): List<ExtractedSourcePage> {
        val text = pdfBytes.toString(Charsets.ISO_8859_1)
        val objRegex = Regex("""(\d+)\s+\d+\s+obj\b(.*?)endobj""", setOf(RegexOption.DOT_MATCHES_ALL))
        val streamRegex = Regex("""stream\r?\n(.*?)\r?\n?endstream""", setOf(RegexOption.DOT_MATCHES_ALL))
        val contentsRefRegex = Regex("""/Contents\s+(\d+)\s+\d+\s+R""")
        val pageTypeRegex = Regex("""/Type\s*/Page(?![A-Za-z])""")

        val objectBodies = mutableMapOf<Int, String>()
        for (m in objRegex.findAll(text)) {
            val id = m.groupValues[1].toIntOrNull() ?: continue
            objectBodies[id] = m.groupValues[2]
        }

        val geometries = PdfAnnotationStore.inspectPdfPages(pdfBytes)
        val pageBodies = objRegex.findAll(text)
            .map { it.groupValues[2] }
            .filter { pageTypeRegex.containsMatchIn(it) }
            .toList()

        return geometries.mapIndexed { idx, geom ->
            val body = pageBodies.getOrNull(idx)
            val contentObjId = body?.let { contentsRefRegex.find(it)?.groupValues?.get(1)?.toIntOrNull() }
            val contentObjBody = contentObjId?.let { objectBodies[it] }
            val rawStream = if (contentObjBody != null && !contentObjBody.contains("/Filter")) {
                streamRegex.find(contentObjBody)?.groupValues?.get(1)
            } else {
                null
            }
            ExtractedSourcePage(geometry = geom, rawContentStream = rawStream)
        }
    }

    private fun extractExtensionGeometries(document: InkDocumentV1): List<PdfPageGeometry> {
        val arr = document.extensions["com.knowledgeos.pdf_source"]
            ?.jsonObject
            ?.get("page_geometries")
            ?.jsonArray
            ?: return emptyList()
        return arr.mapNotNull { el ->
            val obj = el.jsonObject
            val w = obj["width_pt"]?.jsonPrimitive?.doubleOrNull ?: return@mapNotNull null
            val h = obj["height_pt"]?.jsonPrimitive?.doubleOrNull ?: return@mapNotNull null
            val rot = obj["rotation_deg"]?.jsonPrimitive?.intOrNull ?: 0
            PdfPageGeometry(widthPt = w, heightPt = h, rotationDeg = rot)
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
