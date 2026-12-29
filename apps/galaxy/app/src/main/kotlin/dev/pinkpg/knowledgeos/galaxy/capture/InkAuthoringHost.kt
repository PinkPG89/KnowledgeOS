package dev.pinkpg.knowledgeos.galaxy.capture

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.pdf.PdfRenderer
import android.os.Build
import android.os.ParcelFileDescriptor
import android.util.Log
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout
import androidx.ink.authoring.InProgressStrokeId
import androidx.ink.authoring.InProgressStrokesFinishedListener
import androidx.ink.authoring.InProgressStrokesView
import androidx.ink.brush.Brush
import androidx.ink.brush.StockBrushes
import androidx.ink.strokes.Stroke
import androidx.ink.strokes.StrokeInput
import dev.pinkpg.knowledgeos.ink.InkBrush
import dev.pinkpg.knowledgeos.ink.InkSample
import dev.pinkpg.knowledgeos.ink.InkStroke
import dev.pinkpg.knowledgeos.ink.InkTool
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.max
import kotlin.math.min

/**
 * Jetpack Ink 1.0.0의 저지연 `InProgressStrokesView`와 커밋된 `InkDocumentV1` 캔버스를 결합한
 * 다중 페이지 필기·올가미·PDF 배경 호스트 뷰입니다.
 */
