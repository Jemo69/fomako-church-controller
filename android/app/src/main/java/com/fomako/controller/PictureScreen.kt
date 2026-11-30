package com.fomako.controller

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlin.math.roundToInt

private fun adjustColor(r: Float, g: Float, b: Float, bright: Int, contrast: Int, sat: Int): Color {
    val br = bright / 100f * 0.35f
    val co = 1f + contrast / 100f * 0.8f
    val sa = (1f + sat / 100f * 0.9f).coerceIn(0f, 2.5f)
    val rr = ((r - 0.5f) * co + 0.5f + br).coerceIn(0f, 1f)
    val gg = ((g - 0.5f) * co + 0.5f + br).coerceIn(0f, 1f)
    val bb = ((b - 0.5f) * co + 0.5f + br).coerceIn(0f, 1f)
    val l = 0.299f * rr + 0.587f * gg + 0.114f * bb
    return Color(
        red = (l + (rr - l) * sa).coerceIn(0f, 1f),
        green = (l + (gg - l) * sa).coerceIn(0f, 1f),
        blue = (l + (bb - l) * sa).coerceIn(0f, 1f),
        alpha = 1f
    )
}

@Composable
fun PictureScreen(state: ControllerState) {
    Text(
        text = "Picture Edit — copy a photo's look, then fine-tune",
        style = MaterialTheme.typography.titleMedium,
        fontWeight = FontWeight.SemiBold,
    )
    Text(
        text = "Copy a picture's style applies a photo's brightness, contrast, colour and sharpness to the camera. The sliders below fine-tune it, and Apply sends Brightness/Contrast/Saturation/Sharpness (VISCA A1/A2/49/42).",
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )

    LivePreviewCard(state)

    CopyStyleCard(state)

    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            SectionHeading("Adjust")
            PictureSlider("Brightness", state.picBright) { state.picBright = it }
            PictureSlider("Contrast", state.picContrast) { state.picContrast = it }
            PictureSlider("Saturation", state.picSat) { state.picSat = it }
            PictureSlider("Sharpness", state.picSharp) { state.picSharp = it }

            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = { state.applyPictureEdit() },
                    modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp)
                ) { Text("Apply to Camera") }
                OutlinedButton(
                    onClick = {
                        state.picBright = 0
                        state.picContrast = 0
                        state.picSat = 0
                        state.picSharp = 0
                        state.setStatusMsg("Picture sliders reset (camera unchanged)")
                    },
                    modifier = Modifier.defaultMinSize(minHeight = 48.dp)
                ) { Text("Reset") }
            }
        }
    }

    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            SectionHeading("Live simulated preview")
            val cols = listOf(
                "R" to Triple(0.85f, 0.15f, 0.15f),
                "G" to Triple(0.15f, 0.70f, 0.20f),
                "B" to Triple(0.15f, 0.35f, 0.90f),
                "Y" to Triple(0.90f, 0.80f, 0.15f),
                "C" to Triple(0.15f, 0.80f, 0.85f),
                "M" to Triple(0.75f, 0.20f, 0.70f),
            )
            val sharpBorder = when {
                state.picSharp > 40 -> 3.dp
                state.picSharp > 0 -> 2.dp
                else -> 0.dp
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for ((name, rgb) in cols) {
                    val adj = adjustColor(rgb.first, rgb.second, rgb.third, state.picBright, state.picContrast, state.picSat)
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .height(78.dp)
                            .clip(RoundedCornerShape(8.dp))
                            .background(adj)
                            .then(
                                if (sharpBorder > 0.dp) {
                                    Modifier.border(sharpBorder, MaterialTheme.colorScheme.onSurface, RoundedCornerShape(8.dp))
                                } else Modifier
                            ),
                        contentAlignment = Alignment.Center
                    ) {
                        Text(name, color = Color.White, fontWeight = FontWeight.Bold)
                    }
                }
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                for (i in 0..7) {
                    val g = i / 7f
                    val adj = adjustColor(g, g, g, state.picBright, state.picContrast, 0)
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .height(32.dp)
                            .clip(RoundedCornerShape(4.dp))
                            .background(adj)
                    )
                }
            }
            val values = pictureEditValues(state.picBright, state.picContrast, state.picSat, state.picSharp)
            Text(
                text = "Will send: Bright ${values.brightness}  Contrast ${values.contrast}  Sat ${values.saturation}  Sharp ${values.sharpness}",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                fontFamily = FontFamily.Monospace,
            )
        }
    }
}

@Composable
private fun PictureSlider(label: String, value: Int, onChange: (Int) -> Unit) {
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Text(label, style = MaterialTheme.typography.bodyMedium)
            Text(
                text = "%+d".format(value),
                style = MaterialTheme.typography.labelLarge,
                fontFamily = FontFamily.Monospace
            )
        }
        Slider(
            value = value.toFloat(),
            onValueChange = { onChange((it / 5f).roundToInt() * 5) },
            valueRange = -100f..100f,
            modifier = Modifier.semantics {
                contentDescription = label
                stateDescription = "%+d".format(value)
            }
        )
    }
}

