package dev.pinkpg.knowledgeos.galaxy.capture

import dev.pinkpg.knowledgeos.ink.InkBrush
import dev.pinkpg.knowledgeos.ink.InkCanvas
import dev.pinkpg.knowledgeos.ink.InkDocumentV1
import dev.pinkpg.knowledgeos.ink.InkLayer
import dev.pinkpg.knowledgeos.ink.InkSample
import dev.pinkpg.knowledgeos.ink.InkStroke
import dev.pinkpg.knowledgeos.ink.InkTool
import dev.pinkpg.knowledgeos.ink.UuidV7
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.put
import kotlin.math.hypot

enum class ActiveEditorTool {
    Pen,
    Highlighter,
    Eraser,
    Lasso,
}

data class UmBounds(
    val minX: Int,
    val minY: Int,
    val maxX: Int,
    val maxY: Int,
)

enum class LassoMode {
    Idle,
    DrawingPolygon,
    DraggingSelection,
}

/**
 * 올가미 제스처 상태 머신 (JVM 단위 테스트 및 Android 터치 입력 공용).
 * 선택선 자체는 필기 획으로 저장하지 않으며, 선택 영역 내부 드래그는 단일 Undo 이동으로 커밋합니다.
 */
class LassoGestureSession(
    private val controller: InkCanvasController,
) {
    var mode: LassoMode = LassoMode.Idle
        private set

    private val polygonPoints = mutableListOf<Pair<Int, Int>>()
    private var dragStartXUm: Int = 0
    private var dragStartYUm: Int = 0
    var dragDeltaXUm: Int = 0
        private set
    var dragDeltaYUm: Int = 0
        private set

    val activePolygonUm: List<Pair<Int, Int>>
        get() = polygonPoints.toList()

    fun begin(xUm: Int, yUm: Int) {
        polygonPoints.clear()
        dragDeltaXUm = 0
        dragDeltaYUm = 0
        if (controller.hasSelection && controller.selectionContainsPoint(xUm, yUm)) {
            mode = LassoMode.DraggingSelection
            dragStartXUm = xUm
            dragStartYUm = yUm
        } else {
            mode = LassoMode.DrawingPolygon
            polygonPoints.add(xUm to yUm)
        }
    }

    fun move(xUm: Int, yUm: Int) {
        when (mode) {
            LassoMode.DrawingPolygon -> polygonPoints.add(xUm to yUm)
            LassoMode.DraggingSelection -> {
                val (clampedDx, clampedDy) = controller.clampSelectionDelta(
                    xUm - dragStartXUm,
                    yUm - dragStartYUm,
                )
                dragDeltaXUm = clampedDx
                dragDeltaYUm = clampedDy
            }
            LassoMode.Idle -> Unit
        }
    }

    /** 제스처를 완료하고 문서 획이 변경되었으면 true를 반환합니다. */
    fun finish(): Boolean {
        val currentMode = mode
        mode = LassoMode.Idle
        return when (currentMode) {
            LassoMode.DrawingPolygon -> {
                val poly = polygonPoints.toList()
                polygonPoints.clear()
                controller.selectStrokesInLasso(poly)
                false
            }
            LassoMode.DraggingSelection -> {
                val dx = dragDeltaXUm
                val dy = dragDeltaYUm
                dragDeltaXUm = 0
                dragDeltaYUm = 0
                controller.moveSelectedStrokes(dx, dy) > 0
            }
            LassoMode.Idle -> false
        }
    }

    fun cancel() {
        mode = LassoMode.Idle
        polygonPoints.clear()
        dragDeltaXUm = 0
        dragDeltaYUm = 0
    }
}

data class InkPageState(
    val layerId: String,
    val name: String,
    val strokes: List<InkStroke>,
    val recognizedText: String = "",
)

/**
 * 다중 페이지 필기 문서 상태(페이지 추가·전환·삭제, 펜/형광펜/지우개/올가미, 실행 취소/재실행,
 * 필기 텍스트 검색 프로젝션)를 관리합니다.
 */
