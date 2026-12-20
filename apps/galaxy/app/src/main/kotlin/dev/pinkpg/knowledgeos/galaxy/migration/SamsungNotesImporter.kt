package dev.pinkpg.knowledgeos.galaxy.migration

import dev.pinkpg.knowledgeos.galaxy.pdf.PdfAnnotationStore
import dev.pinkpg.knowledgeos.galaxy.storage.LocalInkRepository
import dev.pinkpg.knowledgeos.galaxy.storage.LocalVaultRepository
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.zip.ZipInputStream

data class SamsungImportReport(
    val sourceFormat: String, // "pdf" or "sdocx"
    val sourceFileName: String,
    val originalSha256: String,
    val createdEntityId: String,
    val createdPath: String,
    val extractedText: String,
    val preservedMediaEntries: List<String>,
    val unsupportedEntries: List<String>,
)

/**
 * 삼성 노트에서 내보낸 PDF 및 SDOCX(ZIP 아카이브)를 안전하게 검사·보존하고
 * KnowledgeOS 로컬 Vault로 가져옵니다.
 * - 원본 파일 바이트를 변형 없이 보존하고 SHA-256을 기록합니다.
 * - SDOCX ZIP 엔트리에 경로 탈출(`..`, 절대 경로)이나 크기 상한 초과가 있으면 즉시 거부합니다.
 * - 복원 가능한 텍스트·미디어와 미지원 바이너리 엔트리 범위를 리포트로 투명하게 반환합니다.
 */
