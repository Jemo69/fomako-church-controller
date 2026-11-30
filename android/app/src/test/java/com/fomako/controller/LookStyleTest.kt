package com.fomako.controller

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class LookStyleTest {
    private fun solid(r: Int, g: Int, b: Int, size: Int = 32): Pair<IntArray, Int> {
        val argb = (0xFF shl 24) or (r shl 16) or (g shl 8) or b
        return Pair(IntArray(size * size) { argb }, size)
    }

    @Test
    fun blackAndWhiteReflectBrightness() {
        val (darkPx, darkN) = solid(10, 10, 10)
        val (lightPx, lightN) = solid(240, 240, 240)
        val dark = analyzeLook(darkPx, darkN, darkN)
        val light = analyzeLook(lightPx, lightN, lightN)
        assertTrue("dark luma ${dark.luma}", dark.luma < 0.1f)
        assertTrue("light luma ${light.luma}", light.luma > 0.9f)
        assertTrue("flat pictures have no contrast", dark.contrast < 0.02f)
    }

    @Test
    fun saturatedRedIsMoreSaturatedAndWarmerThanGray() {
        val (redPx, redN) = solid(220, 20, 20)
        val (grayPx, grayN) = solid(120, 120, 120)
        val red = analyzeLook(redPx, redN, redN)
        val gray = analyzeLook(grayPx, grayN, grayN)
        assertTrue("red sat ${red.saturation}", red.saturation > 0.5f)
        assertTrue("gray sat ${gray.saturation}", gray.saturation < 0.02f)
        assertTrue("red warmth ${red.warmth}", red.warmth > 0.5f)
        assertTrue("gray warmth ${gray.warmth}", kotlin.math.abs(gray.warmth) < 0.02f)
    }

    @Test
    fun checkerboardHasMoreDetailThanFlat() {
        val size = 32
        val checker = IntArray(size * size) { i ->
            val x = i % size
            val y = i / size
            val v = if ((x / 4 + y / 4) % 2 == 0) 230 else 20
            (0xFF shl 24) or (v shl 16) or (v shl 8) or v
        }
        val (flatPx, flatN) = solid(120, 120, 120, size)
        val busy = analyzeLook(checker, size, size)
        val flat = analyzeLook(flatPx, flatN, flatN)
        assertTrue("busy detail ${busy.detail} vs flat ${flat.detail}", busy.detail > flat.detail * 10f)
    }

    @Test
    fun estimateLandsOnNeutralValuesForATypicalPicture() {
        val typical = LookStats(luma = 0.50f, contrast = 0.20f, saturation = 0.40f, detail = 0.03f, warmth = 0f)
        assertEquals(LookSettings(7, 7, 4, 8), estimateLook(typical))
        assertEquals(Pair(32, 32), estimateLookGains(typical))
    }

    @Test
    fun estimateFollowsADarkFlatPicture() {
        val dark = LookStats(luma = 0.12f, contrast = 0.04f, saturation = 0.05f, detail = 0.004f, warmth = -0.2f)
        val got = estimateLook(dark)
        assertTrue(got.brightness < 3)
        assertTrue(got.contrast < 3)
        assertTrue(got.saturation < 2)
        assertTrue(got.sharpness < 3)
        val (r, b) = estimateLookGains(dark)
        assertTrue("cool picture should lower R and raise B ($r,$b)", r < 32 && b > 32)
    }

    @Test
    fun estimateFollowsABrightBusyPicture() {
        val bright = LookStats(luma = 0.88f, contrast = 0.42f, saturation = 0.85f, detail = 0.09f, warmth = 0.25f)
        val got = estimateLook(bright)
        assertTrue(got.brightness > 11)
        assertTrue(got.contrast > 11)
        assertTrue(got.saturation > 7)
        assertTrue(got.sharpness > 12)
        val (r, b) = estimateLookGains(bright)
        assertTrue("warm picture should raise R and lower B ($r,$b)", r > 32 && b < 32)
    }

    @Test
    fun slidersInvertTheAppliedValues() {
        val values = pictureEditValues(-50, 20, 30, -10)
        val sliders = lookSliderValues(LookSettings(values.brightness, values.contrast, values.saturation, values.sharpness))
        // Round-tripping through the coarse camera ranges stays close.
        assertTrue(kotlin.math.abs(sliders.brightness - (-50)) <= 8)
        assertTrue(kotlin.math.abs(sliders.contrast - 20) <= 8)
        assertTrue(kotlin.math.abs(sliders.saturation - 30) <= 6)
        assertTrue(kotlin.math.abs(sliders.sharpness - (-10)) <= 8)
    }
}