class InkCanvasController(
    documentId: String = UuidV7.generate(),
    layerId: String = UuidV7.generate(),
    val canvas: InkCanvas = InkCoordinateMapper.DEFAULT_CANVAS,
) {
    private data class HistorySnapshot(
        val pages: List<InkPageState>,
        val activePageIndex: Int,
    )

    var documentId: String = documentId
        private set

    var activeTool: ActiveEditorTool = ActiveEditorTool.Pen
    var penColorHex: String = "#1f2937ff"
    var penSizeUm: Int = 700
    var highlighterColorHex: String = "#f59e0b66"
    var highlighterSizeUm: Int = 4_000

    private val pages = mutableListOf(
        InkPageState(layerId = layerId, name = "page-1", strokes = emptyList()),
    )
    private var currentPageIdx: Int = 0
    private val selectedIds = linkedSetOf<String>()
    private val undoStack = ArrayDeque<HistorySnapshot>()
    private val redoStack = ArrayDeque<HistorySnapshot>()
    private var maxDurationUs: Long = 0L
    private var extraExtensions: Map<String, JsonObject> = emptyMap()

    val pageCount: Int
        get() = pages.size

    val activePageIndex: Int
        get() = currentPageIdx

    val layerId: String
        get() = pages[currentPageIdx].layerId

    val currentStrokes: List<InkStroke>
        get() = pages[currentPageIdx].strokes

    val allPages: List<InkPageState>
        get() = pages.toList()

    val selectedStrokeIds: Set<String>
        get() = selectedIds.toSet()

    val hasSelection: Boolean
        get() = selectedIds.isNotEmpty()

    val canUndo: Boolean
        get() = undoStack.isNotEmpty()

    val canRedo: Boolean
        get() = redoStack.isNotEmpty()

    fun linkedPdfSha256(): String? =
        (extraExtensions["com.knowledgeos.pdf_source"]?.get("sha256") as? JsonPrimitive)
            ?.contentOrNull
            ?.takeIf { it.startsWith("sha256:") }

    fun clampSelectionDelta(dxUm: Int, dyUm: Int): Pair<Int, Int> {
        val bounds = selectedBoundsUm() ?: return 0 to 0
        val clampedDx = dxUm.coerceIn(-bounds.minX, canvas.widthUm - bounds.maxX)
        val clampedDy = dyUm.coerceIn(-bounds.minY, canvas.heightUm - bounds.maxY)
        return clampedDx to clampedDy
    }

    fun selectedBoundsUm(): UmBounds? {
        if (selectedIds.isEmpty()) return null
        var minX = Int.MAX_VALUE
        var minY = Int.MAX_VALUE
        var maxX = Int.MIN_VALUE
        var maxY = Int.MIN_VALUE
        for (stroke in pages[currentPageIdx].strokes) {
            if (stroke.id !in selectedIds) continue
            for (s in stroke.samples) {
                if (s.xUm < minX) minX = s.xUm
                if (s.yUm < minY) minY = s.yUm
                if (s.xUm > maxX) maxX = s.xUm
                if (s.yUm > maxY) maxY = s.yUm
            }
        }
        if (minX == Int.MAX_VALUE) return null
        return UmBounds(minX, minY, maxX, maxY)
    }

    fun selectionContainsPoint(xUm: Int, yUm: Int, paddingUm: Int = 5_000): Boolean {
        val bounds = selectedBoundsUm() ?: return false
        return xUm in (bounds.minX - paddingUm)..(bounds.maxX + paddingUm) &&
            yUm in (bounds.minY - paddingUm)..(bounds.maxY + paddingUm)
    }

    fun currentInkTool(): InkTool = when (activeTool) {
        ActiveEditorTool.Highlighter -> InkTool.Highlighter
        ActiveEditorTool.Pen, ActiveEditorTool.Eraser, ActiveEditorTool.Lasso -> InkTool.Pen
    }

    fun currentBrush(): InkBrush = when (activeTool) {
        ActiveEditorTool.Highlighter -> InkBrush(highlighterColorHex, highlighterSizeUm)
        ActiveEditorTool.Pen, ActiveEditorTool.Eraser, ActiveEditorTool.Lasso -> InkBrush(penColorHex, penSizeUm)
    }

    fun addPage(): Int {
        pushUndoSnapshot()
        selectedIds.clear()
        val nextNum = pages.size + 1
        pages.add(
            InkPageState(
                layerId = UuidV7.generate(),
                name = "page-$nextNum",
                strokes = emptyList(),
            ),
        )
        currentPageIdx = pages.lastIndex
        return currentPageIdx
    }

    fun selectPage(index: Int): Boolean {
        if (index !in pages.indices || index == currentPageIdx) return false
        selectedIds.clear()
        currentPageIdx = index
        return true
    }

    fun deleteActivePage(): Boolean {
        if (pages.size <= 1) return false
        pushUndoSnapshot()
        selectedIds.clear()
        pages.removeAt(currentPageIdx)
        currentPageIdx = currentPageIdx.coerceAtMost(pages.lastIndex)
        return true
    }

    fun setPageRecognizedText(pageIndex: Int, text: String) {
        if (pageIndex !in pages.indices) return
        pages[pageIndex] = pages[pageIndex].copy(recognizedText = text.trim())
    }

    fun setExtraExtension(key: String, value: JsonObject) {
        extraExtensions = extraExtensions + (key to value)
    }

    fun addStroke(
        samples: List<InkSample>,
        tool: InkTool = currentInkTool(),
        brush: InkBrush = currentBrush(),
    ): InkStroke? {
        if (samples.isEmpty()) return null
        val normalizedSamples = enforceMonotonicSamples(samples)
        val stroke = InkStroke(
            id = UuidV7.generate(),
            tool = tool,
            brush = brush,
            samples = normalizedSamples,
        )
        pushUndoSnapshot()
        selectedIds.clear()
        val page = pages[currentPageIdx]
        pages[currentPageIdx] = page.copy(strokes = page.strokes + stroke)
        maxDurationUs = maxOf(maxDurationUs, normalizedSamples.last().elapsedUs)
        return stroke
    }

    /** Whole-stroke eraser: 지정한 좌표(um) 반경 안에 샘플이 있는 획을 제거합니다. */
    fun eraseAt(xUm: Int, yUm: Int, radiusUm: Int = 3_500): Int {
        val page = pages[currentPageIdx]
        val remaining = mutableListOf<InkStroke>()
        var removed = 0
        for (stroke in page.strokes) {
            val hit = stroke.samples.any { s ->
                hypot((s.xUm - xUm).toDouble(), (s.yUm - yUm).toDouble()) <= radiusUm.toDouble()
            }
            if (hit) {
                removed++
            } else {
                remaining.add(stroke)
            }
        }
        if (removed == 0) return 0
        pushUndoSnapshot()
        selectedIds.clear()
        pages[currentPageIdx] = page.copy(strokes = remaining)
        return removed
    }

    /** 올가미 다각형(um 좌표 목록) 내부에 샘플이 포함된 획을 선택합니다. */
    fun selectStrokesInLasso(polygonUm: List<Pair<Int, Int>>): Set<String> {
        selectedIds.clear()
        if (polygonUm.size < 3) return emptySet()
        for (stroke in pages[currentPageIdx].strokes) {
            if (stroke.samples.any { s -> pointInPolygon(s.xUm, s.yUm, polygonUm) }) {
                selectedIds.add(stroke.id)
            }
        }
        return selectedIds.toSet()
    }

    fun clearSelection() {
        selectedIds.clear()
    }

    /** 올가미로 선택된 획을 지정한 변위(um)만큼 균일 이동하고 형태를 유지한 채 캔버스 경계 안으로 클램프합니다. */
    fun moveSelectedStrokes(dxUm: Int, dyUm: Int): Int {
        if (selectedIds.isEmpty()) return 0
        val (clampedDx, clampedDy) = clampSelectionDelta(dxUm, dyUm)
        if (clampedDx == 0 && clampedDy == 0) return 0
        val page = pages[currentPageIdx]
        var movedCount = 0
        val updatedStrokes = page.strokes.map { stroke ->
            if (stroke.id !in selectedIds) {
                stroke
            } else {
                movedCount++
                stroke.copy(
                    samples = stroke.samples.map { s ->
                        s.copy(
                            xUm = s.xUm + clampedDx,
                            yUm = s.yUm + clampedDy,
                        )
                    },
                )
            }
        }
        if (movedCount == 0) return 0
        pushUndoSnapshot()
        pages[currentPageIdx] = page.copy(strokes = updatedStrokes)
        return movedCount
    }

    /** 올가미로 선택된 획을 한 번에 삭제합니다. */
    fun deleteSelectedStrokes(): Int {
        if (selectedIds.isEmpty()) return 0
        val page = pages[currentPageIdx]
        val remaining = page.strokes.filterNot { it.id in selectedIds }
        val removed = page.strokes.size - remaining.size
        if (removed == 0) return 0
        pushUndoSnapshot()
        selectedIds.clear()
        pages[currentPageIdx] = page.copy(strokes = remaining)
        return removed
    }

    fun undo(): Boolean {
        if (undoStack.isEmpty()) return false
        redoStack.addLast(HistorySnapshot(pages.toList(), currentPageIdx))
        val prev = undoStack.removeLast()
        pages.clear()
        pages.addAll(prev.pages)
        currentPageIdx = prev.activePageIndex.coerceIn(0, pages.lastIndex)
        selectedIds.clear()
        return true
    }

    fun redo(): Boolean {
        if (redoStack.isEmpty()) return false
        undoStack.addLast(HistorySnapshot(pages.toList(), currentPageIdx))
        val next = redoStack.removeLast()
        pages.clear()
        pages.addAll(next.pages)
        currentPageIdx = next.activePageIndex.coerceIn(0, pages.lastIndex)
        selectedIds.clear()
        return true
    }

    fun loadDocument(doc: InkDocumentV1) {
        documentId = doc.id
        pages.clear()
        val textMap = (doc.extensions["com.knowledgeos.handwriting_text"] as? JsonObject)
            ?.mapNotNull { (k, v) -> (v as? JsonPrimitive)?.contentOrNull?.let { k to it } }
            ?.toMap()
            .orEmpty()
        if (doc.layers.isEmpty()) {
            pages.add(InkPageState(layerId = UuidV7.generate(), name = "page-1", strokes = emptyList()))
        } else {
            for (layer in doc.layers) {
                pages.add(
                    InkPageState(
                        layerId = layer.id,
                        name = layer.name,
                        strokes = layer.strokes,
                        recognizedText = textMap[layer.id].orEmpty(),
                    ),
                )
            }
        }
        extraExtensions = doc.extensions
            .filterKeys { it != "com.knowledgeos.capture" && it != "com.knowledgeos.handwriting_text" }
            .mapNotNull { (k, v) -> (v as? JsonObject)?.let { k to it } }
            .toMap()
        currentPageIdx = 0
        selectedIds.clear()
        maxDurationUs = maxOf(
            doc.durationUs,
            pages.flatMap { it.strokes }.flatMap { it.samples }.maxOfOrNull { it.elapsedUs } ?: 0L,
        )
        undoStack.clear()
        redoStack.clear()
    }

    fun resetNewNote() {
        documentId = UuidV7.generate()
        pages.clear()
        pages.add(InkPageState(layerId = UuidV7.generate(), name = "page-1", strokes = emptyList()))
        currentPageIdx = 0
        selectedIds.clear()
        undoStack.clear()
        redoStack.clear()
        maxDurationUs = 0L
        extraExtensions = emptyMap()
    }

    fun toDocument(): InkDocumentV1 {
        val effectiveDuration = maxOf(
            maxDurationUs,
            pages.flatMap { it.strokes }.flatMap { it.samples }.maxOfOrNull { it.elapsedUs } ?: 0L,
        )
        val textEntries = pages.filter { it.recognizedText.isNotBlank() }
        val ext = buildJsonObject {
            put(
                "com.knowledgeos.capture",
                buildJsonObject {
                    put("adapter", "jetpack-ink-1.0.0")
                    put("page_count", pages.size)
                },
            )
            if (textEntries.isNotEmpty()) {
                put(
                    "com.knowledgeos.handwriting_text",
                    buildJsonObject {
                        for (page in textEntries) {
                            put(page.layerId, page.recognizedText)
                        }
                    },
                )
            }
            for ((k, v) in extraExtensions) {
                put(k, v)
            }
        }
        return InkDocumentV1(
            id = documentId,
            canvas = canvas,
            durationUs = effectiveDuration,
            layers = pages.map { page ->
                InkLayer(
                    id = page.layerId,
                    name = page.name,
                    visible = true,
                    locked = false,
                    strokes = page.strokes,
                )
            },
            extensions = ext,
        )
    }

    private fun pushUndoSnapshot() {
        undoStack.addLast(HistorySnapshot(pages.toList(), currentPageIdx))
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

    private fun pointInPolygon(x: Int, y: Int, polygon: List<Pair<Int, Int>>): Boolean {
        var inside = false
        var j = polygon.lastIndex
        for (i in polygon.indices) {
            val (xi, yi) = polygon[i]
            val (xj, yj) = polygon[j]
            val intersects = ((yi > y) != (yj > y)) &&
                (x.toDouble() < (xj - xi).toDouble() * (y - yi).toDouble() / (yj - yi).toDouble() + xi.toDouble())
            if (intersects) inside = !inside
            j = i
        }
        return inside
    }

    companion object {
        private const val MAX_HISTORY = 100
    }
}
