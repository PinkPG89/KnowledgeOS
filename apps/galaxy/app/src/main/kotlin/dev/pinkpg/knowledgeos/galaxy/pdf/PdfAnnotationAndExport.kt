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
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.addJsonObject
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.put
import kotlin.math.abs

data class PdfPageGeometry(
    val widthPt: Double,
    val heightPt: Double,
    val rotationDeg: Int = 0,
) {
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
            "PDF file exceeds maximum import size (${formatByteLimit(MAX_PDF_BYTES)})"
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

    internal data class ParsedPdfPage(
        val objId: Int,
        val body: String,
        val geometry: PdfPageGeometry,
    )

    internal data class ParsedPdfStructure(
        val pages: List<ParsedPdfPage>,
        val maxObjId: Int,
        val rootRef: String?,
        val prevStartXref: Int?,
    )

    companion object {
        const val MAX_PDF_BYTES: Int = 32 * 1024 * 1024
        val DEFAULT_PAGE_GEOMETRY = PdfPageGeometry(widthPt = 595.28, heightPt = 841.89, rotationDeg = 0)

        private val OBJ_REGEX = Regex("""(\d+)\s+\d+\s+obj\b(.*?)endobj""", setOf(RegexOption.DOT_MATCHES_ALL))
        private val CROP_BOX_REGEX = Regex("""/CropBox\s*\[\s*([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s*]""")
        private val MEDIA_BOX_REGEX = Regex("""/MediaBox\s*\[\s*([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s*]""")
        private val ROTATE_REGEX = Regex("""/Rotate\s+(-?\d+)""")
        private val PAGE_TYPE_REGEX = Regex("""/Type\s*/Page(?![A-Za-z])""")
        private val PAGES_TYPE_REGEX = Regex("""/Type\s*/Pages(?![A-Za-z])""")
        private val CATALOG_TYPE_REGEX = Regex("""/Type\s*/Catalog(?![A-Za-z])""")
        private val PAGES_REF_REGEX = Regex("""/Pages\s+(\d+)\s+\d+\s+R""")
        private val KIDS_REGEX = Regex("""/Kids\s*\[(.*?)]""", setOf(RegexOption.DOT_MATCHES_ALL))
        private val REF_REGEX = Regex("""(\d+)\s+\d+\s+R""")
        private val COUNT_REGEX = Regex("""/Count\s+(\d+)""")
        private val ROOT_TRAILER_REGEX = Regex("""/Root\s+(\d+\s+\d+\s+R)""")
        private val STARTXREF_REGEX = Regex("""startxref\s+(\d+)""")

        fun isValidPdfHeader(bytes: ByteArray): Boolean =
            bytes.size >= 5 &&
                bytes[0] == '%'.code.toByte() &&
                bytes[1] == 'P'.code.toByte() &&
                bytes[2] == 'D'.code.toByte() &&
                bytes[3] == 'F'.code.toByte() &&
                bytes[4] == '-'.code.toByte()

        private fun formatByteLimit(maxBytes: Int): String = when {
            maxBytes >= 1024 * 1024 -> "${maxBytes / (1024 * 1024)} MiB"
            maxBytes >= 1024 -> "${maxBytes / 1024} KiB"
            else -> "$maxBytes bytes"
        }

        /** 제한 크기(`maxBytes`)를 초과하는 입력 스트림을 전체 적재 전에 즉시 차단합니다. */
        fun readBoundedStream(input: InputStream, maxBytes: Int = MAX_PDF_BYTES): ByteArray {
            require(maxBytes >= 0) { "maxBytes must be non-negative" }
            val out = ByteArrayOutputStream()
            val buf = ByteArray(16 * 1024)
            var total = 0
            while (true) {
                val read = input.read(buf)
                if (read <= 0) break
                require(read <= maxBytes - total) {
                    "파일 크기가 최대 허용 한도(${formatByteLimit(maxBytes)})를 초과했습니다."
                }
                total += read
                out.write(buf, 0, read)
            }
            return out.toByteArray()
        }

        /**
         * PDF 객체 맵을 구축한 뒤 `/Catalog -> /Pages -> /Kids` 트리를 순회하여
         * 페이지 순서·증분 업데이트 중복 제거·`/CropBox` 우선·`/MediaBox` 및 `/Rotate` 상속을 처리합니다.
         */
        fun inspectPdfPages(bytes: ByteArray): List<PdfPageGeometry> =
            parsePdfStructure(bytes).pages.map { it.geometry }

        internal fun parsePdfStructure(bytes: ByteArray): ParsedPdfStructure {
            val text = bytes.toString(Charsets.ISO_8859_1)
            val objectMap = linkedMapOf<Int, String>()
            var maxObjId = 0
            for (match in OBJ_REGEX.findAll(text)) {
                val id = match.groupValues[1].toIntOrNull() ?: continue
                if (id > maxObjId) maxObjId = id
                // Later occurrences in incremental updates supersede earlier revisions of the same object ID.
                objectMap[id] = match.groupValues[2]
            }

            val rootRef = ROOT_TRAILER_REGEX.findAll(text).lastOrNull()?.groupValues?.get(1)
            val prevStartXref = STARTXREF_REGEX.findAll(text).lastOrNull()?.groupValues?.get(1)?.toIntOrNull()
            val rootObjId = rootRef?.let { REF_REGEX.find(it)?.groupValues?.get(1)?.toIntOrNull() }
                ?: objectMap.entries.firstOrNull { (_, body) -> CATALOG_TYPE_REGEX.containsMatchIn(body) }?.key
            val pagesRootId = rootObjId?.let { id ->
                objectMap[id]?.let { PAGES_REF_REGEX.find(it)?.groupValues?.get(1)?.toIntOrNull() }
            } ?: objectMap.entries.firstOrNull { (_, body) -> PAGES_TYPE_REGEX.containsMatchIn(body) }?.key

            val orderedPages = mutableListOf<ParsedPdfPage>()
            if (pagesRootId != null) {
                val visited = hashSetOf<Int>()
                collectPagesFromTree(
                    nodeId = pagesRootId,
                    objectMap = objectMap,
                    inheritedBox = null,
                    inheritedRotate = 0,
                    visited = visited,
                    out = orderedPages,
                )
            }

            if (orderedPages.isEmpty()) {
                for ((id, body) in objectMap) {
                    if (PAGE_TYPE_REGEX.containsMatchIn(body) && !PAGES_TYPE_REGEX.containsMatchIn(body)) {
                        val box = extractBox(body) ?: (DEFAULT_PAGE_GEOMETRY.widthPt to DEFAULT_PAGE_GEOMETRY.heightPt)
                        val rot = ROTATE_REGEX.find(body)?.groupValues?.get(1)?.toIntOrNull() ?: 0
                        orderedPages.add(
                            ParsedPdfPage(id, body, PdfPageGeometry(box.first, box.second, rot)),
                        )
                    }
                }
            }

            if (orderedPages.isEmpty()) {
                val declaredCount = objectMap.values
                    .filter { PAGES_TYPE_REGEX.containsMatchIn(it) }
                    .mapNotNull { COUNT_REGEX.find(it)?.groupValues?.get(1)?.toIntOrNull() }
                    .maxOrNull()
                    ?.coerceAtLeast(1) ?: 1
                for (i in 0 until declaredCount) {
                    orderedPages.add(ParsedPdfPage(0, "", DEFAULT_PAGE_GEOMETRY))
                }
            }

            return ParsedPdfStructure(
                pages = orderedPages,
                maxObjId = maxObjId,
                rootRef = rootRef ?: rootObjId?.let { "$it 0 R" },
                prevStartXref = prevStartXref,
            )
        }

        private fun collectPagesFromTree(
            nodeId: Int,
            objectMap: Map<Int, String>,
            inheritedBox: Pair<Double, Double>?,
            inheritedRotate: Int,
            visited: MutableSet<Int>,
            out: MutableList<ParsedPdfPage>,
        ) {
            if (!visited.add(nodeId)) return
            val body = objectMap[nodeId] ?: return
            val effectiveBox = extractBox(body) ?: inheritedBox
            val effectiveRotate = ROTATE_REGEX.find(body)?.groupValues?.get(1)?.toIntOrNull() ?: inheritedRotate

            if (PAGES_TYPE_REGEX.containsMatchIn(body)) {
                val kidsBody = KIDS_REGEX.find(body)?.groupValues?.get(1) ?: return
                for (ref in REF_REGEX.findAll(kidsBody)) {
                    val childId = ref.groupValues[1].toIntOrNull() ?: continue
                    collectPagesFromTree(childId, objectMap, effectiveBox, effectiveRotate, visited, out)
                }
            } else if (PAGE_TYPE_REGEX.containsMatchIn(body)) {
                val box = effectiveBox ?: (DEFAULT_PAGE_GEOMETRY.widthPt to DEFAULT_PAGE_GEOMETRY.heightPt)
                out.add(ParsedPdfPage(nodeId, body, PdfPageGeometry(box.first, box.second, effectiveRotate)))
            }
        }

        private fun extractBox(body: String): Pair<Double, Double>? {
            val match = CROP_BOX_REGEX.find(body) ?: MEDIA_BOX_REGEX.find(body) ?: return null
            val x0 = match.groupValues[1].toDoubleOrNull() ?: return null
            val y0 = match.groupValues[2].toDoubleOrNull() ?: return null
            val x1 = match.groupValues[3].toDoubleOrNull() ?: return null
            val y1 = match.groupValues[4].toDoubleOrNull() ?: return null
            val w = abs(x1 - x0)
            val h = abs(y1 - y0)
            return if (w > 1.0 && h > 1.0) w to h else null
        }
    }
}

