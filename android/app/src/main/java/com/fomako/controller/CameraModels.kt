package com.fomako.controller

import android.content.Context
import android.net.wifi.WifiManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder

enum class NavTab(val title: String) {
    Control("Control"),
    Image("Image"),
    Picture("Picture"),
    Cameras("Cameras"),
    Help("Help"),
}

enum class ProtoMode(val jsonName: String, val label: String, val defaultPort: Int) {
    SonyUdp("SonyUdp", "Sony VISCA UDP :52381", 52381),
    Tcp("Tcp", "IP-VISCA TCP :5678", 5678);

    companion object {
        fun fromJson(s: String): ProtoMode =
            if (s == "Tcp") Tcp else SonyUdp
    }
}

data class CameraConfig(
    val name: String,
    val ip: String,
    val protocol: ProtoMode = ProtoMode.SonyUdp,
    val address: Int = 1,
    val username: String = "admin",
    val password: String = "admin",
)

data class ScanHit(
    val ip: String,
    val detail: String,
    val tcp5678: Boolean,
    val udp52381: Boolean,
    val onvif: Boolean,
)

/** One saved picture, same JSON shape as the desktop app's `fomako-presets.json`. */
data class SavedPreset(
    val name: String,
    val cameraName: String,
    val cameraIp: String,
    val settings: JSONObject,
)

internal data class PictureEditValues(val brightness: Int, val contrast: Int, val saturation: Int, val sharpness: Int)

internal fun pictureEditValues(bright: Int, contrast: Int, sat: Int, sharp: Int) = PictureEditValues(
    brightness = (7.0f + bright * 0.07f).let { kotlin.math.round(it).toInt().coerceIn(0, 14) },
    contrast = (7.0f + contrast * 0.07f).let { kotlin.math.round(it).toInt().coerceIn(0, 14) },
    saturation = (4.0f + sat * 0.10f).let { kotlin.math.round(it).toInt().coerceIn(0, 14) },
    sharpness = (8.0f + sharp * 0.07f).let { kotlin.math.round(it).toInt().coerceIn(0, 15) },
)

private data class ViscaCommand(
    val camera: CameraConfig,
    val what: String,
    val payload: ByteArray,
    val relay: String?,
)

