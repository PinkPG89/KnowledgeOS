package dev.pinkpg.knowledgeos.ink

import java.io.File
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

fun main(args: Array<String>) {
    require(args.size in 1..2) { "Usage: InkV1Fixture <Rust reference fixture> [output]" }
    val expected = Json.parseToJsonElement(File(args[0]).readText(Charsets.UTF_8))
    val encoded = sampleDocument().encode()
    val actual = Json.parseToJsonElement(encoded.decodeToString())
    check(actual == expected) { "Generated Ink v1 differs from the Rust reference fixture" }
    args.getOrNull(1)?.let { File(it).writeBytes(encoded) }
    println("Ink v1 fixture matches the Rust reference")
}

private fun sampleDocument() = InkDocumentV1(
    id = "019c1234-0000-7000-8000-000000000001",
    canvas = InkCanvas(420_000, 297_000, "#ffffffff"),
    durationUs = 2_000_000,
    layers = listOf(
        InkLayer(
            id = "019c1234-0001-7000-8000-000000000002",
            name = "architecture",
            visible = true,
            locked = false,
            strokes = listOf(
                InkStroke(
                    id = "019c1234-0002-7000-8000-000000000003",
                    tool = InkTool.Pen,
                    brush = InkBrush("#1f2937ff", 700),
                    samples = listOf(
                        InkSample(12_200, 18_400, 1_420_300, 612, 180, 1_570),
                        InkSample(12_600, 18_600, 1_428_600, 640, 190, 1_560),
                    ),
                ),
            ),
        ),
    ),
    extensions = buildJsonObject {
        put("com.knowledgeos.capture", buildJsonObject { put("adapter", "fixture") })
    },
)