/**
 * 다중 페이지 `InkDocumentV1` 필기 노트를 공유 가능한 표준 벡터 PDF 1.4 바이트로 내보냅니다.
 * 연결된 원본 PDF가 있을 때는 원본 바이트(`/FlateDecode` 압축 스트림·`/Resources`·폰트·이미지 포함)를
 * 단 1바이트도 손상시키지 않고 PDF 1.4 증분 업데이트(Incremental Update)로 주석 스트림만 추가합니다.
 */
object SharePdfExporter {
    private const val UM_PER_PT = 25_400.0 / 72.0
    private val CONTENTS_ARRAY_REGEX = Regex("""(/Contents\s*\[)([^\]]*)(])""", setOf(RegexOption.DOT_MATCHES_ALL))
    private val CONTENTS_REF_REGEX = Regex("""/Contents\s+(\d+\s+\d+\s+R)""")

    fun writeToStream(
        document: InkDocumentV1,
        output: java.io.OutputStream,
        originalPdfBytes: ByteArray? = null,
    ): Int {
        val bytes = exportAnnotatedPdf(document, originalPdfBytes)
        output.write(bytes)
        output.flush()
        return bytes.size
    }

    fun exportAnnotatedPdf(
        document: InkDocumentV1,
        originalPdfBytes: ByteArray? = null,
    ): ByteArray {
        val pages = document.layers.ifEmpty {
            listOf(InkLayer(UuidV7.generate(), "page-1", visible = true, locked = false, strokes = emptyList()))
        }

        if (originalPdfBytes != null && PdfAnnotationStore.isValidPdfHeader(originalPdfBytes)) {
            val parsed = PdfAnnotationStore.parsePdfStructure(originalPdfBytes)
            if (parsed.rootRef != null &&
                parsed.prevStartXref != null &&
                parsed.pages.isNotEmpty() &&
                parsed.pages.all { it.objId > 0 } &&
                pages.size <= parsed.pages.size
            ) {
                return appendIncrementalAnnotations(
                    originalPdfBytes = originalPdfBytes,
                    parsed = parsed,
                    document = document,
                    layers = pages,
                )
            }
        }

        return buildStandalonePdf(document, pages)
    }

