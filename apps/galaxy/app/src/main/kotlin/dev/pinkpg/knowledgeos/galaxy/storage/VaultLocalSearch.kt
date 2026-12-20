package dev.pinkpg.knowledgeos.galaxy.storage

import dev.pinkpg.knowledgeos.ink.decodeInkDocumentV1
import java.io.File
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/**
 * 로컬 보관 Markdown 노트 및 Ink 필기 인식 텍스트 프로젝션에 대한 한글·유니코드 검색을 전담합니다.
 */
internal object VaultLocalSearch {
    fun search(
        entries: List<VaultNoteSummary>,
        rawQuery: String,
        resolveFile: (entityId: String, kind: VaultNoteKind) -> File,
    ): List<LocalNoteSearchHit> {
        val tokens = rawQuery.trim().lowercase().split(Regex("\\s+")).filter { it.isNotEmpty() }
        if (tokens.isEmpty()) return emptyList()

        val hits = mutableListOf<LocalNoteSearchHit>()
        for (summary in entries) {
            val file = resolveFile(summary.entityId, summary.kind)
            val body = readSearchableBody(file, summary.kind)
            val haystack = "${summary.path}\n${summary.title}\n$body".lowercase()
            if (tokens.all { haystack.contains(it) }) {
                hits += LocalNoteSearchHit(
                    entityId = summary.entityId,
                    kind = summary.kind,
                    path = summary.path,
                    title = summary.title,
                    snippet = buildSnippet(body.ifBlank { summary.title }, tokens.first()),
                    localDirty = summary.localDirty,
                )
            }
        }
        return hits.sortedBy { it.path }
    }

    fun extractMarkdownTitle(path: String, content: String): String {
        for (line in content.lineSequence()) {
            val trimmed = line.trim()
            if (trimmed.startsWith("# ")) {
                val heading = trimmed.removePrefix("# ").trim()
                if (heading.isNotEmpty()) return heading
            }
        }
        val name = path.substringAfterLast('/')
        return name.removeSuffix(".md").ifBlank { "제목 없음" }
    }

    private fun readSearchableBody(file: File, kind: VaultNoteKind): String {
        if (!file.isFile) return ""
        return when (kind) {
            VaultNoteKind.MARKDOWN -> file.readText(Charsets.UTF_8)
            VaultNoteKind.INK -> runCatching {
                val doc = decodeInkDocumentV1(file.readBytes())
                doc.extensions["com.knowledgeos.handwriting_text"]
                    ?.jsonObject
                    ?.values
                    ?.joinToString("\n") { it.jsonPrimitive.content }
                    .orEmpty()
            }.getOrDefault("")
        }
    }

    private fun buildSnippet(content: String, token: String): String {
        val flat = content.replace(Regex("\\s+"), " ").trim()
        if (flat.isEmpty()) return ""
        val idx = flat.lowercase().indexOf(token)
        if (idx < 0) return flat.take(100)
        val start = (idx - 24).coerceAtLeast(0)
        val end = (idx + token.length + 64).coerceAtMost(flat.length)
        val prefix = if (start > 0) "…" else ""
        val suffix = if (end < flat.length) "…" else ""
        return "$prefix${flat.substring(start, end)}$suffix"
    }
}
