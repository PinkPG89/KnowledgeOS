package dev.pinkpg.knowledgeos.galaxy.capture

import dev.pinkpg.knowledgeos.ink.InkSample
import dev.pinkpg.knowledgeos.ink.decodeInkDocumentV1
import dev.pinkpg.knowledgeos.ink.encode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MultiPageAndLassoTest {
    @Test
    fun supportsMultiPageAddSwitchDeleteUndoRedoAndSerializationRoundTrip() {
        val controller = InkCanvasController()
        assertEquals(1, controller.pageCount)
        assertEquals(0, controller.activePageIndex)

        controller.addStroke(
            listOf(
                InkSample(10_000, 10_000, 0L, 500, 0, 0),
                InkSample(20_000, 10_000, 5_000L, 500, 0, 0),
            ),
        )
        controller.setPageRecognizedText(0, "1페이지 회의 요약")

        val page2Index = controller.addPage()
        assertEquals(1, page2Index)
        assertEquals(2, controller.pageCount)
        assertEquals(0, controller.currentStrokes.size)

        controller.addStroke(
            listOf(
                InkSample(30_000, 40_000, 6_000L, 600, 0, 0),
                InkSample(45_000, 40_000, 12_000L, 600, 0, 0),
            ),
        )
        controller.setPageRecognizedText(1, "2페이지 아키텍처 스케치")

        // Round-trip encode/decode preserves both pages and recognized text
        val decoded = decodeInkDocumentV1(controller.toDocument().encode())
        assertEquals(2, decoded.layers.size)
        assertEquals(1, decoded.layers[0].strokes.size)
        assertEquals(1, decoded.layers[1].strokes.size)

        val reloaded = InkCanvasController()
        reloaded.loadDocument(decoded)
        assertEquals(2, reloaded.pageCount)
        assertEquals("1페이지 회의 요약", reloaded.allPages[0].recognizedText)
        assertEquals("2페이지 아키텍처 스케치", reloaded.allPages[1].recognizedText)

        // Delete page 2 and undo restores it cleanly
        assertTrue(reloaded.selectPage(1))
        assertTrue(reloaded.deleteActivePage())
        assertEquals(1, reloaded.pageCount)
        assertFalse(reloaded.deleteActivePage()) // cannot delete last remaining page
        assertTrue(reloaded.undo())
        assertEquals(2, reloaded.pageCount)
        assertEquals(1, reloaded.allPages[1].strokes.size)
    }

    @Test
    fun lassoSelectsMovesAndDeletesTargetedStrokesWithUndo() {
        val controller = InkCanvasController()
        val insideStroke = controller.addStroke(
            listOf(
                InkSample(20_000, 20_000, 0L, 500, 0, 0),
                InkSample(25_000, 25_000, 5_000L, 500, 0, 0),
            ),
        )!!
        val outsideStroke = controller.addStroke(
            listOf(
                InkSample(200_000, 200_000, 10_000L, 500, 0, 0),
                InkSample(210_000, 205_000, 15_000L, 500, 0, 0),
            ),
        )!!

        val lassoBox = listOf(
            10_000 to 10_000,
            40_000 to 10_000,
            40_000 to 40_000,
            10_000 to 40_000,
        )
        val selected = controller.selectStrokesInLasso(lassoBox)
        assertEquals(setOf(insideStroke.id), selected)

        assertEquals(1, controller.moveSelectedStrokes(dxUm = 5_000, dyUm = -2_000))
        val moved = controller.currentStrokes.first { it.id == insideStroke.id }
        assertEquals(25_000, moved.samples[0].xUm)
        assertEquals(18_000, moved.samples[0].yUm)

        // Outside stroke was untouched
        val untouched = controller.currentStrokes.first { it.id == outsideStroke.id }
        assertEquals(200_000, untouched.samples[0].xUm)

        // Delete selected and verify undo restores moved stroke
        assertEquals(1, controller.deleteSelectedStrokes())
        assertEquals(1, controller.currentStrokes.size)
        assertTrue(controller.undo())
        assertEquals(2, controller.currentStrokes.size)
    }

    @Test
    fun lassoGestureSessionSelectsAndDragsWithoutCreatingInkStrokes() {
        val controller = InkCanvasController()
        controller.activeTool = ActiveEditorTool.Lasso
        val target = controller.addStroke(
            listOf(
                InkSample(25_000, 25_000, 0L, 500, 0, 0),
                InkSample(30_000, 30_000, 5_000L, 500, 0, 0),
            ),
        )!!
        val untouched = controller.addStroke(
            listOf(
                InkSample(250_000, 200_000, 10_000L, 500, 0, 0),
                InkSample(260_000, 210_000, 15_000L, 500, 0, 0),
            ),
        )!!
        assertEquals(2, controller.currentStrokes.size)

        val session = LassoGestureSession(controller)
        // 1. Draw lasso polygon around target stroke
        session.begin(15_000, 15_000)
        assertEquals(LassoMode.DrawingPolygon, session.mode)
        session.move(45_000, 15_000)
        session.move(45_000, 45_000)
        session.move(15_000, 45_000)
        val mutatedOnSelect = session.finish()
        assertFalse(mutatedOnSelect)
        // Lasso line itself is NOT committed as an ink stroke
        assertEquals(2, controller.currentStrokes.size)
        assertEquals(setOf(target.id), controller.selectedStrokeIds)

        // 2. Drag inside selected bounds moves target stroke as one undoable step
        session.begin(28_000, 28_000)
        assertEquals(LassoMode.DraggingSelection, session.mode)
        session.move(38_000, 33_000)
        assertEquals(10_000, session.dragDeltaXUm)
        assertEquals(5_000, session.dragDeltaYUm)
        val mutatedOnDrag = session.finish()
        assertTrue(mutatedOnDrag)
        assertEquals(2, controller.currentStrokes.size)

        val moved = controller.currentStrokes.first { it.id == target.id }
        assertEquals(35_000, moved.samples[0].xUm)
        assertEquals(30_000, moved.samples[0].yUm)
        val stillUntouched = controller.currentStrokes.first { it.id == untouched.id }
        assertEquals(250_000, stillUntouched.samples[0].xUm)

        // 3. Single undo reverts the drag cleanly
        assertTrue(controller.undo())
        val reverted = controller.currentStrokes.first { it.id == target.id }
        assertEquals(25_000, reverted.samples[0].xUm)
        assertEquals(25_000, reverted.samples[0].yUm)

        // 4. Dragging past canvas boundary clamps uniformly without distorting stroke geometry
        controller.selectStrokesInLasso(listOf(15_000 to 15_000, 45_000 to 15_000, 45_000 to 45_000, 15_000 to 45_000))
        controller.moveSelectedStrokes(dxUm = -100_000, dyUm = -100_000)
        val clamped = controller.currentStrokes.first { it.id == target.id }
        assertEquals(0, clamped.samples[0].xUm)
        assertEquals(5_000, clamped.samples[1].xUm)
        assertEquals(0, clamped.samples[0].yUm)
        assertEquals(5_000, clamped.samples[1].yUm)
    }
}