    private fun appendIncrementalAnnotations(
        originalPdfBytes: ByteArray,
        parsed: PdfAnnotationStore.ParsedPdfStructure,
        document: InkDocumentV1,
        layers: List<InkLayer>,
    ): ByteArray {
        val out = ByteArrayOutputStream(originalPdfBytes.size + 4096)
        out.write(originalPdfBytes)
        if (originalPdfBytes.isNotEmpty() && originalPdfBytes.last() != '\n'.code.toByte()) {
            out.write('\n'.code)
        }

        val updatedEntries = linkedMapOf<Int, Int>()
        var nextObjId = parsed.maxObjId + 1

        for ((idx, layer) in layers.withIndex()) {
            if (layer.strokes.isEmpty()) continue
            val sourcePage = parsed.pages[idx]
            val overlayStream = buildAnnotationOverlayStream(
                layer = layer,
                canvasWidthUm = document.canvas.widthUm,
                canvasHeightUm = document.canvas.heightUm,
                geometry = sourcePage.geometry,
            )
            val streamBytes = overlayStream.toByteArray(Charsets.ISO_8859_1)
            val overlayObjId = nextObjId++

            updatedEntries[overlayObjId] = out.size()
            out.write("$overlayObjId 0 obj\n<< /Length ${streamBytes.size} >>\nstream\n".toByteArray(Charsets.ISO_8859_1))
            out.write(streamBytes)
            out.write("\nendstream\nendobj\n".toByteArray(Charsets.ISO_8859_1))

            val updatedPageBody = appendContentRefToPageDict(sourcePage.body, "$overlayObjId 0 R")
            updatedEntries[sourcePage.objId] = out.size()
            out.write("${sourcePage.objId} 0 obj\n".toByteArray(Charsets.ISO_8859_1))
            out.write(updatedPageBody.trim().toByteArray(Charsets.ISO_8859_1))
            out.write("\nendobj\n".toByteArray(Charsets.ISO_8859_1))
        }

        if (updatedEntries.isEmpty()) {
            return originalPdfBytes.copyOf()
        }

        val xrefOffset = out.size()
        val sortedIds = updatedEntries.keys.sorted()
        out.write("xref\n".toByteArray(Charsets.ISO_8859_1))
        for (objId in sortedIds) {
            val offset = updatedEntries.getValue(objId)
            out.write("$objId 1\n".toByteArray(Charsets.ISO_8859_1))
            out.write(String.format(Locale.US, "%010d 00000 n \n", offset).toByteArray(Charsets.ISO_8859_1))
        }
        val totalSize = maxOf(parsed.maxObjId + 1, nextObjId)
        out.write(
            "trailer\n<< /Size $totalSize /Root ${parsed.rootRef} /Prev ${parsed.prevStartXref} >>\nstartxref\n$xrefOffset\n%%EOF\n"
                .toByteArray(Charsets.ISO_8859_1),
        )
        return out.toByteArray()
    }