class SamsungNotesImporter(
    private val vaultRepository: LocalVaultRepository,
    private val pdfStore: PdfAnnotationStore,
    private val rawImportsDir: File,
) {
    fun importPdf(fileName: String, pdfBytes: ByteArray): SamsungImportReport {
        val safeName = sanitizeBaseName(fileName, ".pdf")
        val preserved = pdfStore.preserveOriginalPdf(safeName, pdfBytes)
        val annotationDoc = pdfStore.createAnnotationDocument(preserved)
        val notePath = "imports/samsung/${safeName.removeSuffix(".pdf")}.ink"
        val saved = vaultRepository.saveInkNoteOffline(
            path = notePath,
            title = safeName.removeSuffix(".pdf"),
            document = annotationDoc,
            entityId = annotationDoc.id,
        )
        return SamsungImportReport(
            sourceFormat = "pdf",
            sourceFileName = safeName,
            originalSha256 = preserved.sha256,
            createdEntityId = saved.summary.entityId,
            createdPath = saved.summary.path,
            extractedText = "",
            preservedMediaEntries = listOf(safeName),
            unsupportedEntries = emptyList(),
        )
    }

    fun importSdocx(fileName: String, sdocxBytes: ByteArray): SamsungImportReport {
        val safeName = sanitizeBaseName(fileName, ".sdocx")
        val originalSha = LocalInkRepository.sha256Prefixed(sdocxBytes)

        val extractedChunks = mutableListOf<String>()
        val mediaEntries = mutableListOf<String>()
        val unsupportedEntries = mutableListOf<String>()
        var totalBytesRead = 0L

        ZipInputStream(ByteArrayInputStream(sdocxBytes)).use { zis ->
            var entry = zis.nextEntry
            var entryCount = 0
            while (entry != null) {
                entryCount++
                require(entryCount <= MAX_ZIP_ENTRIES) { "SDOCX archive exceeds entry limit" }
                val entryName = entry.name
                require(isSafeRelativeZipPath(entryName)) {
                    "Unsafe ZIP entry path rejected: $entryName"
                }
                if (!entry.isDirectory) {
                    val data = readBoundedEntry(zis, MAX_ENTRY_BYTES)
                    totalBytesRead += data.size
                    require(totalBytesRead <= MAX_TOTAL_ARCHIVE_BYTES) {
                        "SDOCX uncompressed size exceeds safety limit"
                    }
                    val lower = entryName.lowercase()
                    when {
                        lower.endsWith(".txt") || lower.endsWith(".md") -> {
                            val text = data.decodeToString().trim()
                            if (text.isNotEmpty()) extractedChunks.add(text)
                        }
                        lower.endsWith(".xml") || lower.endsWith(".json") -> {
                            val cleaned = extractReadableText(data.decodeToString())
                            if (cleaned.isNotEmpty()) extractedChunks.add(cleaned)
                        }
                        lower.endsWith(".png") || lower.endsWith(".jpg") || lower.endsWith(".jpeg") || lower.endsWith(".webp") || lower.endsWith(".pdf") -> {
                            mediaEntries.add(entryName)
                        }
                        else -> {
                            unsupportedEntries.add(entryName)
                        }
                    }
                }
                zis.closeEntry()
                entry = zis.nextEntry
            }
        }

        // Preserve original SDOCX verbatim in rawImportsDir
        rawImportsDir.mkdirs()
        val archiveCopy = File(rawImportsDir, "${originalSha.removePrefix("sha256:")}.sdocx")
        if (!archiveCopy.isFile) {
            archiveCopy.writeBytes(sdocxBytes)
        }

        val stem = safeName.removeSuffix(".sdocx")
        val extractedText = extractedChunks.joinToString("\n\n").trim()
        val markdown = buildString {
            append("# ").append(stem).append("\n\n")
            append("- 원본 형식: Samsung Notes SDOCX (`").append(safeName).append("`)\n")
            append("- 원본 SHA-256: `").append(originalSha).append("`\n")
            if (mediaEntries.isNotEmpty()) {
                append("- 포함된 미디어: ").append(mediaEntries.joinToString(", ")).append("\n")
            }
            if (unsupportedEntries.isNotEmpty()) {
                append("- 미지원 바이너리 항목(원본 아카이브 보존됨): ")
                    .append(unsupportedEntries.joinToString(", "))
                    .append("\n")
            }
            append("\n")
            if (extractedText.isNotEmpty()) {
                append(extractedText).append("\n")
            } else {
                append("_추출된 텍스트가 없습니다. 원본 SDOCX 파일이 보존되어 있습니다._\n")
            }
        }

        val notePath = "imports/samsung/$stem.md"
        val created = vaultRepository.createMarkdownNote(path = notePath, content = markdown)
        return SamsungImportReport(
            sourceFormat = "sdocx",
            sourceFileName = safeName,
            originalSha256 = originalSha,
            createdEntityId = created.summary.entityId,
            createdPath = created.summary.path,
            extractedText = extractedText,
            preservedMediaEntries = mediaEntries,
            unsupportedEntries = unsupportedEntries,
        )
    }

    private fun readBoundedEntry(zis: ZipInputStream, maxBytes: Int): ByteArray {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        while (true) {
            val n = zis.read(buf)
            if (n <= 0) break
            require(out.size() + n <= maxBytes) { "ZIP entry exceeds max allowed size" }
            out.write(buf, 0, n)
        }
        return out.toByteArray()
    }

    private fun extractReadableText(raw: String): String =
        raw.replace(Regex("<[^>]+>"), " ")
            .replace(Regex("[{}\\[\\]\"]"), " ")
            .replace(Regex("\\s+"), " ")
            .trim()

    private fun sanitizeBaseName(raw: String, requiredExt: String): String {
        val base = raw.substringAfterLast('/').substringAfterLast('\\').trim()
        val cleaned = base.replace(Regex("[<>:\"|?*\\p{Cntrl}]"), "_").ifBlank { "samsung-note$requiredExt" }
        return if (cleaned.lowercase().endsWith(requiredExt)) cleaned else "$cleaned$requiredExt"
    }

    companion object {
        private const val MAX_ZIP_ENTRIES = 512
        private const val MAX_ENTRY_BYTES = 10 * 1024 * 1024
        private const val MAX_TOTAL_ARCHIVE_BYTES = 32 * 1024 * 1024

        fun isSafeRelativeZipPath(name: String): Boolean {
            if (name.isBlank() || name.startsWith("/") || name.startsWith("\\") || name.contains('\u0000')) {
                return false
            }
            val segments = name.replace('\\', '/').split('/')
            return segments.none { it == ".." || it.contains(':') }
        }
    }
}
