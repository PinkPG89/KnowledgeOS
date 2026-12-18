package dev.pinkpg.knowledgeos.galaxy.capture

/**
 * Galaxy Tab S펜 필기 시 손바닥 오입력(palm touch)을 차단하기 위한 결정적 필터입니다.
 */
enum class PointerToolKind {
    Stylus,
    StylusEraser,
    Finger,
    Mouse,
    Other,
}

data class PointerSampleInfo(
    val toolKind: PointerToolKind,
    val touchMajorPx: Float,
    val isPalmFlagged: Boolean = false,
    val isCanceled: Boolean = false,
)

enum class InputDecision {
    AcceptDraw,
    AcceptErase,
    RejectPalmOrTouch,
}

class PalmRejectionFilter(
    var stylusOnlyMode: Boolean = true,
    private val maxFingerTouchMajorPx: Float = 48f,
    private val stylusSuppressWindowMs: Long = 1_200L,
) {
    private var lastStylusActivityMs: Long = Long.MIN_VALUE

    fun evaluate(sample: PointerSampleInfo, nowMs: Long): InputDecision {
        if (sample.isCanceled || sample.isPalmFlagged) {
            return InputDecision.RejectPalmOrTouch
        }
        return when (sample.toolKind) {
            PointerToolKind.Stylus -> {
                lastStylusActivityMs = nowMs
                InputDecision.AcceptDraw
            }
            PointerToolKind.StylusEraser -> {
                lastStylusActivityMs = nowMs
                InputDecision.AcceptErase
            }
            PointerToolKind.Mouse -> InputDecision.AcceptDraw
            PointerToolKind.Finger -> {
                if (stylusOnlyMode) {
                    return InputDecision.RejectPalmOrTouch
                }
                if (sample.touchMajorPx > maxFingerTouchMajorPx) {
                    return InputDecision.RejectPalmOrTouch
                }
                if (lastStylusActivityMs != Long.MIN_VALUE &&
                    (nowMs - lastStylusActivityMs) in 0..stylusSuppressWindowMs
                ) {
                    return InputDecision.RejectPalmOrTouch
                }
                InputDecision.AcceptDraw
            }
            PointerToolKind.Other -> InputDecision.RejectPalmOrTouch
        }
    }

    fun noteStylusHover(nowMs: Long) {
        lastStylusActivityMs = nowMs
    }
}
