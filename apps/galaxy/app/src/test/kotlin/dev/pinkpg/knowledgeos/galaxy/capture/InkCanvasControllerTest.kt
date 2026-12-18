package dev.pinkpg.knowledgeos.galaxy.capture

import dev.pinkpg.knowledgeos.ink.InkSample
import dev.pinkpg.knowledgeos.ink.InkTool
import dev.pinkpg.knowledgeos.ink.decodeInkDocumentV1
import dev.pinkpg.knowledgeos.ink.encode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class InkCanvasControllerTest {
    @Test
    fun drawPenHighlighterWholeStrokeEraseAndUndoRedo() {
        val controller = InkCanvasController()
        controller.activeTool = ActiveEditorTool.Pen
        val penStroke = controller.addStroke(
            listOf(
                InkSample(10_000, 10_000, 0L, 450, 100, 200),
                InkSample(20_000, 10_000, 8_000L, 520, 110, 210),
            ),
        )
        assertNotNull(penStroke)
        assertEquals(InkTool.Pen, penStroke!!.tool)

        controller.activeTool = ActiveEditorTool.Highlighter
        val hlStroke = controller.addStroke(
            listOf(
                InkSample(100_000, 80_000, 16_000L, 600, 200, 300),
                InkSample(130_000, 80_000, 24_000L, 610, 200, 300),
            ),
        )
        assertNotNull(hlStroke)
        assertEquals(InkTool.Highlighter, hlStroke!!.tool)
        assertEquals(2, controller.currentStrokes.size)

        // Whole-stroke erase near first stroke
        val erased = controller.eraseAt(10_500, 10_500, radiusUm = 2_000)
        assertEquals(1, erased)
        assertEquals(1, controller.currentStrokes.size)
        assertEquals(hlStroke.id, controller.currentStrokes.single().id)

        // Undo restores erased pen stroke
        assertTrue(controller.canUndo)
        assertTrue(controller.undo())
        assertEquals(2, controller.currentStrokes.size)

        // Redo re-applies erase
        assertTrue(controller.canRedo)
        assertTrue(controller.redo())
        assertEquals(1, controller.currentStrokes.size)

        // Encoded InkDocumentV1 round-trips cleanly
        val doc = controller.toDocument()
        val decoded = decodeInkDocumentV1(doc.encode())
        assertEquals(doc.id, decoded.id)
        assertEquals(1, decoded.layers.size)
        assertEquals(1, decoded.layers.single().strokes.size)
        assertEquals(24_000L, decoded.durationUs)
        assertFalse(decoded.layers.single().strokes.single().samples.isEmpty())
    }
}