/** Longest side of the analysed copy, so a phone photo stays cheap. */
private fun downscaleLook(bitmap: Bitmap): Bitmap {
    val longest = maxOf(bitmap.width, bitmap.height)
    if (longest <= LOOK_MAX_SIDE || longest == 0) return bitmap
    val ratio = LOOK_MAX_SIDE.toFloat() / longest
    val w = (bitmap.width * ratio).toInt().coerceAtLeast(1)
    val h = (bitmap.height * ratio).toInt().coerceAtLeast(1)
    return Bitmap.createScaledBitmap(bitmap, w, h, true)
}

private const val LOOK_START = "Pick a photo: the app reads its brightness, contrast, colour and sharpness and copies them onto the camera."

/**
 * The Copy-style card's picture, kept outside the composable: PictureScreen
 * leaves composition on every tab switch, and a volunteer who checks white
 * balance on the Image tab must not lose the photo they just loaded.
 */
private object LookCardState {
    var bitmap by mutableStateOf<Bitmap?>(null)
    var stats by mutableStateOf<LookStats?>(null)
    var label by mutableStateOf("")
    var colour by mutableStateOf(false)
    var status by mutableStateOf(LOOK_START)

    fun clear() {
        bitmap = null
        stats = null
        label = ""
        status = "Cleared — the camera keeps its current picture settings."
    }
}

/**
 * Decode the picked photo at a size the analysis can use. Bounds are read
 * first and `inSampleSize` set, so a 50 MP phone photo never becomes a
 * full-resolution Bitmap in memory.
 */
private fun decodeLookBitmap(context: Context, uri: Uri): Bitmap? {
    val resolver = context.contentResolver
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, bounds) }
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    val longest = maxOf(bounds.outWidth, bounds.outHeight)
    var sample = 1
    while (longest / (sample * 2) >= LOOK_MAX_SIDE) sample *= 2
    val opts = BitmapFactory.Options().apply { inSampleSize = sample }
    val decoded = resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, opts) }
        ?: return null
    return downscaleLook(decoded)
}

/** The photo picker's own display name; content URIs have no useful file name. */
private fun lookDisplayName(context: Context, uri: Uri): String {
    var name = ""
    runCatching {
        context.contentResolver
            .query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { cursor -> if (cursor.moveToFirst()) name = cursor.getString(0).orEmpty() }
    }
    return name.ifEmpty { uri.lastPathSegment?.substringAfterLast('/') ?: "picture" }
}

@Composable
private fun CopyStyleCard(state: ControllerState) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    val picker = rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        val label = lookDisplayName(context, uri)
        LookCardState.status = "Reading $label …"
        // Decode + measure off the UI thread: a 12 MP snapshot must not stall the page.
        scope.launch {
            val measured = withContext(Dispatchers.IO) {
                runCatching {
                    val small = decodeLookBitmap(context, uri) ?: return@runCatching null
                    val pixels = IntArray(small.width * small.height)
                    small.getPixels(pixels, 0, small.width, 0, 0, small.width, small.height)
                    small to analyzeLook(pixels, small.width, small.height)
                }.getOrNull()
            }
            if (measured == null) {
                LookCardState.status = "Could not read that picture. Try another one."
                return@launch
            }
            LookCardState.bitmap = measured.first
            LookCardState.stats = measured.second
            LookCardState.label = label
            LookCardState.status = "$label — ${describeLook(measured.second)}"
        }
    }

    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            SectionHeading("Copy a picture's style (photo look)")
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                val picture = LookCardState.bitmap
                if (picture != null) {
                    Image(
                        bitmap = picture.asImageBitmap(),
                        contentDescription = "Reference picture",
                        contentScale = ContentScale.Crop,
                        modifier = Modifier
                            .width(120.dp)
                            .height(72.dp)
                            .clip(RoundedCornerShape(8.dp))
                            .semantics { contentDescription = "Reference picture ${LookCardState.label}" }
                    )
                }
                Text(
                    text = LookCardState.status,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f)
                )
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(
                    onClick = { picker.launch("image/*") },
                    modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp)
                ) { Text(if (LookCardState.stats == null) "Choose picture" else "Another picture") }
                Button(
                    onClick = {
                        val measured = LookCardState.stats ?: return@Button
                        val values = estimateLook(measured)
                        val gains = if (LookCardState.colour) estimateLookGains(measured) else null
                        state.applyLook(values, gains)
                        LookCardState.status =
                            "Sent to the camera — Bright ${values.brightness}, Contrast ${values.contrast}, " +
                                "Sat ${values.saturation}, Sharp ${values.sharpness}" +
                                if (gains != null) " + colour R${gains.first} B${gains.second} (WB Manual)" else ""
                    },
                    enabled = LookCardState.stats != null,
                    modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp)
                ) { Text("Copy style") }
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(
                    onClick = { LookCardState.colour = !LookCardState.colour },
                    modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp)
                ) {
                    Text(if (LookCardState.colour) "Colour: ON" else "Colour: OFF")
                }
                OutlinedButton(
                    onClick = { LookCardState.clear() },
                    modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp)
                ) { Text("Clear") }
            }
            Text(
                text = "Sets Brightness, Contrast, Saturation and Sharpness on the camera" +
                    (if (LookCardState.colour) ", plus WB Manual with R/B gain" else "") +
                    ". Nothing pans, tilts or zooms. Colour matching leaves WB on Manual — set it back on the Image page when you are done.",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}
