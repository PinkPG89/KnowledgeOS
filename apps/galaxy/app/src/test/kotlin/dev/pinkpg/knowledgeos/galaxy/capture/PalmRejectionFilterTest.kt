package dev.pinkpg.knowledgeos.galaxy.capture

import org.junit.Assert.assertEquals
import org.junit.Test

class PalmRejectionFilterTest {
    @Test
    fun stylusOnlyModeAcceptsStylusAndRejectsFinger() {
        val filter = PalmRejectionFilter(stylusOnlyMode = true)

        assertEquals(
            InputDecision.AcceptDraw,
            filter.evaluate(PointerSampleInfo(PointerToolKind.Stylus, touchMajorPx = 4f), nowMs = 100L),
        )
        assertEquals(
            InputDecision.AcceptErase,
            filter.evaluate(PointerSampleInfo(PointerToolKind.StylusEraser, touchMajorPx = 6f), nowMs = 120L),
        )
        assertEquals(
            InputDecision.RejectPalmOrTouch,
            filter.evaluate(PointerSampleInfo(PointerToolKind.Finger, touchMajorPx = 12f), nowMs = 5_000L),
        )
    }

    @Test
    fun suppressesPalmLargeTouchAndPostStylusWindowWhenFingerAllowed() {
        val filter = PalmRejectionFilter(
            stylusOnlyMode = false,
            maxFingerTouchMajorPx = 48f,
            stylusSuppressWindowMs = 1_000L,
        )

        // Stylus hover suppresses finger touch during window
        filter.noteStylusHover(nowMs = 1_000L)
        assertEquals(
            InputDecision.RejectPalmOrTouch,
            filter.evaluate(PointerSampleInfo(PointerToolKind.Finger, touchMajorPx = 16f), nowMs = 1_500L),
        )

        // After window, normal finger passes, but large palm touchMajor and canceled/palm flags are rejected
        assertEquals(
            InputDecision.AcceptDraw,
            filter.evaluate(PointerSampleInfo(PointerToolKind.Finger, touchMajorPx = 16f), nowMs = 2_500L),
        )
        assertEquals(
            InputDecision.RejectPalmOrTouch,
            filter.evaluate(PointerSampleInfo(PointerToolKind.Finger, touchMajorPx = 72f), nowMs = 2_600L),
        )
        assertEquals(
            InputDecision.RejectPalmOrTouch,
            filter.evaluate(
                PointerSampleInfo(PointerToolKind.Stylus, touchMajorPx = 4f, isCanceled = true),
                nowMs = 2_700L,
            ),
        )
        assertEquals(
            InputDecision.RejectPalmOrTouch,
            filter.evaluate(
                PointerSampleInfo(PointerToolKind.Finger, touchMajorPx = 12f, isPalmFlagged = true),
                nowMs = 2_800L,
            ),
        )
    }
}
