package dev.pinkpg.knowledgeos.galaxy.capture

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class InkCoordinateMapperTest {
    private val mapper = InkCoordinateMapper()

    @Test
    fun pxToUmAndBackPreservesCoordinates() {
        val (xUm, yUm) = mapper.pxToUm(
            xPx = 420f,
            yPx = 297f,
            viewWidthPx = 840f,
            viewHeightPx = 594f,
        )
        assertEquals(210_000, xUm)
        assertEquals(148_500, yUm)

        val (xPx, yPx) = mapper.umToPx(xUm, yUm, 840f, 594f)
        assertEquals(420f, xPx, 0.01f)
        assertEquals(297f, yPx, 0.01f)
    }

    @Test
    fun clampsOverscanAndNormalizesMonotonicElapsedAndSensorBounds() {
        val sample = mapper.toSample(
            xPx = 100_000f,
            yPx = -100_000f,
            viewWidthPx = 1000f,
            viewHeightPx = 1000f,
            elapsedUs = 500L,
            previousElapsedUs = 1_200L,
            pressure = 1.8f,
            tiltRad = 2.5f,
            orientationRad = -4.0f,
        )

        assertEquals(InkCoordinateMapper.DEFAULT_CANVAS.widthUm + InkCoordinateMapper.MAX_OVERSCAN_UM, sample.xUm)
        assertEquals(-InkCoordinateMapper.MAX_OVERSCAN_UM, sample.yUm)
        assertEquals(1_200L, sample.elapsedUs)
        assertEquals(1_000, sample.pressureMilli)
        assertEquals(InkCoordinateMapper.MAX_TILT_MILLIRAD, sample.tiltMillirad)
        assertTrue(sample.orientationMillirad in 0..InkCoordinateMapper.MAX_ORIENTATION_MILLIRAD)
    }
}
