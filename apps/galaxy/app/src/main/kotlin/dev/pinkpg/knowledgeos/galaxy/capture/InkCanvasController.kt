package dev.pinkpg.knowledgeos.galaxy.capture

import dev.pinkpg.knowledgeos.ink.InkBrush
import dev.pinkpg.knowledgeos.ink.InkCanvas
import dev.pinkpg.knowledgeos.ink.InkDocumentV1
import dev.pinkpg.knowledgeos.ink.InkLayer
import dev.pinkpg.knowledgeos.ink.InkSample
import dev.pinkpg.knowledgeos.ink.InkStroke
import dev.pinkpg.knowledgeos.ink.InkTool
import dev.pinkpg.knowledgeos.ink.UuidV7
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlin.math.hypot

enum class ActiveEditorTool {
    Pen,
    Highlighter,
    Eraser,
}

/**
 * 한 장의 필기 문서 상태(획 목록, 펜/형광펜/지우개, 실행 취소/재실행)를 관리합니다.
 */
class InkCanvasController(
    documentId: String = UuidV7.generate(),
    layerId: String = UuidV7.generate(),
    val canvas: InkCanvas = InkCoordinateMapper.DEFAULT_CANVAS,
) {
    var documentId: String = documentId
        private set
    var layerId: String = layerId
        private set

    var activeTool: ActiveEditorTool = ActiveEditorTool.Pen
    var penColorHex: String = "#1f2937ff"
    var penSizeUm: Int = 700
    var highlighterColorHex: String = "#f59e0b66"
    var highlighterSizeUm: Int = 4_000

    private val strokes = mutableListOf<InkStroke>()
    private val undoStack = ArrayDeque<List<InkStroke>>()
    private val redoStack = ArrayDeque<List<InkStroke>>()
    private var maxDurationUs: Long = 0L

    val currentStrokes: List<InkStroke>
        get() = strokes.toList()

    val canUndo: Boolean
        get() = undoStack.isNotEmpty()

    val canRedo: Boolean
        get() = redoStack.isNotEmpty()

    fun currentInkTool(): InkTool = when (activeTool) {
        ActiveEditorTool.Highlighter -> InkTool.Highlighter
        ActiveEditorTool.Pen, ActiveEditorTool.Eraser -> InkTool.Pen
    }

    fun currentBrush(): InkBrush = when (activeTool) {
        ActiveEditorTool.Highlighter -> InkBrush(highlighterColorHex, highlighterSizeUm)
        ActiveEditorTool.Pen, ActiveEditorTool.Eraser -> InkBrush(penColorHex, penSizeUm)
    }

    fun addStroke(samples: List<InkSample>, tool: InkTool = currentInkTool(), brush: InkBrush = currentBrush()): InkStroke? {
        if (samples.isEmpty()) return null
        val normalizedSamples = enforceMonotonicSamples(samples)
        val stroke = InkStroke(
            id = UuidV7.generate(),
            tool = tool,
            brush = brush,
            samples = normalizedSamples,
        )
        pushUndoSnapshot()
        strokes.add(stroke)
        maxDurationUs = maxOf(maxDurationUs, normalizedSamples.last().elapsedUs)
        return stroke
    }

    /** Whole-stroke eraser: 지정한 좌표(um) 반경 안에 샘플이 있는 획을 제거합니다. */
    fun eraseAt(xUm: Int, yUm: Int, radiusUm: Int = 3_500): Int {
        val hitIndices = strokes.indices.filter { idx ->
            strokes[idx].samples.any { s ->
                hypot((s.xUm - xUm).toDouble(), (s.yUm - yUm).toDouble()) <= radiusUm.toDouble()
            }
        }
        if (hitIndices.isEmpty()) return 0
        pushUndoSnapshot()
        for (idx in hitIndices.asReversed()) {
            strokes.removeAt(idx)
        }
        return hitIndices.size
    }

    fun undo(): Boolean {
        if (undoStack.isEmpty()) return false
        redoStack.addLast(strokes.toList())
        strokes.clear()
        strokes.addAll(undoStack.removeLast())
        return true
    }

    fun redo(): Boolean {
        if (redoStack.isEmpty()) return false
        undoStack.addLast(strokes.toList())
        strokes.clear()
        strokes.addAll(redoStack.removeLast())
        return true
    }

    fun loadDocument(doc: InkDocumentV1) {
        documentId = doc.id
        val firstLayer = doc.layers.firstOrNull()
        layerId = firstLayer?.id ?: UuidV7.generate()
        strokes.clear()
        if (firstLayer != null) {
            strokes.addAll(firstLayer.strokes)
        }
        maxDurationUs = maxOf(
            doc.durationUs,
            strokes.flatMap { it.samples }.maxOfOrNull { it.elapsedUs } ?: 0L,
        )
        undoStack.clear()
        redoStack.clear()
    }

    fun resetNewNote() {
        documentId = UuidV7.generate()
        layerId = UuidV7.generate()
        strokes.clear()
        undoStack.clear()
        redoStack.clear()
        maxDurationUs = 0L
    }

    fun toDocument(): InkDocumentV1 {
        val effectiveDuration = maxOf(
            maxDurationUs,
            strokes.flatMap { it.samples }.maxOfOrNull { it.elapsedUs } ?: 0L,
        )
        return InkDocumentV1(
            id = documentId,
            canvas = canvas,
            durationUs = effectiveDuration,
            layers = listOf(
                InkLayer(
                    id = layerId,
                    name = "page-1",
                    visible = true,
                    locked = false,
                    strokes = strokes.toList(),
                ),
            ),
            extensions = buildJsonObject {
                put("com.knowledgeos.capture", buildJsonObject {
                    put("adapter", "jetpack-ink-1.0.0")
                })
            },
        )
    }

    private fun pushUndoSnapshot() {
        undoStack.addLast(strokes.toList())
        if (undoStack.size > MAX_HISTORY) {
            undoStack.removeFirst()
        }
        redoStack.clear()
    }

    private fun enforceMonotonicSamples(samples: List<InkSample>): List<InkSample> {
        var lastElapsed = 0L
        return samples.map { s ->
            val clamped = maxOf(lastElapsed, s.elapsedUs.coerceAtLeast(0L))
            lastElapsed = clamped
            s.copy(elapsedUs = clamped)
        }
    }

    companion object {
        private const val MAX_HISTORY = 100
    }
}
