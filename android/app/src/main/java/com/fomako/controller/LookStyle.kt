package com.fomako.controller

import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.sqrt

/**
 * "Copy a picture's style" for the Android app.
 *
 * A reference photo is measured here (brightness, contrast, saturation, detail,
 * warmth) and turned into the camera picture settings that should reproduce it.
 * This mirrors `src/look.rs` on the desktop — same statistics, same mapping,
 * same neutral values — so a look copied on the phone matches one copied on the
 * PC. The phone has no frame grabber, so it applies the reference's own values
 * once instead of refining over live frames.
 */
internal data class LookStats(
    val luma: Float,
    val contrast: Float,
    val saturation: Float,
    val detail: Float,
    val warmth: Float,
)

internal data class LookSettings(
    val brightness: Int,
    val contrast: Int,
    val saturation: Int,
    val sharpness: Int,
)

/** Longest side the analysis keeps; bigger photos add cost, not accuracy. */
internal const val LOOK_MAX_SIDE = 160

/**
 * Measure an ARGB pixel buffer. [rgb] is row-major, `width * height` entries.
 */
internal fun analyzeLook(rgb: IntArray, width: Int, height: Int): LookStats {
    if (width <= 0 || height <= 0 || rgb.size < width * height) {
        return LookStats(0f, 0f, 0f, 0f, 0f)
    }
    val n = width * height
    var lumaSum = 0f
    var lumaSq = 0f
    var satSum = 0f
    var rSum = 0f
    var bSum = 0f
    val rows = Array(height) { FloatArray(width) }
    for (y in 0 until height) {
        for (x in 0 until width) {
            val px = rgb[y * width + x]
            val r = ((px shr 16) and 0xFF) / 255f
            val g = ((px shr 8) and 0xFF) / 255f
            val b = (px and 0xFF) / 255f
            val luma = 0.299f * r + 0.587f * g + 0.114f * b
            val hi = maxOf(r, g, b)
            val lo = minOf(r, g, b)
            satSum += if (hi > 1e-4f) (hi - lo) / hi else 0f
            lumaSum += luma
            lumaSq += luma * luma
            rSum += r
            bSum += b
            rows[y][x] = luma
        }
    }
    val nf = n.toFloat()
    val luma = lumaSum / nf
    val contrast = sqrt((lumaSq / nf - luma * luma).coerceAtLeast(0f))

    var gradSum = 0f
    for (y in 0 until height) {
        for (x in 0 until width) {
            if (x + 1 < width) gradSum += abs(rows[y][x + 1] - rows[y][x])
            if (y + 1 < height) gradSum += abs(rows[y + 1][x] - rows[y][x])
        }
    }
    val gradN = (width - 1) * height + (height - 1) * width
    val rMean = rSum / nf
    val bMean = bSum / nf
    return LookStats(
        luma = luma,
        contrast = contrast,
        saturation = (satSum / nf).coerceIn(0f, 1f),
        detail = if (gradN > 0) gradSum / gradN.toFloat() else 0f,
        warmth = ((rMean - bMean) / (rMean + bMean + 1e-3f)).coerceIn(-1f, 1f),
    )
}

private fun scale(value: Float, neutralIn: Float, neutralOut: Float, max: Int): Int =
    (value / maxOf(neutralIn, 1e-3f) * neutralOut)
        .roundToInt()
        .coerceIn(0, max)

/**
 * Camera values that should reproduce [stats]. Neutral mapping is the same as
 * the desktop: luma 0.50 → Brightness 7, contrast 0.20 → 7, saturation 0.40 →
 * 4 (100%), detail 0.03 → Sharpness 8.
 */
internal fun estimateLook(stats: LookStats): LookSettings = LookSettings(
    brightness = scale(stats.luma, 0.50f, 7f, 14),
    contrast = scale(stats.contrast, 0.20f, 7f, 14),
    saturation = scale(stats.saturation, 0.40f, 4f, 14),
    sharpness = scale(stats.detail, 0.03f, 8f, 15),
)

/** R/B gain for [stats]'s warmth, around the camera's neutral 32/32. */
internal fun estimateLookGains(stats: LookStats): Pair<Int, Int> {
    val d = (stats.warmth * 120f).roundToInt().coerceIn(-60, 60)
    return Pair((32 + d).coerceIn(0, 255), (32 - d).coerceIn(0, 255))
}

internal fun describeLook(stats: LookStats): String = String.format(
    "brightness %.0f%% · contrast %.0f%% · saturation %.0f%% · detail %.0f%% · warmth %+.0f%%",
    stats.luma * 100f,
    stats.contrast * 100f,
    stats.saturation * 100f,
    stats.detail * 100f,
    stats.warmth * 100f,
)

/** Inverse of [pictureEditValues], so the sliders show what was copied. */
internal fun lookSliderValues(settings: LookSettings): PictureEditValues = PictureEditValues(
    brightness = ((settings.brightness - 7f) / 0.07f).roundToInt().coerceIn(-100, 100),
    contrast = ((settings.contrast - 7f) / 0.07f).roundToInt().coerceIn(-100, 100),
    saturation = ((settings.saturation - 4f) / 0.10f).roundToInt().coerceIn(-100, 100),
    sharpness = ((settings.sharpness - 8f) / 0.07f).roundToInt().coerceIn(-100, 100),
)

/**
 * Send [settings] to the selected camera, and the colour gains when given
 * (that switches white balance to Manual, as on the desktop).
 */
internal fun ControllerState.applyLook(settings: LookSettings, gains: Pair<Int, Int>?) {
    val sliders = lookSliderValues(settings)
    picBright = sliders.brightness
    picContrast = sliders.contrast
    picSat = sliders.saturation
    picSharp = sliders.sharpness
    brightness = settings.brightness
    contrast = settings.contrast
    saturation = settings.saturation
    aperture = settings.sharpness
    sendVisca("Copy style brightness ${settings.brightness}", "brightness", settings.brightness)
    sendVisca("Copy style contrast ${settings.contrast}", "contrast", settings.contrast)
    sendVisca("Copy style saturation ${settings.saturation}", "saturation", settings.saturation)
    sendVisca("Copy style sharpness ${settings.sharpness}", "aperture", settings.sharpness)
    if (gains != null) {
        if (wbMode != 5) {
            wbMode = 5
            sendVisca("Copy style WB Manual", "wb_mode", 5)
        }
        val (r, b) = gains
        rGain = r
        bGain = b
        sendVisca("Copy style R gain $r", "rgain", r)
        sendVisca("Copy style B gain $b", "bgain", b)
    }
    setStatusMsg(
        "Copy style: Bright ${settings.brightness} / Contrast ${settings.contrast} / " +
            "Sat ${settings.saturation} / Sharp ${settings.sharpness}" +
            if (gains != null) " + colour R${gains.first} B${gains.second} (WB Manual)" else ""
    )
}