class InkAuthoringHost(
    context: Context,
    private val controller: InkCanvasController,
    private val palmFilter: PalmRejectionFilter,
    private val mapper: InkCoordinateMapper = InkCoordinateMapper(controller.canvas),
    private val onStrokesChanged: () -> Unit,
    private val onSelectionChanged: () -> Unit = {},
    private val onPdfRenderError: (String) -> Unit = {},
) : FrameLayout(context) {

    private data class ActiveStrokeSession(
        val strokeId: InProgressStrokeId,
        val tool: InkTool,
        val brush: InkBrush,
    )

    private val lassoSession = LassoGestureSession(controller)
    private val committedView = CommittedInkCanvasView(context, controller, mapper, lassoSession)
    private val inProgressStrokesView = InProgressStrokesView(context)
    private val activePointers = mutableMapOf<Int, ActiveStrokeSession>()
    private val pendingStrokeMeta = mutableMapOf<InProgressStrokeId, Pair<InkTool, InkBrush>>()
    private val erasingPointers = mutableSetOf<Int>()
    private var lassoPointerId: Int? = null

    private var boundPdfFile: File? = null
    private var boundPdfPageIndex: Int = -1
    private var renderedPdfBitmap: Bitmap? = null
    private val pdfRenderGeneration = AtomicLong(0L)
    private val pdfRenderExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "kos-pdf-render").apply { isDaemon = true }
    }

    private val finishedListener = object : InProgressStrokesFinishedListener {
        override fun onStrokesFinished(strokes: Map<InProgressStrokeId, Stroke>) {
            handleFinishedStrokes(strokes)
        }
    }

    init {
        setBackgroundColor(parseRgbaHexToArgb(controller.canvas.background))
        addView(
            committedView,
            LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT),
        )
        addView(
            inProgressStrokesView,
            LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT),
        )
        inProgressStrokesView.addFinishedStrokesListener(finishedListener)
        isClickable = true
        isFocusable = true
    }

    fun setBackgroundPdf(file: File?, pageIndex: Int) {
        if (boundPdfFile == file && boundPdfPageIndex == pageIndex) {
            return
        }
        boundPdfFile = file
        boundPdfPageIndex = pageIndex
        renderPdfPageBackground()
        committedView.invalidate()
    }

    fun refreshCommittedCanvas() {
        if (boundPdfFile != null && boundPdfPageIndex != controller.activePageIndex) {
            boundPdfPageIndex = controller.activePageIndex
            renderPdfPageBackground()
        }
        committedView.invalidate()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (boundPdfFile != null && w > 0 && h > 0) {
            renderPdfPageBackground()
        }
    }

    override fun onDetachedFromWindow() {
        inProgressStrokesView.removeFinishedStrokesListener(finishedListener)
        pdfRenderGeneration.incrementAndGet()
        boundPdfPageIndex = -1
        clearPdfBitmap()
        super.onDetachedFromWindow()
    }

    private fun clearPdfBitmap() {
        renderedPdfBitmap?.recycle()
        renderedPdfBitmap = null
        committedView.pdfBackground = null
    }

    private fun renderPdfPageBackground() {
        val gen = pdfRenderGeneration.incrementAndGet()
        clearPdfBitmap()
        val file = boundPdfFile ?: return
        val requestedPage = boundPdfPageIndex
        if (requestedPage < 0) return
        val targetW = width.coerceAtLeast(1024).coerceAtMost(2400)
        pdfRenderExecutor.execute {
            if (pdfRenderGeneration.get() != gen) return@execute
            if (!file.isFile) {
                post {
                    if (pdfRenderGeneration.get() == gen) {
                        onPdfRenderError("원본 PDF 파일을 찾을 수 없습니다: ${file.name}")
                    }
                }
                return@execute
            }
            try {
                var rendered: Bitmap? = null
                ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY).use { pfd ->
                    PdfRenderer(pfd).use { renderer ->
                        // Extra pages beyond original PDF page count stay blank note paper.
                        if (requestedPage !in 0 until renderer.pageCount) return@use
                        renderer.openPage(requestedPage).use { page ->
                            val aspect = page.height.toFloat() / max(1, page.width).toFloat()
                            val bmpH = max(1, (targetW * aspect).toInt()).coerceAtMost(2400)
                            val bitmap = Bitmap.createBitmap(targetW, bmpH, Bitmap.Config.ARGB_8888)
                            bitmap.eraseColor(Color.WHITE)
                            page.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                            rendered = bitmap
                        }
                    }
                }
                val resultBitmap = rendered
                post {
                    if (pdfRenderGeneration.get() != gen) {
                        resultBitmap?.recycle()
                        return@post
                    }
                    clearPdfBitmap()
                    renderedPdfBitmap = resultBitmap
                    committedView.pdfBackground = resultBitmap
                    committedView.invalidate()
                }
            } catch (err: Exception) {
                Log.w(TAG, "Failed to render preserved PDF page $requestedPage", err)
                post {
                    if (pdfRenderGeneration.get() == gen) {
                        onPdfRenderError("원본 PDF 페이지 렌더링 실패: ${err.message ?: err.javaClass.simpleName}")
                    }
                }
            }
        }
    }

    override fun onHoverEvent(event: MotionEvent): Boolean {
        val toolType = event.getToolType(0)
        if (toolType == MotionEvent.TOOL_TYPE_STYLUS || toolType == MotionEvent.TOOL_TYPE_ERASER) {
            palmFilter.noteStylusHover(event.eventTime)
        }
        return super.onHoverEvent(event)
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        val actionMasked = event.actionMasked
        val actionIndex = event.actionIndex

        when (actionMasked) {
            MotionEvent.ACTION_DOWN,
            MotionEvent.ACTION_POINTER_DOWN,
            -> {
                val pointerId = event.getPointerId(actionIndex)
                val decision = palmFilter.evaluate(toPointerSampleInfo(event, actionIndex), event.eventTime)
                when (decision) {
                    InputDecision.RejectPalmOrTouch -> return true
                    InputDecision.AcceptErase -> {
                        erasingPointers.add(pointerId)
                        eraseAtPointer(event, actionIndex)
                        return true
                    }
                    InputDecision.AcceptDraw -> {
                        when (controller.activeTool) {
                            ActiveEditorTool.Eraser -> {
                                erasingPointers.add(pointerId)
                                eraseAtPointer(event, actionIndex)
                                return true
                            }
                            ActiveEditorTool.Lasso -> {
                                if (lassoPointerId == null && width > 0 && height > 0) {
                                    val (xUm, yUm) = mapper.pxToUm(
                                        xPx = event.getX(actionIndex),
                                        yPx = event.getY(actionIndex),
                                        viewWidthPx = width.toFloat(),
                                        viewHeightPx = height.toFloat(),
                                    )
                                    lassoPointerId = pointerId
                                    lassoSession.begin(xUm, yUm)
                                    committedView.invalidate()
                                }
                                return true
                            }
                            ActiveEditorTool.Pen,
                            ActiveEditorTool.Highlighter,
                            -> {
                                val inkTool = controller.currentInkTool()
                                val inkBrush = controller.currentBrush()
                                val jetpackBrush = buildJetpackBrush(inkTool, inkBrush)
                                val strokeId = inProgressStrokesView.startStroke(
                                    event = event,
                                    pointerId = pointerId,
                                    brush = jetpackBrush,
                                )
                                activePointers[pointerId] = ActiveStrokeSession(strokeId, inkTool, inkBrush)
                                pendingStrokeMeta[strokeId] = inkTool to inkBrush
                                return true
                            }
                        }
                    }
                }
            }

            MotionEvent.ACTION_MOVE -> {
                for (i in 0 until event.pointerCount) {
                    val pointerId = event.getPointerId(i)
                    val info = toPointerSampleInfo(event, i)
                    val decision = palmFilter.evaluate(info, event.eventTime)
                    if (decision == InputDecision.RejectPalmOrTouch) {
                        cancelActivePointer(pointerId, event)
                        erasingPointers.remove(pointerId)
                        if (lassoPointerId == pointerId) {
                            lassoPointerId = null
                            lassoSession.cancel()
                            committedView.invalidate()
                        }
                        continue
                    }
                    if (erasingPointers.contains(pointerId)) {
                        eraseAtPointer(event, i)
                        continue
                    }
                    if (lassoPointerId == pointerId && width > 0 && height > 0) {
                        val (xUm, yUm) = mapper.pxToUm(
                            xPx = event.getX(i),
                            yPx = event.getY(i),
                            viewWidthPx = width.toFloat(),
                            viewHeightPx = height.toFloat(),
                        )
                        lassoSession.move(xUm, yUm)
                        committedView.invalidate()
                        continue
                    }
                    val session = activePointers[pointerId] ?: continue
                    inProgressStrokesView.addToStroke(
                        event = event,
                        pointerId = pointerId,
                        strokeId = session.strokeId,
                        prediction = null,
                    )
                }
                return true
            }

            MotionEvent.ACTION_UP,
            MotionEvent.ACTION_POINTER_UP,
            -> {
                val pointerId = event.getPointerId(actionIndex)
                if (erasingPointers.remove(pointerId)) {
                    eraseAtPointer(event, actionIndex)
                    return true
                }
                if (lassoPointerId == pointerId) {
                    lassoPointerId = null
                    if (isFlagCanceled(event)) {
                        lassoSession.cancel()
                    } else {
                        val mutated = lassoSession.finish()
                        if (mutated) {
                            onStrokesChanged()
                        } else {
                            onSelectionChanged()
                        }
                    }
                    committedView.invalidate()
                    return true
                }
                val session = activePointers.remove(pointerId) ?: return true
                val isCanceled = isFlagCanceled(event)
                if (isCanceled) {
                    pendingStrokeMeta.remove(session.strokeId)
                    inProgressStrokesView.cancelStroke(session.strokeId, event)
                } else {
                    inProgressStrokesView.finishStroke(event, pointerId, session.strokeId)
                }
                return true
            }

            MotionEvent.ACTION_CANCEL -> {
                val pointerIds = activePointers.keys.toList()
                for (pointerId in pointerIds) {
                    cancelActivePointer(pointerId, event)
                }
                erasingPointers.clear()
                if (lassoPointerId != null) {
                    lassoPointerId = null
                    lassoSession.cancel()
                    committedView.invalidate()
                }
                return true
            }
        }
        return super.onTouchEvent(event)
    }

    private fun cancelActivePointer(pointerId: Int, event: MotionEvent) {
        val session = activePointers.remove(pointerId) ?: return
        pendingStrokeMeta.remove(session.strokeId)
        inProgressStrokesView.cancelStroke(session.strokeId, event)
    }

    private fun eraseAtPointer(event: MotionEvent, pointerIndex: Int) {
        if (width <= 0 || height <= 0) return
        val (xUm, yUm) = mapper.pxToUm(
            xPx = event.getX(pointerIndex),
            yPx = event.getY(pointerIndex),
            viewWidthPx = width.toFloat(),
            viewHeightPx = height.toFloat(),
        )
        val erased = controller.eraseAt(xUm, yUm)
        if (erased > 0) {
            committedView.invalidate()
            onStrokesChanged()
        }
    }

    private fun handleFinishedStrokes(finishedStrokes: Map<InProgressStrokeId, Stroke>) {
        if (finishedStrokes.isEmpty()) return
        val viewW = max(1f, width.toFloat())
        val viewH = max(1f, height.toFloat())
        var changed = false

        for ((strokeId, stroke) in finishedStrokes) {
            val (tool, brush) = pendingStrokeMeta.remove(strokeId)
                ?: (controller.currentInkTool() to controller.currentBrush())
            val samples = extractSamples(stroke, viewW, viewH)
            if (samples.isNotEmpty()) {
                controller.addStroke(samples = samples, tool = tool, brush = brush)
                changed = true
            }
        }

        if (changed) {
            committedView.invalidate()
            onStrokesChanged()
        }
        inProgressStrokesView.removeFinishedStrokes(finishedStrokes.keys)
    }

    private fun extractSamples(stroke: Stroke, viewW: Float, viewH: Float): List<InkSample> {
        val batch = stroke.inputs
        val count = batch.size
        if (count <= 0) return emptyList()
        val scratch = StrokeInput()
        val result = ArrayList<InkSample>(count)
        var prevElapsedUs: Long? = null

        for (i in 0 until count) {
            batch.populate(i, scratch)
            val elapsedUs = (scratch.elapsedTimeMillis.coerceAtLeast(0L)) * 1_000L
            val pressure = if (scratch.hasPressure) scratch.pressure else 0.5f
            val tiltRad = if (scratch.hasTilt) scratch.tiltRadians else 0f
            val orientationRad = if (scratch.hasOrientation) scratch.orientationRadians else 0f
            val sample = mapper.toSample(
                xPx = scratch.x,
                yPx = scratch.y,
                viewWidthPx = viewW,
                viewHeightPx = viewH,
                elapsedUs = elapsedUs,
                previousElapsedUs = prevElapsedUs,
                pressure = pressure,
                tiltRad = tiltRad,
                orientationRad = orientationRad,
            )
            prevElapsedUs = sample.elapsedUs
            result.add(sample)
        }
        return result
    }

    private fun buildJetpackBrush(tool: InkTool, inkBrush: InkBrush): Brush {
        val argb = parseRgbaHexToArgb(inkBrush.color)
        val viewW = max(1f, width.toFloat())
        val sizePx = ((inkBrush.sizeUm.toFloat() / controller.canvas.widthUm.toFloat()) * viewW)
            .coerceIn(2f, 64f)
        val family = when (tool) {
            InkTool.Pen -> StockBrushes.pressurePen()
            InkTool.Highlighter -> StockBrushes.highlighter()
        }
        return Brush.createWithColorIntArgb(
            family = family,
            colorIntArgb = argb,
            size = sizePx,
            epsilon = 0.1f,
        )
    }

    private fun toPointerSampleInfo(event: MotionEvent, pointerIndex: Int): PointerSampleInfo {
        val toolKind = when (event.getToolType(pointerIndex)) {
            MotionEvent.TOOL_TYPE_STYLUS -> PointerToolKind.Stylus
            MotionEvent.TOOL_TYPE_ERASER -> PointerToolKind.StylusEraser
            MotionEvent.TOOL_TYPE_FINGER -> PointerToolKind.Finger
            MotionEvent.TOOL_TYPE_MOUSE -> PointerToolKind.Mouse
            else -> PointerToolKind.Other
        }
        return PointerSampleInfo(
            toolKind = toolKind,
            touchMajorPx = event.getTouchMajor(pointerIndex),
            isPalmFlagged = false,
            isCanceled = isFlagCanceled(event),
        )
    }

    private fun isFlagCanceled(event: MotionEvent): Boolean {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            (event.flags and MotionEvent.FLAG_CANCELED) != 0
    }

    private class CommittedInkCanvasView(
        context: Context,
        private val controller: InkCanvasController,
        private val mapper: InkCoordinateMapper,
        private val lassoSession: LassoGestureSession,
    ) : View(context) {
        var pdfBackground: Bitmap? = null

        private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        private val dotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
        }
        private val gridPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.argb(24, 15, 23, 42)
            strokeWidth = 1f
        }
        private val lassoPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            color = Color.rgb(16, 185, 129)
            strokeWidth = 3f
            pathEffect = DashPathEffect(floatArrayOf(12f, 8f), 0f)
        }
        private val selectionBoxPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            color = Color.rgb(37, 99, 235)
            strokeWidth = 2.5f
            pathEffect = DashPathEffect(floatArrayOf(10f, 6f), 0f)
        }
        private val selectionFillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = Color.argb(28, 37, 99, 235)
        }
        private val path = Path()
        private val lassoPath = Path()
        private val dstRect = Rect()

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val w = width.toFloat()
            val h = height.toFloat()
            if (w <= 0f || h <= 0f) return

            val bg = pdfBackground
            if (bg != null && !bg.isRecycled && bg.width > 0 && bg.height > 0) {
                // Fit PDF page inside canvas preserving native aspect ratio (letterbox, no stretch).
                val scale = min(w / bg.width.toFloat(), h / bg.height.toFloat())
                val drawW = (bg.width * scale).toInt()
                val drawH = (bg.height * scale).toInt()
                val left = ((width - drawW) / 2).coerceAtLeast(0)
                val top = ((height - drawH) / 2).coerceAtLeast(0)
                dstRect.set(left, top, left + drawW, top + drawH)
                canvas.drawBitmap(bg, null, dstRect, null)
            } else {
                drawSubtleNoteLines(canvas, w, h)
            }

            val selected = controller.selectedStrokeIds
            val dragging = lassoSession.mode == LassoMode.DraggingSelection
            val dragDx = if (dragging) lassoSession.dragDeltaXUm else 0
            val dragDy = if (dragging) lassoSession.dragDeltaYUm else 0

            for (stroke in controller.currentStrokes) {
                val isSelected = stroke.id in selected
                drawCommittedStroke(
                    canvas = canvas,
                    stroke = stroke,
                    w = w,
                    h = h,
                    offsetXUm = if (isSelected) dragDx else 0,
                    offsetYUm = if (isSelected) dragDy else 0,
                )
            }

            controller.selectedBoundsUm()?.let { bounds ->
                val (left, top) = mapper.umToPx(bounds.minX + dragDx, bounds.minY + dragDy, w, h)
                val (right, bottom) = mapper.umToPx(bounds.maxX + dragDx, bounds.maxY + dragDy, w, h)
                val pad = 8f
                canvas.drawRect(left - pad, top - pad, right + pad, bottom + pad, selectionFillPaint)
                canvas.drawRect(left - pad, top - pad, right + pad, bottom + pad, selectionBoxPaint)
            }

            val poly = lassoSession.activePolygonUm
            if (lassoSession.mode == LassoMode.DrawingPolygon && poly.size >= 2) {
                lassoPath.reset()
                val (sx, sy) = mapper.umToPx(poly[0].first, poly[0].second, w, h)
                lassoPath.moveTo(sx, sy)
                for (i in 1 until poly.size) {
                    val (px, py) = mapper.umToPx(poly[i].first, poly[i].second, w, h)
                    lassoPath.lineTo(px, py)
                }
                canvas.drawPath(lassoPath, lassoPaint)
            }
        }

        private fun drawSubtleNoteLines(canvas: Canvas, w: Float, h: Float) {
            val stepPx = h / 18f
            var y = stepPx
            while (y < h) {
                canvas.drawLine(0f, y, w, y, gridPaint)
                y += stepPx
            }
        }

        private fun drawCommittedStroke(
            canvas: Canvas,
            stroke: InkStroke,
            w: Float,
            h: Float,
            offsetXUm: Int,
            offsetYUm: Int,
        ) {
            if (stroke.samples.isEmpty()) return
            val argb = parseRgbaHexToArgb(stroke.brush.color)
            val widthPx = ((stroke.brush.sizeUm.toFloat() / controller.canvas.widthUm.toFloat()) * w)
                .coerceIn(1.5f, 64f)

            if (stroke.samples.size == 1) {
                val (x, y) = mapper.umToPx(
                    stroke.samples[0].xUm + offsetXUm,
                    stroke.samples[0].yUm + offsetYUm,
                    w,
                    h,
                )
                dotPaint.color = argb
                canvas.drawCircle(x, y, widthPx / 2f, dotPaint)
                return
            }

            strokePaint.color = argb
            strokePaint.strokeWidth = widthPx
            strokePaint.strokeCap = when (stroke.tool) {
                InkTool.Pen -> Paint.Cap.ROUND
                InkTool.Highlighter -> Paint.Cap.SQUARE
            }

            path.reset()
            val (startX, startY) = mapper.umToPx(
                stroke.samples[0].xUm + offsetXUm,
                stroke.samples[0].yUm + offsetYUm,
                w,
                h,
            )
            path.moveTo(startX, startY)
            for (i in 1 until stroke.samples.size) {
                val (x, y) = mapper.umToPx(
                    stroke.samples[i].xUm + offsetXUm,
                    stroke.samples[i].yUm + offsetYUm,
                    w,
                    h,
                )
                path.lineTo(x, y)
            }
            canvas.drawPath(path, strokePaint)
        }
    }

    companion object {
        private const val TAG = "InkAuthoringHost"

        /** `#rrggbbaa` 형식의 Ink v1 색상을 Android ARGB Int로 변환합니다. */
        fun parseRgbaHexToArgb(rgbaHex: String): Int {
            val clean = rgbaHex.removePrefix("#")
            if (clean.length != 8) return Color.BLACK
            val r = clean.substring(0, 2).toInt(16)
            val g = clean.substring(2, 4).toInt(16)
            val b = clean.substring(4, 6).toInt(16)
            val a = clean.substring(6, 8).toInt(16)
            return Color.argb(a, r, g, b)
        }
    }
}
