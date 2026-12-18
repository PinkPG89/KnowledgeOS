package dev.pinkpg.knowledgeos.ink

import java.security.SecureRandom
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.add
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put

data class InkDocumentV1(
    val id: String,
    val canvas: InkCanvas,
    val durationUs: Long,
    val layers: List<InkLayer>,
    val extensions: JsonObject = buildJsonObject {},
)

data class InkCanvas(val widthUm: Int, val heightUm: Int, val background: String)

data class InkLayer(
    val id: String,
    val name: String,
    val visible: Boolean,
    val locked: Boolean,
    val strokes: List<InkStroke>,
)

data class InkStroke(
    val id: String,
    val tool: InkTool,
    val brush: InkBrush,
    val samples: List<InkSample>,
)

enum class InkTool(val wireName: String) {
    Pen("pen"),
    Highlighter("highlighter"),
}

data class InkBrush(val color: String, val sizeUm: Int)

data class InkSample(
    val xUm: Int,
    val yUm: Int,
    val elapsedUs: Long,
    val pressureMilli: Int,
    val tiltMillirad: Int,
    val orientationMillirad: Int,
)

/** Encodes capture data for validation by the KnowledgeOS Ink v1 decoder. */
fun InkDocumentV1.encode(): ByteArray = buildJsonObject {
    put("schema_version", 1)
    put("document_id", id)
    put("canvas", buildJsonObject {
        put("width_um", canvas.widthUm)
        put("height_um", canvas.heightUm)
        put("background", canvas.background)
    })
    put("timeline", buildJsonObject {
        put("duration_us", durationUs)
        put("clock", "capture_monotonic")
    })
    put("layers", buildJsonArray { layers.forEach { add(it.toJson()) } })
    if (extensions.isNotEmpty()) {
        put("extensions", extensions)
    }
}.toString().encodeToByteArray()

private fun InkLayer.toJson(): JsonObject = buildJsonObject {
    put("layer_id", id)
    put("name", name)
    put("visible", visible)
    put("locked", locked)
    put("strokes", buildJsonArray { strokes.forEach { add(it.toJson()) } })
}

private fun InkStroke.toJson(): JsonObject = buildJsonObject {
    put("stroke_id", id)
    put("tool", tool.wireName)
    put("brush", buildJsonObject {
        put("color", brush.color)
        put("size_um", brush.sizeUm)
    })
    put("samples", buildJsonArray { samples.forEach { add(it.toJson()) } })
}

private fun InkSample.toJson(): JsonObject = buildJsonObject {
    put("x_um", xUm)
    put("y_um", yUm)
    put("elapsed_us", elapsedUs)
    put("pressure_milli", pressureMilli)
    put("tilt_millirad", tiltMillirad)
    put("orientation_millirad", orientationMillirad)
}

/** Decodes a persisted KnowledgeOS Ink v1 document back into domain values. */
fun decodeInkDocumentV1(bytes: ByteArray): InkDocumentV1 {
    val root = Json.parseToJsonElement(bytes.decodeToString()).jsonObject
    val schemaVersion = root.getValue("schema_version").jsonPrimitive.int
    require(schemaVersion == 1) { "Unsupported Ink schema_version: $schemaVersion" }

    val canvasObj = root.getValue("canvas").jsonObject
    val timelineObj = root.getValue("timeline").jsonObject
    val clock = timelineObj.getValue("clock").jsonPrimitive.content
    require(clock == "capture_monotonic") { "Unsupported Ink timeline clock: $clock" }

    val layers = root.getValue("layers").jsonArray.map { layerElement ->
        val layerObj = layerElement.jsonObject
        InkLayer(
            id = layerObj.getValue("layer_id").jsonPrimitive.content,
            name = layerObj.getValue("name").jsonPrimitive.content,
            visible = layerObj.getValue("visible").jsonPrimitive.boolean,
            locked = layerObj.getValue("locked").jsonPrimitive.boolean,
            strokes = layerObj.getValue("strokes").jsonArray.map { strokeElement ->
                val strokeObj = strokeElement.jsonObject
                val toolWire = strokeObj.getValue("tool").jsonPrimitive.content
                val tool = InkTool.entries.firstOrNull { it.wireName == toolWire }
                    ?: error("Unsupported Ink tool: $toolWire")
                val brushObj = strokeObj.getValue("brush").jsonObject
                InkStroke(
                    id = strokeObj.getValue("stroke_id").jsonPrimitive.content,
                    tool = tool,
                    brush = InkBrush(
                        color = brushObj.getValue("color").jsonPrimitive.content,
                        sizeUm = brushObj.getValue("size_um").jsonPrimitive.int,
                    ),
                    samples = strokeObj.getValue("samples").jsonArray.map { sampleElement ->
                        val s = sampleElement.jsonObject
                        InkSample(
                            xUm = s.getValue("x_um").jsonPrimitive.int,
                            yUm = s.getValue("y_um").jsonPrimitive.int,
                            elapsedUs = s.getValue("elapsed_us").jsonPrimitive.long,
                            pressureMilli = s.getValue("pressure_milli").jsonPrimitive.int,
                            tiltMillirad = s.getValue("tilt_millirad").jsonPrimitive.int,
                            orientationMillirad = s.getValue("orientation_millirad").jsonPrimitive.int,
                        )
                    },
                )
            },
        )
    }

    val extensions = root["extensions"]?.jsonObject ?: buildJsonObject {}
    return InkDocumentV1(
        id = root.getValue("document_id").jsonPrimitive.content,
        canvas = InkCanvas(
            widthUm = canvasObj.getValue("width_um").jsonPrimitive.int,
            heightUm = canvasObj.getValue("height_um").jsonPrimitive.int,
            background = canvasObj.getValue("background").jsonPrimitive.content,
        ),
        durationUs = timelineObj.getValue("duration_us").jsonPrimitive.long,
        layers = layers,
        extensions = extensions,
    )
}

/** Generates lowercase RFC 9562 UUIDv7 identifiers compatible with the Rust backend. */
object UuidV7 {
    private val random = SecureRandom()

    fun generate(timestampMs: Long = System.currentTimeMillis()): String {
        val bytes = ByteArray(16)
        random.nextBytes(bytes)
        val ts = timestampMs and 0x0000_FFFF_FFFF_FFFFL
        bytes[0] = ((ts ushr 40) and 0xFF).toByte()
        bytes[1] = ((ts ushr 32) and 0xFF).toByte()
        bytes[2] = ((ts ushr 24) and 0xFF).toByte()
        bytes[3] = ((ts ushr 16) and 0xFF).toByte()
        bytes[4] = ((ts ushr 8) and 0xFF).toByte()
        bytes[5] = (ts and 0xFF).toByte()
        // Version 7
        bytes[6] = ((bytes[6].toInt() and 0x0F) or 0x70).toByte()
        // Variant RFC 4122 (10xx)
        bytes[8] = ((bytes[8].toInt() and 0x3F) or 0x80).toByte()

        val sb = StringBuilder(36)
        for (i in bytes.indices) {
            if (i == 4 || i == 6 || i == 8 || i == 10) sb.append('-')
            val v = bytes[i].toInt() and 0xFF
            sb.append(HEX[v ushr 4])
            sb.append(HEX[v and 0x0F])
        }
        return sb.toString()
    }

    private const val HEX = "0123456789abcdef"
}
