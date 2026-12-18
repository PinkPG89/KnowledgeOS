package dev.pinkpg.knowledgeos.galaxy.capture

import dev.pinkpg.knowledgeos.ink.InkCanvas
import dev.pinkpg.knowledgeos.ink.InkSample
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * 화면 픽셀 좌표와 KnowledgeOS Ink v1 고정소수점 micrometre(um) 좌표 사이의 결정적 변환기입니다.
 */
class InkCoordinateMapper(
    val canvas: InkCanvas = DEFAULT_CANVAS,
) {
    fun pxToUm(xPx: Float, yPx: Float, viewWidthPx: Float, viewHeightPx: Float): Pair<Int, Int> {
        val safeWidth = viewWidthPx.coerceAtLeast(1f)
        val safeHeight = viewHeightPx.coerceAtLeast(1f)
        val rawX = ((xPx / safeWidth) * canvas.widthUm).roundToInt()
        val rawY = ((yPx / safeHeight) * canvas.heightUm).roundToInt()
        val xUm = rawX.coerceIn(-MAX_OVERSCAN_UM, canvas.widthUm + MAX_OVERSCAN_UM)
        val yUm = rawY.coerceIn(-MAX_OVERSCAN_UM, canvas.heightUm + MAX_OVERSCAN_UM)
        return xUm to yUm
    }

    fun umToPx(xUm: Int, yUm: Int, viewWidthPx: Float, viewHeightPx: Float): Pair<Float, Float> {
        val xPx = (xUm.toFloat() / canvas.widthUm.toFloat()) * viewWidthPx
        val yPx = (yUm.toFloat() / canvas.heightUm.toFloat()) * viewHeightPx
        return xPx to yPx
    }

    fun toSample(
        xPx: Float,
        yPx: Float,
        viewWidthPx: Float,
        viewHeightPx: Float,
        elapsedUs: Long,
        previousElapsedUs: Long?,
        pressure: Float,
        tiltRad: Float,
        orientationRad: Float,
    ): InkSample {
        val (xUm, yUm) = pxToUm(xPx, yPx, viewWidthPx, viewHeightPx)
        val safeElapsed = maxOf(0L, elapsedUs, previousElapsedUs ?: 0L)
        val pressureMilli = (pressure.coerceIn(0f, 1f) * 1000f).roundToInt().coerceIn(0, 1000)
        val tiltMillirad = (abs(tiltRad) * 1000f).roundToInt().coerceIn(0, MAX_TILT_MILLIRAD)
        val normalizedOrientation = normalizeOrientationRad(orientationRad)
        val orientationMillirad =
            (normalizedOrientation * 1000f).roundToInt().coerceIn(0, MAX_ORIENTATION_MILLIRAD)

        return InkSample(
            xUm = xUm,
            yUm = yUm,
            elapsedUs = safeElapsed,
            pressureMilli = pressureMilli,
            tiltMillirad = tiltMillirad,
            orientationMillirad = orientationMillirad,
        )
    }

    private fun normalizeOrientationRad(rad: Float): Float {
        if (!rad.isFinite()) return 0f
        val absVal = abs(rad) % PI.toFloat()
        return absVal.coerceIn(0f, PI.toFloat())
    }

    companion object {
        val DEFAULT_CANVAS = InkCanvas(
            widthUm = 420_000,
            heightUm = 297_000,
            background = "#ffffffff",
        )
        const val MAX_OVERSCAN_UM = 1_000_000
        const val MAX_TILT_MILLIRAD = 1_571
        const val MAX_ORIENTATION_MILLIRAD = 3_142
    }
}
