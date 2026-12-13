package dev.pinkpg.knowledgeos.ink

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.add
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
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