    private fun appendContentRefToPageDict(pageBody: String, overlayRef: String): String {
        CONTENTS_ARRAY_REGEX.find(pageBody)?.let { match ->
            val replacement = "${match.groupValues[1]}${match.groupValues[2].trimEnd()} $overlayRef ${match.groupValues[3]}"
            return pageBody.replaceRange(match.range, replacement)
        }
        CONTENTS_REF_REGEX.find(pageBody)?.let { match ->
            val existingRef = match.groupValues[1]
            return pageBody.replaceRange(match.range, "/Contents [$existingRef $overlayRef]")
        }
        val closeIdx = pageBody.lastIndexOf(">>")
        return if (closeIdx >= 0) {
            pageBody.substring(0, closeIdx) + " /Contents $overlayRef >>" + pageBody.substring(closeIdx + 2)
        } else {
            pageBody
        }
    }

    private fun buildStandalonePdf(document: InkDocumentV1, pages: List<InkLayer>): ByteArray {
        val geometriesFromExt = extractExtensionGeometries(document)
        val defaultW = document.canvas.widthUm / UM_PER_PT
        val defaultH = document.canvas.heightUm / UM_PER_PT

        val objects = mutableListOf<ByteArray>()
        val pageObjIds = mutableListOf<Int>()
        objects.add(ByteArray(0))
        objects.add(ByteArray(0))

        for ((idx, page) in pages.withIndex()) {
            val geom = geometriesFromExt.getOrNull(idx) ?: PdfPageGeometry(defaultW, defaultH, 0)
            val pageObjId = objects.size + 1
            val contentObjId = objects.size + 2
            pageObjIds.add(pageObjId)

            val stream = buildAnnotationOverlayStream(page, document.canvas.widthUm, document.canvas.heightUm, geom)
            val streamBytes = stream.toByteArray(Charsets.ISO_8859_1)
            val rotateEntry = if (geom.normalizedRotationDeg != 0) " /Rotate ${geom.normalizedRotationDeg}" else ""

            objects.add(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${fmt(geom.widthPt)} ${fmt(geom.heightPt)}]$rotateEntry /Contents $contentObjId 0 R >>"
                    .toByteArray(Charsets.ISO_8859_1),
            )
            val contentObj = ByteArrayOutputStream()
            contentObj.write("<< /Length ${streamBytes.size} >>\nstream\n".toByteArray(Charsets.ISO_8859_1))
            contentObj.write(streamBytes)
            contentObj.write("\nendstream".toByteArray(Charsets.ISO_8859_1))
            objects.add(contentObj.toByteArray())
        }