class ControllerState(private val context: Context) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val configFile = File(context.filesDir, "fomako-cameras.json")
    private val presetsFile = File(context.filesDir, "fomako-presets.json")
    private val viscaQueue = Channel<ViscaCommand>(Channel.UNLIMITED)

    val cameras = mutableStateListOf<CameraConfig>()
    var selected by mutableIntStateOf(0)
    var tab by mutableStateOf(NavTab.Control)
    var dark by mutableStateOf(true)

    var panSpeed by mutableIntStateOf(14)
    var tiltSpeed by mutableIntStateOf(12)
    var zoomSpeed by mutableIntStateOf(4)
    var presetSel by mutableIntStateOf(1)

    var status by mutableStateOf("Ready. Pick a camera, then drive it.")
    val log = mutableStateListOf<String>()

    var previewOn by mutableStateOf(true)
    var previewStatus by mutableStateOf("Preview starting…")

    // Image settings (§5.2)
    var aeMode by mutableIntStateOf(0) // 0 auto, 1 manual, 2 shutter, 3 iris, 4 bright
    var shutter by mutableIntStateOf(10)
    var iris by mutableIntStateOf(8)
    var gainLimit by mutableIntStateOf(8)
    var brightLvl by mutableIntStateOf(8)
    var backlight by mutableStateOf(false)
    var wdr by mutableIntStateOf(0)
    var nr2d by mutableIntStateOf(3)
    var nr3d by mutableIntStateOf(5)
    var flicker by mutableIntStateOf(0)
    var gamma by mutableIntStateOf(2)
    var lowlight by mutableStateOf(false)
    var aperture by mutableIntStateOf(8)
    var brightness by mutableIntStateOf(7)
    var contrast by mutableIntStateOf(7)
    var saturation by mutableIntStateOf(4)
    var wbMode by mutableIntStateOf(0)
    var rGain by mutableIntStateOf(32)
    var bGain by mutableIntStateOf(32)
    var flip by mutableIntStateOf(0)
    var bw by mutableStateOf(false)
    var expcompOn by mutableStateOf(false)
    var expcompLvl by mutableIntStateOf(7)
    var awbSens by mutableIntStateOf(1)

    // Reading the camera's own picture (§5.3 inquiries) and saved presets.
    var imageReadStatus by mutableStateOf("Settings on screen are the app defaults — not read yet.")
    var imageReadBusy by mutableStateOf(false)
    val presets = mutableStateListOf<SavedPreset>()
    var presetName by mutableStateOf("")
    var presetAllCameras by mutableStateOf(false)
    var presetStatus by mutableStateOf("Save the current picture as a named preset, then apply it in one click.")

    // Picture Edit (-100..+100)
    var picBright by mutableIntStateOf(0)
    var picContrast by mutableIntStateOf(0)
    var picSat by mutableIntStateOf(0)
    var picSharp by mutableIntStateOf(0)

    // LAN discovery + optional relay
    var scanPrefix by mutableStateOf("")
    var scanning by mutableStateOf(false)
    var scanMessage by mutableStateOf("Not scanned yet. Tip: FoMaKo default lives on 192.168.5.x.")
    val scanResults = mutableStateListOf<ScanHit>()

    var useRelay by mutableStateOf(false)
    var relayUrl by mutableStateOf("")

    init {
        loadCameras()
        loadPresets()
        readImageSettings()
        scanPrefix = try {
            RustBridge.nativeDetectPrefix()
        } catch (_: Throwable) {
            "192.168.5"
        }
        pushLog("FoMaKo Android controller ready (VISCA 52381 / 5678)")
        scope.launch(Dispatchers.IO) {
            for (command in viscaQueue) {
                val result = executeVisca(command)
                withContext(Dispatchers.Main) {
                    result.fold(
                        onSuccess = { msg ->
                            setStatusMsg("${command.camera.name} ${command.what} OK: $msg")
                        },
                        onFailure = { error ->
                            setStatusMsg("${command.camera.name} ${command.what} FAILED: ${error.message ?: "send failed"}")
                        },
                    )
                }
            }
        }
    }

    fun current(): CameraConfig {
        if (cameras.isEmpty()) return CameraConfig("Pulpit", "192.168.5.163")
        return cameras[selected.coerceIn(0, cameras.lastIndex)]
    }

    /** Switch camera and read its picture, so the page is never the old camera's. */
    fun selectCamera(index: Int) {
        selected = index.coerceIn(0, (cameras.size - 1).coerceAtLeast(0))
        setStatusMsg("Selected ${current().name}")
        readImageSettings()
    }

    fun pushLog(msg: String) {
        log.add(msg)
        if (log.size > 40) {
            log.removeRange(0, log.size - 40)
        }
    }

    fun setStatusMsg(msg: String) {
        status = msg
        pushLog(msg)
    }

    fun aeLabel(): String = when (aeMode) {
        1 -> "Manual"
        2 -> "Shutter Pri"
        3 -> "Iris Pri"
        4 -> "Bright"
        else -> "Full Auto"
    }

    fun aeByte(): Int = when (aeMode) {
        1 -> 0x03
        2 -> 0x0A
        3 -> 0x0B
        4 -> 0x0D
        else -> 0x00
    }

    fun wbLabel(): String = when (wbMode) {
        0 -> "Auto"
        1 -> "3000K"
        2 -> "4000K"
        3 -> "OnePush"
        4 -> "OnePushTrig"
        5 -> "Manual"
        6 -> "6500K"
        7 -> "3500K"
        8 -> "4500K"
        9 -> "5500K"
        10 -> "6000K"
        11 -> "7000K"
        else -> "?"
    }

    fun saveCameras() {
        try {
            val arr = JSONArray()
            for (c in cameras) {
                arr.put(
                    JSONObject().apply {
                        put("name", c.name)
                        put("ip", c.ip)
                        put("protocol", c.protocol.jsonName)
                        put("address", c.address)
                        put("username", c.username)
                        put("password", c.password)
                    }
                )
            }
            configFile.writeText(arr.toString(2))
        } catch (_: Throwable) {
        }
    }

    private fun loadCameras() {
        cameras.clear()
        if (configFile.isFile) {
            try {
                val arr = JSONArray(configFile.readText())
                for (i in 0 until arr.length()) {
                    val o = arr.getJSONObject(i)
                    cameras.add(
                        CameraConfig(
                            name = o.optString("name", "Camera ${i + 1}"),
                            ip = o.optString("ip", "192.168.5.163"),
                            protocol = ProtoMode.fromJson(o.optString("protocol", "SonyUdp")),
                            address = o.optInt("address", 1).coerceIn(1, 7),
                            username = o.optString("username", "admin"),
                            password = o.optString("password", "admin"),
                        )
                    )
                }
            } catch (_: Throwable) {
            }
        }
        if (cameras.isEmpty()) {
            cameras.add(CameraConfig("Pulpit", "192.168.5.163", ProtoMode.SonyUdp, 1, "admin", "admin"))
            cameras.add(CameraConfig("Wide / Choir", "192.168.5.164", ProtoMode.SonyUdp, 2, "admin", "admin"))
        }
    }

    fun sendVisca(what: String, op: String, a: Int = 0, b: Int = 0, c: Int = 0) {
        val cam = current()
        val pkt = try {
            RustBridge.nativeBuildVisca(op, cam.address, a, b, c)
        } catch (error: Throwable) {
            setStatusMsg("${cam.name} $what FAILED: ${error.message ?: "VISCA builder unavailable"}")
            return
        }
        if (pkt.isEmpty()) {
            setStatusMsg("${cam.name} $what FAILED: unsupported VISCA command '$op'")
            return
        }
        val hex = pkt.joinToString(" ") { "%02X".format(it) }
        val relay = relayUrl.trim().trimEnd('/').takeIf { useRelay && it.isNotEmpty() }
        val via = relay?.let { " via relay" }.orEmpty()
        setStatusMsg("${cam.name} -> $what (${cam.ip}$via): $hex")
        val queued = viscaQueue.trySend(ViscaCommand(cam, what, pkt, relay))
        if (!queued.isSuccess) {
            setStatusMsg("${cam.name} $what FAILED: command queue unavailable")
        }
    }

    private fun executeVisca(command: ViscaCommand): Result<String> {
        val relay = command.relay
        if (relay != null) {
            val error = postRelayVisca(relay, command.camera, command.payload)
            return if (error == null) Result.success("sent via relay") else Result.failure(IllegalStateException(error))
        }
        return runCatching {
            val raw = RustBridge.nativeSendVisca(
                command.camera.ip,
                command.camera.protocol.defaultPort,
                command.camera.protocol == ProtoMode.Tcp,
                command.payload,
            )
            val reply = JSONObject(raw)
            if (!reply.optBoolean("ok", false)) {
                error(reply.optString("error", "send failed"))
            }
            reply.optString("msg", "sent")
        }
    }

    fun testCamera(index: Int) {
        val cam = cameras.getOrNull(index) ?: return
        val pkt = RustBridge.nativeBuildVisca("pt_drive", cam.address, 8, 8, 9)
        val base = imageValuesJson().toString()
        setStatusMsg("Testing ${cam.name} (${cam.ip})…")
        scope.launch(Dispatchers.IO) {
            val raw = RustBridge.nativeSendVisca(
                cam.ip,
                cam.protocol.defaultPort,
                cam.protocol == ProtoMode.Tcp,
                pkt
            )
            val ack = runCatching { JSONObject(raw) }.getOrNull()
            if (ack == null || !ack.optBoolean("ok", false)) {
                val err = ack?.optString("error") ?: "unknown error"
                withContext(Dispatchers.Main) {
                    setStatusMsg("Test ${cam.name} FAILED (${cam.ip}): $err")
                }
                return@launch
            }
            // Test = does it answer, and what picture is actually set there.
            val readRaw = runCatching {
                RustBridge.nativeReadSettings(
                    cam.ip,
                    cam.protocol.defaultPort,
                    cam.protocol == ProtoMode.Tcp,
                    cam.address,
                    base,
                )
            }.getOrNull()
            val reply = runCatching { JSONObject(readRaw ?: "{}") }.getOrNull()
            withContext(Dispatchers.Main) {
                if (reply == null || !reply.optBoolean("ok", false)) {
                    val err = reply?.optString("error").orEmpty().ifEmpty { "camera did not answer" }
                    setStatusMsg("Test ${cam.name}: Stop OK, but reading settings failed — $err")
                    return@withContext
                }
                val values = reply.optJSONObject("values")
                if (values != null && index == selected) {
                    applyImageValues(values)
                    imageReadStatus = "Read ${reply.optInt("read", 0)} settings from ${cam.name}"
                }
                val refused = reply.optJSONArray("refused")
                val names = buildList {
                    if (refused != null) for (i in 0 until refused.length()) add(refused.optString(i))
                }
                var msg = "Test ${cam.name} OK: read ${reply.optInt("read", 0)} settings"
                if (names.isNotEmpty()) msg += " — camera refused: ${names.joinToString(", ")}"
                setStatusMsg(msg)
            }
        }
    }

    fun startScan() {
        if (scanning) return
        val raw = scanPrefix.trim().replace('/', ' ').split(Regex("\\s+")).firstOrNull().orEmpty()
        val parts = raw.split('.')
        val prefix = if (parts.size == 4 && parts[3] == "0") parts.take(3).joinToString(".") else raw
        val octets = prefix.split('.')
        if (octets.size != 3 || octets.any { it.toIntOrNull()?.let { n -> n in 0..255 } != true }) {
            setStatusMsg("Scan: enter subnet as 3 numbers, e.g. 192.168.1")
            return
        }
        scanning = true
        scanResults.clear()
        val relay = relayUrl.trim().trimEnd('/')
        val viaRelay = useRelay && relay.isNotEmpty()
        scanMessage = if (viaRelay) "Scanning $prefix.1-254 via relay…" else "Scanning $prefix.1-254 + ONVIF…"
        pushLog("Scan started on $prefix.0/24")

        scope.launch(Dispatchers.IO) {
            val hits: List<ScanHit> = if (viaRelay) {
                getRelayScan(relay, prefix)
            } else {
                val wifi = context.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
                val lock = wifi?.createMulticastLock("fomako_onvif")?.apply {
                    setReferenceCounted(false)
                    runCatching { acquire() }
                }
                try {
                    val json = RustBridge.nativeScanSubnet(prefix)
                    parseScanArray(json)
                } finally {
                    runCatching {
                        if (lock?.isHeld == true) lock.release()
                    }
                }
            }
            withContext(Dispatchers.Main) {
                scanning = false
                scanResults.clear()
                scanResults.addAll(hits)
                scanMessage = if (hits.isEmpty()) {
                    "No cameras found on $prefix.x — same WiFi as the camera? FoMaKo default lives on 192.168.5.x."
                } else {
                    "Found ${hits.size} camera${if (hits.size == 1) "" else "s"} on $prefix.x — tap Add."
                }
                pushLog("Scan finished: ${hits.size} found")
            }
        }
    }

    fun applyPictureEdit() {
        val values = pictureEditValues(picBright, picContrast, picSat, picSharp)
        brightness = values.brightness
        contrast = values.contrast
        saturation = values.saturation
        aperture = values.sharpness
        sendVisca("Picture Brightness ${values.brightness}", "brightness", values.brightness)
        sendVisca("Picture Contrast ${values.contrast}", "contrast", values.contrast)
        sendVisca("Picture Saturation ${values.saturation}", "saturation", values.saturation)
        sendVisca("Picture Sharpness ${values.sharpness}", "aperture", values.sharpness)
    }

    private fun parseScanArray(json: String): List<ScanHit> {
        val out = mutableListOf<ScanHit>()
        runCatching {
            val arr = JSONArray(json)
            for (i in 0 until arr.length()) {
                val o = arr.getJSONObject(i)
                out.add(
                    ScanHit(
                        ip = o.getString("ip"),
                        detail = o.optString("detail", ""),
                        tcp5678 = o.optBoolean("tcp5678", false),
                        udp52381 = o.optBoolean("udp52381", false),
                        onvif = o.optBoolean("onvif", false),
                    )
                )
            }
        }
        return out
    }

    private fun postRelayVisca(relay: String, cam: CameraConfig, pkt: ByteArray): String? {
        return runCatching {
            val conn = (URL("$relay/visca").openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                connectTimeout = 2000
                readTimeout = 3000
                doOutput = true
                setRequestProperty("Content-Type", "application/json")
            }
            val hex = pkt.joinToString("") { "%02x".format(it) }
            val body = JSONObject().apply {
                put("ip", cam.ip)
                put("port", cam.protocol.defaultPort)
                put("proto", if (cam.protocol == ProtoMode.Tcp) "tcp" else "sony_udp")
                put("payload", hex)
            }.toString()
            conn.outputStream.use { it.write(body.toByteArray()) }
            val code = conn.responseCode
            val text = (if (code in 200..299) conn.inputStream else conn.errorStream)
                ?.bufferedReader()?.readText().orEmpty()
            if (code !in 200..299) "relay HTTP $code: $text" else null
        }.getOrElse { "relay error: ${it.message}" }
    }

    private fun getRelayScan(relay: String, prefix: String): List<ScanHit> {
        return runCatching {
            val q = URLEncoder.encode(prefix, "UTF-8")
            val conn = (URL("$relay/api/scan?subnet=$q").openConnection() as HttpURLConnection).apply {
                connectTimeout = 2000
                readTimeout = 30000
            }
            val text = conn.inputStream.bufferedReader().readText()
            val found = JSONObject(text).optJSONArray("found") ?: return emptyList()
            val list = mutableListOf<ScanHit>()
            for (i in 0 until found.length()) {
                val o = found.getJSONObject(i)
                val tcp = o.optBoolean("tcp5678", false)
                val udp = o.optBoolean("udp52381", false)
                val onvif = o.optBoolean("onvif", false)
                val hint = o.optString("http_hint", "")
                val bits = buildList {
                    if (tcp) add("VISCA :5678")
                    if (udp) add("Sony :52381")
                    if (onvif) add("ONVIF")
                    if (hint.isNotEmpty()) add("web \"$hint\"") else add("web :80")
                }
                list.add(ScanHit(o.getString("ip"), bits.joinToString(" · "), tcp, udp, onvif))
            }
            list
        }.getOrDefault(emptyList())
    }

    // ------------------------------------------------------------ image read + presets

    /** Read the camera's real picture into the page (§5.3). No UI-thread sockets. */
    fun readImageSettings() {
        if (imageReadBusy) {
            pendingImageRead = true
            return
        }
        val cam = current()
        val base = imageValuesJson().toString()
        imageReadBusy = true
        pendingImageRead = false
        imageReadStatus = "Reading settings from ${cam.name}…"
        scope.launch(Dispatchers.IO) {
            val raw = runCatching {
                RustBridge.nativeReadSettings(
                    cam.ip,
                    cam.protocol.defaultPort,
                    cam.protocol == ProtoMode.Tcp,
                    cam.address,
                    base,
                )
            }.getOrNull()
            val reply = runCatching { JSONObject(raw ?: "{}") }.getOrNull()
            withContext(Dispatchers.Main) {
                imageReadBusy = false
                // A read that finishes after a camera switch belongs to the old
                // camera — discard it and read the new one instead.
                if (cam.ip != current().ip) {
                    readImageSettings()
                    return@withContext
                }
                if (reply == null || !reply.optBoolean("ok", false)) {
                    val error = reply?.optString("error").orEmpty().ifEmpty { "camera did not answer" }
                    imageReadStatus = "Read ${cam.name} FAILED: $error"
                    setStatusMsg(imageReadStatus)
                } else {
                    reply.optJSONObject("values")?.let { applyImageValues(it) }
                    val read = reply.optInt("read", 0)
                    val refused = reply.optJSONArray("refused")
                    val names = buildList {
                        if (refused != null) for (i in 0 until refused.length()) add(refused.optString(i))
                    }
                    var msg = "Read $read settings from ${cam.name}"
                    if (names.isNotEmpty()) msg += " — camera refused: ${names.joinToString(", ")}"
                    imageReadStatus = msg
                    setStatusMsg(msg)
                }
                if (pendingImageRead) {
                    pendingImageRead = false
                    readImageSettings()
                }
            }
        }
    }

    private var pendingImageRead = false

    private fun aeIndexToByte(index: Int): Int = when (index) {
        1 -> 0x03
        2 -> 0x0A
        3 -> 0x0B
        4 -> 0x0D
        else -> 0x00
    }

    private fun imageValuesJson(): JSONObject = JSONObject().apply {
        put("ae_mode", aeMode)
        put("shutter", shutter)
        put("iris", iris)
        put("gain_limit", gainLimit)
        put("bright_lvl", brightLvl)
        put("expcomp_on", expcompOn)
        put("expcomp_lvl", expcompLvl)
        put("backlight", backlight)
        put("wdr", wdr)
        put("nr2d", nr2d)
        put("nr3d", nr3d)
        put("flicker", flicker)
        put("gamma", gamma)
        put("lowlight", lowlight)
        put("aperture", aperture)
        put("brightness", brightness)
        put("contrast", contrast)
        put("saturation", saturation)
        put("wb_mode", wbMode)
        put("awb_sens", awbSens)
        put("r_gain", rGain)
        put("b_gain", bGain)
        put("flip", flip)
        put("bw", bw)
    }

    private fun applyImageValues(o: JSONObject) {
        aeMode = o.optInt("ae_mode", aeMode).coerceIn(0, 4)
        shutter = o.optInt("shutter", shutter).coerceIn(0, 20)
        iris = o.optInt("iris", iris).coerceIn(0, 20)
        gainLimit = o.optInt("gain_limit", gainLimit).coerceIn(0, 15)
        brightLvl = o.optInt("bright_lvl", brightLvl).coerceIn(0, 23)
        expcompOn = o.optBoolean("expcomp_on", expcompOn)
        expcompLvl = o.optInt("expcomp_lvl", expcompLvl).coerceIn(0, 24)
        backlight = o.optBoolean("backlight", backlight)
        wdr = o.optInt("wdr", wdr).coerceIn(0, 7)
        nr2d = o.optInt("nr2d", nr2d).coerceIn(0, 7)
        nr3d = o.optInt("nr3d", nr3d).coerceIn(0, 8)
        flicker = o.optInt("flicker", flicker).coerceIn(0, 2)
        gamma = o.optInt("gamma", gamma).coerceIn(0, 4)
        lowlight = o.optBoolean("lowlight", lowlight)
        aperture = o.optInt("aperture", aperture).coerceIn(0, 15)
        brightness = o.optInt("brightness", brightness).coerceIn(0, 14)
        contrast = o.optInt("contrast", contrast).coerceIn(0, 14)
        saturation = o.optInt("saturation", saturation).coerceIn(0, 14)
        wbMode = o.optInt("wb_mode", wbMode).coerceIn(0, 11)
        awbSens = o.optInt("awb_sens", awbSens).coerceIn(0, 2)
        rGain = o.optInt("r_gain", rGain).coerceIn(0, 255)
        bGain = o.optInt("b_gain", bGain).coerceIn(0, 255)
        flip = o.optInt("flip", flip).coerceIn(0, 3)
        bw = o.optBoolean("bw", bw)
    }

    /** Send the full picture from a preset, including rows Android does not show. */
    private fun sendAllFromSettings(o: JSONObject) {
        sendVisca("Preset exposure", "ae_mode", aeIndexToByte(o.optInt("ae_mode", aeMode)))
        val ops = listOf(
            "shutter" to o.optInt("shutter", shutter),
            "iris" to o.optInt("iris", iris),
            "gain_limit" to o.optInt("gain_limit", gainLimit),
            "bright" to o.optInt("bright_lvl", brightLvl),
            "expcomp_onoff" to if (o.optBoolean("expcomp_on", false)) 1 else 0,
            "expcomp" to o.optInt("expcomp_lvl", 7),
            "backlight" to if (o.optBoolean("backlight", backlight)) 1 else 0,
            "wdr" to o.optInt("wdr", wdr),
            "nr2d" to o.optInt("nr2d", nr2d),
            "nr3d" to o.optInt("nr3d", nr3d),
            "flicker" to o.optInt("flicker", flicker),
            "gamma" to o.optInt("gamma", gamma),
            "lowlight" to if (o.optBoolean("lowlight", lowlight)) 1 else 0,
            "aperture" to o.optInt("aperture", aperture),
            "brightness" to o.optInt("brightness", brightness),
            "contrast" to o.optInt("contrast", contrast),
            "saturation" to o.optInt("saturation", saturation),
            "wb_mode" to o.optInt("wb_mode", wbMode),
            "awb_sens" to o.optInt("awb_sens", 1),
            "rgain" to o.optInt("r_gain", rGain),
            "bgain" to o.optInt("b_gain", bGain),
            "flip" to o.optInt("flip", flip),
            "bw" to if (o.optBoolean("bw", bw)) 1 else 0,
        )
        for ((op, value) in ops) {
            sendVisca("Preset $op", op, value)
        }
    }

    /** Presets that show for the selected camera: "all cameras" plus this camera. */
    fun visiblePresetIndices(): List<Int> {
        val cam = current()
        return presets.indices.filter {
            val preset = presets[it]
            // IP is the identity, same as the desktop `applies_to`.
            preset.cameraIp.isEmpty() || preset.cameraIp == cam.ip
        }
    }

    fun savePreset() {
        val typed = presetName.trim()
        val name = typed.ifEmpty { "${current().name} look ${presets.size + 1}" }
        val cam = current()
        presets.add(
            SavedPreset(
                name = name,
                cameraName = if (presetAllCameras) "" else cam.name,
                cameraIp = if (presetAllCameras) "" else cam.ip,
                settings = imageValuesJson(),
            )
        )
        presetName = ""
        savePresets()
        presetStatus = "Saved \"$name\""
        setStatusMsg(presetStatus)
    }

    fun applyPreset(index: Int) {
        val preset = presets.getOrNull(index) ?: return
        applyImageValues(preset.settings)
        sendAllFromSettings(preset.settings)
        presetStatus = "Applied preset \"${preset.name}\" to ${current().name}"
        setStatusMsg(presetStatus)
    }

    fun renamePreset(index: Int) {
        val name = presetName.trim()
        if (name.isEmpty()) {
            presetStatus = "Type the new name in the preset name box first"
            return
        }
        val preset = presets.getOrNull(index) ?: return
        presets[index] = preset.copy(name = name)
        presetName = ""
        savePresets()
        presetStatus = "Renamed preset to \"$name\""
        setStatusMsg(presetStatus)
    }

    fun deletePreset(index: Int) {
        val preset = presets.getOrNull(index) ?: return
        presets.removeAt(index)
        savePresets()
        presetStatus = "Deleted preset \"${preset.name}\""
        setStatusMsg(presetStatus)
    }

    fun movePreset(index: Int, delta: Int) {
        val visible = visiblePresetIndices()
        val position = visible.indexOf(index)
        if (position < 0) return
        val targetPosition = position + delta
        if (targetPosition !in visible.indices) return
        val target = visible[targetPosition]
        val moved = presets.removeAt(index)
        presets.add(target, moved)
        savePresets()
    }

    private fun parsePresets(text: String): List<SavedPreset>? = runCatching {
        val out = mutableListOf<SavedPreset>()
        val arr = JSONArray(text)
        for (i in 0 until arr.length()) {
            val o = arr.getJSONObject(i)
            val cam = o.optJSONObject("camera")
            out.add(
                SavedPreset(
                    name = o.optString("name", "Preset ${i + 1}"),
                    cameraName = cam?.optString("name").orEmpty(),
                    cameraIp = cam?.optString("ip").orEmpty(),
                    settings = o.optJSONObject("settings") ?: JSONObject(),
                )
            )
        }
        out
    }.getOrNull()

    private fun loadPresets() {
        presets.clear()
        val live = runCatching { presetsFile.takeIf { it.isFile }?.readText() }.getOrNull()
        val backup = runCatching {
            File(presetsFile.parentFile, "fomako-presets.json.bak").takeIf { it.isFile }?.readText()
        }.getOrNull()
        val loaded = live?.let { parsePresets(it) }
            ?: backup?.let { parsePresets(it) }
            ?: emptyList()
        presets.addAll(loaded)
    }

    private fun savePresets() {
        try {
            val arr = JSONArray()
            for (p in presets) {
                arr.put(
                    JSONObject().apply {
                        put("name", p.name)
                        if (p.cameraIp.isNotEmpty()) {
                            put("camera", JSONObject().apply {
                                put("name", p.cameraName)
                                put("ip", p.cameraIp)
                            })
                        }
                        put("settings", p.settings)
                    }
                )
            }
            val tmp = File(presetsFile.parentFile, "fomako-presets.json.tmp")
            tmp.writeText(arr.toString(2))
            if (presetsFile.isFile) {
                presetsFile.copyTo(File(presetsFile.parentFile, "fomako-presets.json.bak"), overwrite = true)
            }
            if (presetsFile.exists()) presetsFile.delete()
            if (!tmp.renameTo(presetsFile)) {
                tmp.copyTo(presetsFile, overwrite = true)
                tmp.delete()
            }
        } catch (_: Throwable) {
        }
    }
}