        objects[0] = "<< /Type /Catalog /Pages 2 0 R >>".toByteArray(Charsets.ISO_8859_1)
        val kids = pageObjIds.joinToString(" ") { "$it 0 R" }
        objects[1] = "<< /Type /Pages /Kids [$kids] /Count ${pageObjIds.size} >>".toByteArray(Charsets.ISO_8859_1)

        val out = ByteArrayOutputStream()
        out.write("%PDF-1.4\n".toByteArray(Charsets.ISO_8859_1))
        val offsets = mutableListOf<Int>()
        for ((index, body) in objects.withIndex()) {
            offsets.add(out.size())
            out.write("${index + 1} 0 obj\n".toByteArray(Charsets.ISO_8859_1))
            out.write(body)
            out.write("\nendobj\n".toByteArray(Charsets.ISO_8859_1))
        }

        val xrefOffset = out.size()
        out.write("xref\n0 ${objects.size + 1}\n".toByteArray(Charsets.ISO_8859_1))
        out.write("0000000000 65535 f \n".toByteArray(Charsets.ISO_8859_1))
        for (offset in offsets) {
            out.write(String.format(Locale.US, "%010d 00000 n \n", offset).toByteArray(Charsets.ISO_8859_1))
        }
        out.write(
            "trailer\n<< /Size ${objects.size + 1} /Root 1 0 R >>\nstartxref\n$xrefOffset\n%%EOF\n"
                .toByteArray(Charsets.ISO_8859_1),
        )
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

    private fun extractExtensionGeometries(document: InkDocumentV1): List<PdfPageGeometry> {
        val sourceObj = document.extensions["com.knowledgeos.pdf_source"] as? JsonObject ?: return emptyList()
        val arr = sourceObj["page_geometries"] as? JsonArray ?: return emptyList()
        return arr.mapNotNull { el ->
            val obj = el as? JsonObject ?: return@mapNotNull null
            val w = (obj["width_pt"] as? JsonPrimitive)?.doubleOrNull ?: return@mapNotNull null
            val h = (obj["height_pt"] as? JsonPrimitive)?.doubleOrNull ?: return@mapNotNull null
            val rot = (obj["rotation_deg"] as? JsonPrimitive)?.intOrNull ?: 0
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
